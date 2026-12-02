// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the real `Bios` class (Hardware.cs): HP BIOS control through WMI `root\wmi:hpqBIntM` (needs elevation).
// Every opcode was verified in Ohman against OGH's own log, the Linux hp-wmi.c driver and OmenMon.
//
// Input is an `hpqBDataIn` object (Sign "SECU", Command, CommandType, Size, hpqBData); the method name
// `hpqBIOSInt<N>` says how many bytes come back (0, 4, 128, 1024 or 4096). One call at a time (Mutex).

use crate::hardware::{GpuPowerState, Hardware, SystemInfo};
use crate::wmi::{Namespace, Variant};
use anyhow::{Context, Result, anyhow};
use std::fmt;
use std::sync::Mutex;

const NAMESPACE: &str = r"root\wmi";
const INTERFACE_CLASS: &str = "hpqBIntM";
const INPUT_CLASS: &str = "hpqBDataIn";
const SIGN: &[u8; 4] = b"SECU"; // "SECU"

/// HPWMI_GM / OmenMon Cmd.Default.
pub const CMD_DEFAULT: u32 = 0x20008;
/// Legacy mailbox: 1 = read BIOS config, 2 = write.
pub const CMD_BIOS_READ: u32 = 1;
pub const CMD_BIOS_WRITE: u32 = 2;

// CommandType opcodes (all under CMD_DEFAULT unless noted)
pub const OP_FAN_COUNT: u32 = 0x10; // in {0,0,0,0} out4 -> [0]=count. Also the firmware keep-alive trigger.
pub const OP_SET_MODE: u32 = 0x1A; // in {0xFF, mode, byBios, 0}
pub const OP_GPU_POWER_GET: u32 = 0x21; // out4 {cTGP, PPAB, DState, PeakTemp}
pub const OP_GPU_POWER_SET: u32 = 0x22; // in {cTGP, PPAB, DState, PeakTemp}
/// 0x23 takes a sensor index: 0 IR, 1 Ambient, 2 PCH, 3 VR. Ohman drives index 1 (ambient).
pub const OP_TEMP: u32 = 0x23;
pub const OP_MAX_FAN_GET: u32 = 0x26; // out4 -> [0]=1 when max
pub const OP_MAX_FAN_SET: u32 = 0x27; // in {1|0}
pub const OP_SYSTEM_DATA: u32 = 0x28; // out128
pub const OP_CPU_POWER_SET: u32 = 0x29; // in {PL1, PL2, PL4, LimitWithGpu}, 0xFF = leave unchanged
pub const OP_FAN_LEVEL_GET: u32 = 0x2D; // out128 -> [0]=fan1 [1]=fan2 (x100 RPM)
pub const OP_FAN_LEVEL_SET: u32 = 0x2E; // in {fan1, fan2, 0...} (128 bytes)
pub const OP_FAN_TABLE_GET: u32 = 0x2F; // out128 -> [0]=fan count, [1]=entries, then {fan1, fan2, noise dB} triplets
pub const OP_FAN_TYPE: u32 = 0x2C; // out128 -> [0] one nibble per fan
pub const OP_GPU_MODE: u32 = 0x52; // legacy mailbox: command 1 read / 2 write

/// What the firmware answered when it said no (rwReturnCode != 0).
#[derive(Debug, Clone, Copy)]
pub struct BiosError {
    pub op: u32,
    pub code: u32,
}

impl fmt::Display for BiosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BIOS returned {} for command 0x{:02X}", self.code, self.op)
    }
}

impl std::error::Error for BiosError {}

/// The BIOS return code inside an error, if the firmware refused (not a WMI/COM failure).
pub fn bios_code(error: &anyhow::Error) -> Option<u32> {
    error.downcast_ref::<BiosError>().map(|e| e.code)
}

/// Bytes as hex ("1A 3F ..") with " .." when cut at `max`.
pub fn hex(bytes: &[u8], max: usize) -> String {
    let n = bytes.len().min(max);
    let mut s = bytes[..n]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes.len() > n {
        s.push_str(" ..");
    }
    s
}

struct Conn {
    wmi: Namespace,
    target: String,
}

// COM objects here live in a multithreaded apartment (see wmi.rs), so using them from another thread is fine.
unsafe impl Send for Conn {}

/// Real BIOS access via WMI. Thread-safe (one call at a time). The connection is found once and dropped again on any WMI error.
pub struct Bios {
    conn: Mutex<Option<Conn>>,
}

const Z4: [u8; 4] = [0, 0, 0, 0];

impl Bios {
    /// Connects and proves the interface exists (errors if not an HP OMEN/Victus or not elevated).
    pub fn open() -> Result<Bios> {
        let bios = Bios { conn: Mutex::new(None) };
        {
            let mut guard = bios.conn.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(Self::connect()?);
        }
        Ok(bios)
    }

    fn connect() -> Result<Conn> {
        let wmi = Namespace::connect(NAMESPACE)?;
        let object = wmi.first(INTERFACE_CLASS)?.ok_or_else(|| {
            anyhow!("hpqBIntM WMI class has no instance (not an HP OMEN, or not elevated)")
        })?;
        let target = object.relative_path()?;
        Ok(Conn { wmi, target })
    }

    /// Raw call under CMD_DEFAULT. `out_size` must be 0, 4, 128, 1024 or 4096. Errors with `BiosError` when rwReturnCode != 0.
    pub fn call(&self, command_type: u32, data: &[u8], out_size: usize) -> Result<Vec<u8>> {
        self.call_cmd(CMD_DEFAULT, command_type, data, out_size)
    }

    pub fn call_cmd(&self, command: u32, command_type: u32, data: &[u8], out_size: usize) -> Result<Vec<u8>> {
        let mut guard = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Self::connect()?);
        }
        let result = {
            let conn = guard.as_ref().expect("connection just set");
            Self::call_locked(conn, command, command_type, data, out_size)
        };
        if let Err(e) = &result {
            // A BIOS refusal keeps the connection; any WMI failure drops it so the next call reconnects.
            if e.downcast_ref::<BiosError>().is_none() {
                *guard = None;
            }
        }
        result
    }

    fn call_locked(conn: &Conn, command: u32, command_type: u32, data: &[u8], out_size: usize) -> Result<Vec<u8>> {
        let request = conn.wmi.class(INPUT_CLASS)?.spawn()?;
        request.put("Sign", &Variant::from_bytes(SIGN)?)?;
        request.put("Command", &Variant::from_u32(command))?;
        request.put("CommandType", &Variant::from_u32(command_type))?;
        request.put("Size", &Variant::from_u32(data.len() as u32))?;
        if !data.is_empty() {
            request.put("hpqBData", &Variant::from_bytes(data)?)?;
        }
        let method = format!("hpqBIOSInt{out_size}");
        let input = conn.wmi.class(INTERFACE_CLASS)?.method_input(&method)?;
        input.put("InData", &Variant::from_object(&request)?)?;
        let output = conn.wmi.exec_method(&conn.target, &method, &input)?;
        let reply = output.get("OutData")?.object().context("OutData")?;
        let code = reply.get("rwReturnCode")?.u32().context("rwReturnCode")?;
        if code != 0 {
            return Err(BiosError { op: command_type, code }.into());
        }
        if out_size == 0 {
            return Ok(Vec::new());
        }
        reply.get("Data")?.bytes().context("Data")
    }
}

/// Fan levels: 0 is off and is allowed (HP's own tables ask for it); 1..17 are refused because no fan holds them
/// (raised to the floor 18); above 255 clamps. Anything negative is a sentinel that escaped from somewhere above:
/// the safe reading of "I do not know" is the floor, never stopped.
pub const ABSOLUTE_FLOOR: i32 = 18;
fn level(v: i32) -> u8 {
    if v == 0 { 0 } else { v.min(255).max(ABSOLUTE_FLOOR) as u8 }
}

impl Hardware for Bios {
    fn is_demo(&self) -> bool {
        false
    }

    fn call_cmd(&self, command: u32, command_type: u32, data: &[u8], out_size: usize) -> Result<Vec<u8>> {
        Bios::call_cmd(self, command, command_type, data, out_size) // the inherent method (a path call picks it before this one)
    }

    fn get_fan_count(&self) -> Result<i32> {
        let d = self.call(OP_FAN_COUNT, &Z4, 4)?;
        Ok(d.first().map_or(-1, |b| *b as i32))
    }

    /// How many fans this machine has. 0x2C answers with one nibble per fan (OmenMon's FanType: 0 none, 1 CPU, 2 GPU,
    /// 3 exhaust, 4 pump, 5 intake). Falls back to the fan table when 0x2C will not answer.
    fn get_fan_count_passive(&self) -> Result<i32> {
        let mut n = 0;
        let mut last_bios: Option<anyhow::Error> = None;
        match self.call(OP_FAN_TYPE, &Z4, 128) {
            Ok(t) => {
                if let Some(b) = t.first() {
                    // Two nibbles in a byte, and only 1..5 are fan types.
                    for i in 0..2 {
                        let nib = (b >> (i * 4)) & 0xF;
                        if (1..=5).contains(&nib) {
                            n += 1;
                        }
                    }
                }
            }
            Err(e) => {
                if bios_code(&e).is_some() {
                    last_bios = Some(e);
                }
            }
        }
        let mut asked = false;
        if n == 0 {
            match self.call(OP_FAN_TABLE_GET, &Z4, 128) {
                Ok(d) => {
                    if let Some(b) = d.first() {
                        n = *b as i32;
                        asked = true;
                    }
                }
                Err(e) => {
                    if bios_code(&e).is_some() {
                        last_bios = Some(e);
                    }
                }
            }
        }
        // A Victus 16-d1xxx (board 8A26) declares one fan and then reports two live speeds: believe the speeds,
        // but only ever upwards (0x2D reads 0 for a stopped fan, so a pair of zeroes proves nothing).
        if n == 1 {
            match self.call(OP_FAN_LEVEL_GET, &Z4, 128) {
                Ok(lv) => {
                    if lv.len() > 1 && lv[0] > 0 && lv[1] > 0 {
                        n = 2;
                    }
                }
                Err(e) => {
                    if bios_code(&e).is_some() {
                        last_bios = Some(e);
                    }
                }
            }
        }
        // `asked` tells a firmware that answered zero from one that would not answer at all.
        if n > 0 {
            return Ok(n);
        }
        if asked {
            return Ok(0);
        }
        if let Some(e) = last_bios {
            return Err(e);
        }
        Ok(-1)
    }

    fn get_fan_table_max(&self) -> Result<i32> {
        let d = self.call(OP_FAN_TABLE_GET, &Z4, 128)?;
        if d.len() < 2 {
            return Ok(-1);
        }
        let n = (d[1] as usize).min(40);
        let mut top = -1;
        for i in 0..n {
            let o = 2 + 3 * i;
            if o + 1 >= d.len() {
                break;
            }
            top = top.max(d[o].max(d[o + 1]) as i32);
        }
        Ok(top)
    }

    fn get_fan_levels(&self) -> Result<[i32; 2]> {
        let d = self.call(OP_FAN_LEVEL_GET, &Z4, 128)?;
        Ok([
            d.first().map_or(-1, |b| *b as i32),
            d.get(1).map_or(-1, |b| *b as i32),
        ])
    }

    fn get_temperature(&self) -> Result<i32> {
        let d = self.call(OP_TEMP, &[1, 0, 0, 0], 4)?;
        Ok(d.first().map_or(-1, |b| *b as i32))
    }

    fn get_max_fan(&self) -> Result<bool> {
        let d = self.call(OP_MAX_FAN_GET, &Z4, 4)?;
        Ok(d.first().is_some_and(|b| b & 1 != 0))
    }

    fn get_gpu_power(&self) -> Result<GpuPowerState> {
        let d = self.call(OP_GPU_POWER_GET, &Z4, 4)?;
        let mut g = GpuPowerState::default();
        if d.len() >= 4 {
            g.custom_tgp = d[0] != 0;
            g.ppab = d[1] != 0;
            g.d_state = d[2] as i32;
            g.peak_temp = d[3] as i32;
        }
        Ok(g)
    }

    fn get_system_info(&self) -> Result<SystemInfo> {
        let d = self.call(OP_SYSTEM_DATA, &Z4, 128)?;
        let mut s = SystemInfo { raw: d.clone(), ..Default::default() };
        // rc 0 and nothing in it is not an answer. Every OMEN and Victus reports something here (bytes 0-1 usually, the
        // adapter wattage). A Pavilion Gaming 15 (87B1) returns 128 zero bytes with rc 0: that is "no data", not
        // "thermal policy v0", so such a board stays read-only unless a readback says otherwise.
        if d.len() >= 9 && d.iter().any(|b| *b != 0) {
            s.valid = true;
            s.thermal_policy = d[3] as i32;
            s.sw_fan_control = d[4] & 1 != 0;
            s.default_pl4 = d[5] as i32;
            s.default_concurrent_tdp = d[8] as i32;
            s.gpu_modes = d[7] as i32;
        }
        Ok(s)
    }

    // Decompiled from OGH PerformanceControlHelper.SetFanMode: {0xFF, mode, Convert.ToByte(fanControlByBios), 0}
    fn set_mode(&self, mode: u8, fan_control_by_bios: bool) -> Result<()> {
        self.call(OP_SET_MODE, &[0xFF, mode, fan_control_by_bios as u8, 0], 0).map(drop)
    }

    fn set_max_fan(&self, on: bool) -> Result<()> {
        self.call(OP_MAX_FAN_SET, &[on as u8], 0).map(drop)
    }

    fn set_fan_levels(&self, fan1: i32, fan2: i32) -> Result<()> {
        // OGH on this machine sends a 128-byte buffer with the two levels in front; mirror it exactly.
        let mut d = [0u8; 128];
        d[0] = level(fan1);
        d[1] = level(fan2);
        self.call(OP_FAN_LEVEL_SET, &d, 0).map(drop)
    }

    fn set_concurrent_tdp(&self, watts: i32) -> Result<()> {
        self.call(OP_CPU_POWER_SET, &[0xFF, 0xFF, 0xFF, watts.clamp(0, 255) as u8], 0).map(drop)
    }

    fn set_cpu_power_limits(&self, pl1: i32, pl2: i32) -> Result<()> {
        // 0xFF is "leave unchanged", so a limit can never be sent as 255; 15..125 W is every value OGH has sent.
        let a = pl1.clamp(15, 125);
        let b = pl2.min(125).max(a);
        self.call(OP_CPU_POWER_SET, &[b as u8, a as u8, 0xFF, 0xFF], 0).map(drop)
    }

    fn set_gpu_power(&self, custom_tgp: bool, ppab: bool, peak_temp: i32) -> Result<()> {
        self.call(OP_GPU_POWER_SET, &[custom_tgp as u8, ppab as u8, 1, peak_temp.clamp(0, 255) as u8], 0).map(drop)
    }

    // Four zero bytes, not an empty buffer: hpqBDataIn sizes the input from Size, so an empty one reaches the firmware as
    // a 16 byte buffer and ACPI methods that build fields at fixed offsets fault (mainline hp-wmi pads every input).
    fn get_gpu_mode(&self) -> Result<i32> {
        let d = self.call_cmd(CMD_BIOS_READ, OP_GPU_MODE, &Z4, 4)?;
        Ok(d.first().map_or(-1, |b| (b & 0x7F) as i32))
    }

    fn set_gpu_mode(&self, mode: i32) -> Result<()> {
        match self.call_cmd(CMD_BIOS_WRITE, OP_GPU_MODE, &[(mode & 0x7F) as u8, 0, 0, 0], 0) {
            Ok(_) => Ok(()),
            Err(e) => {
                // rc 6 is not a refusal here: OGH sends the same payload on 8BC2, gets the same 6, and the mode has
                // changed by the next boot. It reads as "accepted, restart to apply".
                if bios_code(&e) == Some(6) {
                    crate::log::write("graphics mode: rc 6, taken as accepted pending restart");
                    Ok(())
                } else {
                    Err(e)
                }
            }
        }
    }
}
