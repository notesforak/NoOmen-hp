// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Ec.cs. The embedded controller, through the driver.
//
// The EC is the chip that actually runs the fans; the WMI mailbox is the firmware relaying requests to it. On most boards the relay
// works and this file is only ever read from. On a few it refuses fan levels outright (878A answers rc 46 forever), and there the
// only way to the fans is the EC's own registers, reached through ports 0x62 and 0x66 with the handshake the ACPI specification
// describes (section 12, "Embedded Controller").
//
// Two things this file is careful about, both from other people's bug reports:
//  * Writing the classic addresses on a 2025 OMEN MAX corrupts EC state until the Caps Lock LED blinks in panic (OmenCore issue
//    #60), so those boards get no map at all and writes are limited to the map's own list.
//  * The EC also answers the battery, the lid and the keyboard. Flood it and its ACPI transactions time out (Event 13), Windows
//    loses the battery reading and runs the critical-battery action, which is a shutdown on a plugged-in laptop (OmenCore 2.8.6).
//    So every wait is bounded and a controller that times out is left be.
//
// The map is OmenMon's (Hardware/EcData.cs), agreeing with omen-fan's probes and OmenCore's code: 0x34/0x35 set each fan in rpm/100,
// 0x62 hands manual control over with 0x06 and back with 0x00, and 0x63 is the countdown after which the EC takes the fans back,
// which is the 120 s expiry the mailbox path keeps alive with 0x10.

use crate::driver::PawnIoModule;
use crate::engine::EcFans;
use crate::log;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// ---------- the ports ----------
/// The two EC ports, however they are reached. Err = a Win32 error.
pub trait EcPorts: Send + Sync {
    fn read(&self, port: u8) -> Result<u8, u32>;
    fn write(&self, port: u8, value: u8) -> Result<(), u32>;
}

/// The ports through PawnIO's LpcACPIEC module, which allows exactly 0x62 and 0x66.
pub struct PawnIoEcPorts {
    m: PawnIoModule,
}

impl PawnIoEcPorts {
    pub fn new(module: PawnIoModule) -> PawnIoEcPorts {
        PawnIoEcPorts { m: module }
    }
}

impl EcPorts for PawnIoEcPorts {
    fn read(&self, port: u8) -> Result<u8, u32> {
        let mut o = [0u64; 1];
        self.m.execute("ioctl_pio_read", &[port as u64], &mut o)?;
        Ok(o[0] as u8)
    }
    fn write(&self, port: u8, value: u8) -> Result<(), u32> {
        self.m.execute("ioctl_pio_write", &[port as u64, value as u64], &mut [])?;
        Ok(())
    }
}

// ---------- the map ----------
/// Where things are in this generation's EC. Every address is a claim with a source behind it.
#[derive(Clone, Debug)]
pub struct EcMap {
    pub name: String,
    pub cpu_temp: u8, // CPUT: degrees C
    pub gpu_temp: u8, // GPTM: degrees C
    pub rpm1: u8,     // RPM1/2: 16-bit little-endian rpm per fan
    pub rpm2: u8,     // RPM3/4
    pub fan_set1: u8, // SRP1: rpm/100, the mailbox's own unit
    pub fan_set2: u8, // SRP2
    pub fan_set_pct1: u8, // XSS1: the same thing as a percentage
    pub fan_set_pct2: u8, // XSS2
    /// Which pair actually drives the fans here. Both exist on every HP board anyone has looked at, only one is wired
    /// to anything; only ProbeFanWrite can answer it (its answer is kept in the file Engine.EcPairPath names).
    pub use_percent: bool,
    pub manual: u8, // OMCC
    pub manual_on: u8,
    pub manual_off: u8,
    // XFCD counts down and hands the fans back at zero; zero itself is "no timeout". Ohman refreshes every tick and uses
    // the timeout as the backstop: if Ohman dies, the fans are the controller's again within `countdown_hold` seconds.
    pub countdown: u8,
    pub countdown_release: u8,
    pub countdown_hold: u8,
    pub mode: u8,   // HPCM: read for the report only
    pub charge: u8, // XBCH: read for the report only
}

impl EcMap {
    /// The 2018-2022 OMEN layout: OmenMon (developed on 8A14), omen-fan (16-c0140AX), OmenCore (8574 fan control
    /// confirmed in the field). Not the 2025 OMEN MAX, whose layout differs.
    pub fn legacy() -> EcMap {
        EcMap {
            name: "OMEN 2018-2022 (OmenMon / omen-fan map)".to_string(),
            cpu_temp: 0x57,
            gpu_temp: 0xB7,
            rpm1: 0xB0,
            rpm2: 0xB2,
            fan_set1: 0x34,
            fan_set2: 0x35,
            fan_set_pct1: 0x2C,
            fan_set_pct2: 0x2D,
            use_percent: false,
            manual: 0x62,
            manual_on: 0x06,
            manual_off: 0x00,
            countdown: 0x63,
            countdown_release: 0x01,
            countdown_hold: 0xFF,
            mode: 0x95,
            charge: 0x96,
        }
    }

    /// Every register a write may touch. Anything else is refused in code, whatever the caller.
    pub fn may_write(&self, reg: u8) -> bool {
        [self.fan_set1, self.fan_set2, self.fan_set_pct1, self.fan_set_pct2, self.manual, self.countdown].contains(&reg)
    }

    /// A fan level in the mailbox's unit (rpm/100) as this board's registers want it.
    pub fn encode(&self, level: i32, ceiling: i32) -> u8 {
        if level <= 0 {
            return 0;
        }
        if !self.use_percent {
            return level.min(255) as u8;
        }
        let pct = (100.0 * level as f64 / ceiling.max(1) as f64).round_ties_even() as i32;
        pct.clamp(0, 100) as u8
    }
}

/// One read of everything the map names. -1 where the read failed.
#[derive(Clone, Copy, Debug)]
pub struct EcReading {
    pub cpu: i32,
    pub gpu: i32,
    pub rpm1: i32,
    pub rpm2: i32,
    pub manual: i32,
    pub countdown: i32,
    pub mode: i32,
    pub charge: i32,
}

impl Default for EcReading {
    fn default() -> Self {
        EcReading { cpu: -1, gpu: -1, rpm1: -1, rpm2: -1, manual: -1, countdown: -1, mode: -1, charge: -1 }
    }
}

impl EcReading {
    pub fn any(&self) -> bool {
        self.cpu >= 0 || self.rpm1 >= 0 || self.manual >= 0
    }
}

// ---------- the shared lock Global\Access_EC ----------
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attrs: *mut SecurityAttributes, initial_owner: i32, name: *const u16) -> *mut c_void;
    fn OpenMutexW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
    fn ReleaseMutex(h: *mut c_void) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl: *const u16, revision: u32, out: *mut *mut c_void, size: *mut u32) -> i32;
}

pub struct NamedMutex(*mut c_void);
// Waited on and released on the same thread inside `locked`; the handle itself is just a number.
unsafe impl Send for NamedMutex {}
unsafe impl Sync for NamedMutex {}

impl NamedMutex {
    /// True when we now own it (a mutex abandoned by a dead owner counts: we own it all the same).
    pub fn wait(&self, ms: u32) -> bool {
        let r = unsafe { WaitForSingleObject(self.0, ms) };
        r == 0 || r == 0x80
    }
    pub fn release(&self) {
        unsafe { ReleaseMutex(self.0) };
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The shared lock, created so that anyone can open it afterwards. OmenMon does the same; an admin-only mutex would make the next
/// tool fail to open it and go ahead without it, which is worse.
pub fn open_mutex(name: &str) -> Option<NamedMutex> {
    let wname: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        // Everyone: full control.
        let sddl: Vec<u16> = "D:(A;;GA;;;WD)".encode_utf16().chain(std::iter::once(0)).collect();
        let mut desc: *mut c_void = std::ptr::null_mut();
        let mut size = 0u32;
        let have_desc = ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut desc, &mut size) != 0;
        let mut attrs = SecurityAttributes { length: std::mem::size_of::<SecurityAttributes>() as u32, descriptor: if have_desc { desc } else { std::ptr::null_mut() }, inherit: 0 };
        let h = CreateMutexW(&mut attrs, 0, wname.as_ptr());
        let err = GetLastError();
        if have_desc {
            LocalFree(desc);
        }
        if !h.is_null() {
            return Some(NamedMutex(h));
        }
        if err == 5 {
            // ERROR_ACCESS_DENIED: somebody else made it with a tighter list. SYNCHRONIZE | MUTEX_MODIFY_STATE.
            let h2 = OpenMutexW(0x0010_0000 | 0x0001, 0, wname.as_ptr());
            if !h2.is_null() {
                return Some(NamedMutex(h2));
            }
        }
        None
    }
}

// ---------- the controller ----------
const DATA_PORT: u8 = 0x62;
const COMMAND_PORT: u8 = 0x66;
const CMD_READ: u8 = 0x80;
const CMD_WRITE: u8 = 0x81;
const OBF: u8 = 0x01; // status bits: output buffer full
const IBF: u8 = 0x02; // input buffer full
const WAIT_POLLS: i32 = 400; // bounded: ~20 ms of polling, then 1 ms sleeps, never more than ~400 ms
const MUTEX_WAIT_MS: u32 = 250;
const TIMEOUTS_BEFORE_REST: i32 = 5;
const REST: Duration = Duration::from_secs(600);

struct EcState {
    timeouts: i32,
    rest_until: Option<Instant>,
    last_error: String,
    last_written: HashMap<u8, (u8, Instant)>,
    entry_manual: i32,
    entry_countdown: i32,
}

pub struct EmbeddedController {
    map: Mutex<EcMap>,
    ports: Box<dyn EcPorts>,
    mutex: Option<NamedMutex>, // Global\Access_EC: OmenMon, LibreHardwareMonitor, OmenCore and HWiNFO all take it
    bus: Mutex<()>,            // one transaction at a time (C# `sync`)
    st: Mutex<EcState>,
}

impl EmbeddedController {
    pub fn new(ports: Box<dyn EcPorts>, map: EcMap) -> EmbeddedController {
        EmbeddedController {
            map: Mutex::new(map),
            ports,
            mutex: open_mutex(r"Global\Access_EC"),
            bus: Mutex::new(()),
            st: Mutex::new(EcState { timeouts: 0, rest_until: None, last_error: String::new(), last_written: HashMap::new(), entry_manual: -1, entry_countdown: -1 }),
        }
    }

    fn stg(&self) -> std::sync::MutexGuard<'_, EcState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A copy of the map as it is now (the engine sets `use_percent` after the pair probe).
    pub fn map(&self) -> EcMap {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set_use_percent(&self, on: bool) {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).use_percent = on;
    }

    pub fn timeouts(&self) -> i32 {
        self.stg().timeouts
    }
    pub fn last_error_text(&self) -> String {
        self.stg().last_error.clone()
    }
    fn set_error(&self, s: String) {
        self.stg().last_error = s;
    }

    /// Resting after repeated timeouts. Callers on the fan path fall back to the mailbox meanwhile.
    pub fn is_resting(&self) -> bool {
        self.stg().rest_until.is_some_and(|t| Instant::now() < t)
    }

    // ---------- the handshake ----------
    fn status(&self) -> Option<u8> {
        self.ports.read(COMMAND_PORT).ok()
    }
    fn wait_for(&self, bit: u8, set: bool) -> bool {
        for i in 0..WAIT_POLLS {
            let Some(s) = self.status() else { return false };
            if ((s & bit) != 0) == set {
                return true;
            }
            if i >= 20 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        false
    }
    /// A byte left in the output buffer by an earlier, interrupted transaction would be handed to us as the answer to this
    /// one. Take it out first.
    fn drain(&self) {
        if let Some(s) = self.status() {
            if (s & OBF) != 0 {
                let _ = self.ports.read(DATA_PORT);
            }
        }
    }
    fn read_raw(&self, reg: u8) -> Option<u8> {
        self.drain();
        if !self.wait_for(IBF, false) || self.ports.write(COMMAND_PORT, CMD_READ).is_err() {
            return None;
        }
        if !self.wait_for(IBF, false) || self.ports.write(DATA_PORT, reg).is_err() {
            return None;
        }
        if !self.wait_for(OBF, true) {
            return None;
        }
        self.ports.read(DATA_PORT).ok()
    }
    fn write_raw(&self, reg: u8, value: u8) -> bool {
        if !self.wait_for(IBF, false) || self.ports.write(COMMAND_PORT, CMD_WRITE).is_err() {
            return false;
        }
        if !self.wait_for(IBF, false) || self.ports.write(DATA_PORT, reg).is_err() {
            return false;
        }
        if !self.wait_for(IBF, false) || self.ports.write(DATA_PORT, value).is_err() {
            return false;
        }
        self.wait_for(IBF, false)
    }

    /// Run one or more transactions under the lock. False when the lock is busy, the controller is resting, or the body reported a
    /// failure; a timeout counts towards the rest.
    fn locked(&self, what: &str, body: impl FnOnce() -> bool) -> bool {
        if self.is_resting() {
            let t = self.stg().timeouts;
            self.set_error(format!("EC resting after {t} timeouts"));
            return false;
        }
        let _bus = self.bus.lock().unwrap_or_else(|e| e.into_inner());
        let mut held = false;
        if let Some(m) = &self.mutex {
            // 0 = WAIT_OBJECT_0, 0x80 = WAIT_ABANDONED (we own it all the same)
            let r = unsafe { WaitForSingleObject(m.0, MUTEX_WAIT_MS) };
            held = r == 0 || r == 0x80;
            if !held {
                self.set_error("EC busy (another program holds it)".to_string());
                return false;
            }
        }
        let ok = body();
        {
            let mut st = self.stg();
            if ok {
                st.timeouts = 0;
                st.last_error.clear();
            } else {
                st.timeouts += 1;
                if st.last_error.is_empty() {
                    st.last_error = format!("EC did not answer ({what})");
                }
                if st.timeouts >= TIMEOUTS_BEFORE_REST {
                    st.rest_until = Some(Instant::now() + REST);
                    log::write(&format!("EC: {} timeouts in a row; leaving it alone for {} minutes", st.timeouts, REST.as_secs() / 60));
                }
            }
        }
        if held {
            if let Some(m) = &self.mutex {
                unsafe { ReleaseMutex(m.0) };
            }
        }
        ok
    }

    // ---------- what callers use ----------
    pub fn read_byte(&self, reg: u8) -> Option<u8> {
        let mut v = None;
        self.locked(&format!("read 0x{reg:02X}"), || {
            v = self.read_raw(reg);
            v.is_some()
        });
        v
    }

    /// Forget what was written, so the next write is sent whatever it is.
    fn forget(&self) {
        self.stg().last_written.clear();
    }

    /// A write, to a register on the map's own list only. Repeating a value the register already holds is skipped for five seconds:
    /// the fan path calls every tick and the EC does not need telling twice.
    pub fn write_byte(&self, reg: u8, value: u8) -> bool {
        let map = self.map();
        if !map.may_write(reg) {
            let e = format!("0x{reg:02X} is not a register this map allows writing");
            log::write(&format!("EC: refused write to {e}"));
            self.set_error(e);
            return false;
        }
        // Never for a register the controller changes by itself. The countdown is decremented in hardware, so "we already wrote 255
        // to it" is no reason to believe it still says 255 - and with the fan tick at five seconds and this window at five seconds,
        // whether the refresh was sent came down to jitter.
        if reg != map.countdown {
            if let Some((had, at)) = self.stg().last_written.get(&reg) {
                if *had == value && at.elapsed().as_secs_f64() < 5.0 {
                    return true;
                }
            }
        }
        let ok = self.locked(&format!("write 0x{reg:02X}"), || self.write_raw(reg, value));
        if ok {
            self.stg().last_written.insert(reg, (value, Instant::now()));
        }
        ok
    }

    /// Everything on the map in one hold of the lock, for the panel and the report.
    pub fn read(&self) -> EcReading {
        let map = self.map();
        let mut r = EcReading::default();
        self.locked("snapshot", || {
            if let Some(v) = self.read_raw(map.cpu_temp) {
                r.cpu = v as i32;
            }
            if let Some(v) = self.read_raw(map.gpu_temp) {
                r.gpu = v as i32;
            }
            if let (Some(lo), Some(hi)) = (self.read_raw(map.rpm1), self.read_raw(map.rpm1.wrapping_add(1))) {
                r.rpm1 = lo as i32 | ((hi as i32) << 8);
            }
            if let (Some(lo), Some(hi)) = (self.read_raw(map.rpm2), self.read_raw(map.rpm2.wrapping_add(1))) {
                r.rpm2 = lo as i32 | ((hi as i32) << 8);
            }
            if let Some(v) = self.read_raw(map.manual) {
                r.manual = v as i32;
            }
            if let Some(v) = self.read_raw(map.countdown) {
                r.countdown = v as i32;
            }
            if let Some(v) = self.read_raw(map.mode) {
                r.mode = v as i32;
            }
            if let Some(v) = self.read_raw(map.charge) {
                r.charge = v as i32;
            }
            r.any()
        });
        r
    }

    /// What the controller looked like before Ohman touched it, taken once on the way in.
    ///
    /// 0x62 is not Ohman's register. The firmware's own mailbox relay reads it to decide whether a fan level arriving on 0x2E gets
    /// passed to the fans, so whatever is in it belongs to the firmware and handing the fans back means putting that value back, not
    /// writing the zero that looks like "off" from this side.
    fn claim(&self) {
        if self.stg().entry_manual >= 0 {
            return;
        }
        let map = self.map();
        if let Some(v) = self.read_byte(map.manual) {
            self.stg().entry_manual = v as i32;
        }
        if let Some(v) = self.read_byte(map.countdown) {
            self.stg().entry_countdown = v as i32;
        }
    }

    /// Take the fans and set both levels, in the mailbox's unit (rpm/100). Manual mode is asserted first and read back after: a
    /// controller that does not keep 0x06 in the manual register is not one this map fits, and the caller must stop using it. The
    /// countdown is set to its maximum so the hold outlives the caller's own 5 s tick many times over; the caller still calls every
    /// tick, and a repeat is free.
    pub fn hold_fans_levels(&self, level1: i32, level2: i32, ceiling: i32) -> bool {
        self.claim();
        let map = self.map();
        let l1 = map.encode(level1, ceiling);
        let l2 = map.encode(level2, ceiling);
        let (r1, r2) = if map.use_percent { (map.fan_set_pct1, map.fan_set_pct2) } else { (map.fan_set1, map.fan_set2) };
        if !self.write_byte(map.manual, map.manual_on) {
            return false;
        }
        if !self.write_byte(r1, l1) || !self.write_byte(r2, l2) {
            return false;
        }
        if !self.write_byte(map.countdown, map.countdown_hold) {
            return false;
        }
        let Some(check) = self.read_byte(map.manual) else { return false };
        if check != map.manual_on {
            self.set_error(format!("manual register reads 0x{check:02X} after writing 0x{:02X}; this EC does not follow the map", map.manual_on));
            return false;
        }
        true
    }

    /// Hand the fans back: the control registers restored to the values they held before Ohman wrote them, and nothing set to zero.
    ///
    /// 1.1 did the opposite of both and shipped a laptop with two stopped fans and no way back. It wrote 0x62 = 0x00 because that is
    /// "BIOS control" in omen-fan, where it is the right answer because omen-fan is the only writer. Here it is not: the firmware
    /// relay behind the WMI mailbox reads the same byte, and with it clear the relay silently dropped every level Ohman sent
    /// afterwards. The log shows it exactly, with 0x2E given 49/49 and 0x2D reading back 0/0 ten seconds later on the same machine.
    /// Max fan went the same way, which is why the thermal guard could do nothing at 98 C. Clearing the level registers on top of
    /// that is what made the state stopped rather than merely stale.
    ///
    /// So: put back what was found, and leave the last level alone. It is a speed the machine was happy to run at, and whoever takes
    /// over replaces it on their next write. A stale high level is survivable and a stale zero is not.
    pub fn release_fans_now(&self) -> bool {
        self.forget();
        let map = self.map();
        let (em, ec) = {
            let st = self.stg();
            (st.entry_manual, st.entry_countdown)
        };
        // Restore only what was actually taken. When the snapshot failed there is nothing to give back, and writing a guessed 0x00
        // here is precisely the bug: it is the value that tells the firmware relay to stop passing fan levels on, and picking it as
        // a fallback would reintroduce it on the one path where the EC is least well understood.
        let mut ok = true;
        if em >= 0 {
            ok &= self.write_byte(map.manual, em as u8);
        }
        if ec >= 0 {
            ok &= self.write_byte(map.countdown, ec as u8);
        }
        let mut st = self.stg();
        st.entry_manual = -1;
        st.entry_countdown = -1;
        ok
    }

    /// Did the fans actually come back? Called after a release on the way out of manual control, because a release that silently
    /// did not take is the one failure here that can hurt somebody. Writes a survivable level through the controller if they are
    /// still stopped.
    pub fn confirm_fans_running(&self, safe_level: i32, ceiling: i32) -> bool {
        std::thread::sleep(Duration::from_millis(3000));
        let r = self.read();
        if r.rpm1 > 300 || r.rpm2 > 300 {
            return true; // turning
        }
        // A tachometer that did not answer has confirmed nothing, and this is the one place a guess is not allowed: the fans were
        // just stopped on purpose, so no answer is treated the same as no movement.
        let seen = if r.rpm1 < 0 { "could not be read".to_string() } else { format!("still read {}/{} rpm", r.rpm1, r.rpm2) };
        log::write(&format!("EC: fans {seen} after handing control back; forcing {safe_level}"));
        self.forget();
        self.hold_fans_levels(safe_level, safe_level, ceiling);
        false
    }

    /// Which register pair drives the fans here, found by driving them. Everything else about this controller can be checked by
    /// reading it; this cannot, because both pairs accept a write and only one is connected. Only ever asks for more air than is
    /// already moving, and hands the fans back in a finally whatever happens. Fifteen seconds.
    /// Returns (the report text, pair): pair 0 nothing moved the fans, 1 the rpm pair did, 2 the percent pair did.
    pub fn probe_fan_write(&self, safe_level: i32, ceiling: i32) -> (String, i32) {
        let mut pair = 0;
        let mut sb = String::new();
        self.claim();
        let rest = self.average_rpm();
        if rest < 0 {
            return ("  the tachometers did not answer, so there is nothing to measure a change against\n".to_string(), 0);
        }
        sb.push_str(&format!("  fans at rest:    {rest} rpm\n"));
        if rest > 4200 {
            sb.push_str("  NOTE: the fans are already fast, so a rise may not be visible. Run this on an idle machine.\n");
        }
        let map = self.map();
        for pass in 0..2 {
            let pct = pass == 1;
            let (r1, r2) = if pct { (map.fan_set_pct1, map.fan_set_pct2) } else { (map.fan_set1, map.fan_set2) };
            let v: u8 = if pct { 80 } else { 50 };
            let what = format!("0x{r1:02X}/0x{r2:02X} = {v}{}", if pct { "%" } else { " (rpm/100)" });
            self.forget();
            // Per pass, because the release at the end of the previous one gave the snapshot back and cleared it. Without this the
            // second pass takes control without recording what it took, and the release below has nothing to restore and leaves
            // the machine in manual.
            self.claim();
            let taken = self.write_byte(map.manual, map.manual_on)
                && self.write_byte(map.countdown, map.countdown_hold)
                && self.write_byte(r1, v)
                && self.write_byte(r2, v);
            if !taken {
                sb.push_str(&format!("  {what:<27}the write was refused ({})\n", self.last_error_text()));
                continue;
            }
            std::thread::sleep(Duration::from_millis(5000));
            let now = self.average_rpm();
            let rise = now - rest;
            sb.push_str(&format!(
                "  {what:<27}{now} rpm, {}{rise}{}\n",
                if rise >= 0 { "+" } else { "" },
                if rise > 400 { "   <-- this pair drives the fans on this board" } else { "   no change" }
            ));
            if rise > 400 && pair == 0 {
                pair = if pct { 2 } else { 1 };
            }
            self.release_fans_now(); // not zero-with-manual-on, which is a stopped fan
            std::thread::sleep(Duration::from_millis(2500));
        }
        // (the C# `finally`: nothing above can return early with the fans held, every path comes through here)
        let released = self.release_fans_now();
        // Not "we wrote the register", but "the fans are turning". This test is the one thing in Ohman that deliberately stops
        // somebody's fans for a few seconds, so it does not get to walk away on the strength of a write that returned true.
        let spinning = self.confirm_fans_running(safe_level, ceiling);
        if released && spinning {
            sb.push_str("  fans handed back to the controller and turning again.\n");
        } else if spinning {
            sb.push_str(&format!("  handover reported an error ({}) but the fans are turning.\n", self.last_error_text()));
        } else {
            sb.push_str(&format!("  fans did not restart on their own, so they are being held at {safe_level} instead. Please say so in the issue.\n"));
        }
        (sb, pair)
    }

    fn average_rpm(&self) -> i32 {
        let (mut sum, mut n) = (0, 0);
        for _ in 0..3 {
            let r = self.read();
            if r.rpm1 >= 0 {
                sum += r.rpm1;
                n += 1;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        if n > 0 { sum / n } else { -1 }
    }

    /// Does this controller actually follow the map? Asked once, on the machine, before anything is written - which is worth more
    /// than any list of board ids, because it is evidence rather than a guess about what a number near another number means.
    ///
    /// Four questions, cheapest first. The control register is a two-valued thing: if it holds anything but the two fan-control
    /// states then this address is not that register here, and that is the one that takes the fans away from the firmware. The
    /// temperature register has to read like a temperature, and has to agree with the CPU's own sensor when the driver can supply
    /// one. The tachometers have to read like fan speeds, and have to agree with the firmware's own answer when it will give one.
    /// Ok(what it saw) or Err(why not).
    pub fn verify(&self, mailbox_rpm: &[i32], die_temp: f64) -> Result<String, String> {
        let mut r = self.read();
        // -1 is a register that did not answer in time, not a value. One such read rejected the map on 8E35 for a whole session
        // (#87), while the start before fitted and every later reading agreed. Ask once more when any register the check needs did
        // not answer. Reads only.
        if r.cpu < 0 || r.rpm1 < 0 || r.rpm2 < 0 || r.manual < 0 {
            std::thread::sleep(Duration::from_millis(250));
            r = self.read();
        }
        let map = self.map();
        verify_reading(&r, Some(&map), mailbox_rpm, die_temp, &self.last_error_text())
    }
}

pub fn verify_reading(r: &EcReading, map: Option<&EcMap>, mailbox_rpm: &[i32], die_temp: f64, last_error: &str) -> Result<String, String> {
    if !r.any() {
        return Err(if !last_error.is_empty() { last_error.to_string() } else { "the EC did not answer".to_string() });
    }
    if let Some(m) = map {
        if r.manual != m.manual_off as i32 && r.manual != m.manual_on as i32 {
            let shown = if r.manual < 0 { "??".to_string() } else { format!("{:02X}", r.manual) };
            return Err(format!("0x{:02X} reads 0x{shown}, which is not a fan-control state", m.manual));
        }
    }
    // A temperature register that reads exactly zero is one this board does not populate, not one that is lying: 878A, the board
    // this route exists for, has its fans at the map's addresses and nothing at 0x57. Rejecting the map over it left both 878A
    // owners with no fan control. An absent temperature takes nothing away from the fan registers; it only means the tachometers
    // have to carry the proof on their own, so that check stops being optional below.
    let cpu_reg = map.map_or(0x57u8, |m| m.cpu_temp);
    let temp_absent = r.cpu == 0;
    if !temp_absent {
        if r.cpu < 0 {
            return Err(format!("0x{cpu_reg:02X} did not answer"));
        }
        if r.cpu < 20 || r.cpu > 110 {
            return Err(format!("0x{cpu_reg:02X} reads {}, which is not a temperature", r.cpu));
        }
        if !die_temp.is_nan() && (r.cpu as f64 - die_temp).abs() > 25.0 {
            return Err(format!("it reads {} where the CPU itself reads {:.0}", r.cpu, die_temp));
        }
    }
    if r.rpm1 < 0 || r.rpm1 > 9000 || r.rpm2 < 0 || r.rpm2 > 9000 {
        return Err(format!("fan speeds of {} and {} are not rpm", r.rpm1, r.rpm2));
    }

    let has_f1 = !mailbox_rpm.is_empty() && mailbox_rpm[0] >= 0;
    let has_f2 = mailbox_rpm.len() > 1 && mailbox_rpm[1] >= 0;

    if temp_absent && !has_f1 && !has_f2 {
        return Err(format!("no temperature at 0x{cpu_reg:02X} and no firmware fan speed to check the tachometers against"));
        // Stopped fans agreeing at zero are still accepted below: this runs once, when the driver opens, and a board started cold
        // would otherwise lose the EC route (the only fan control 878A and 8786 have) all session.
    }

    if has_f1 {
        let want = mailbox_rpm[0] * 100;
        let slack = 500i32.max(want / 4);
        if (r.rpm1 - want).abs() > slack {
            return Err(format!("fan 1 reads {} rpm where the firmware reads {want}", r.rpm1));
        }
    }
    if has_f2 {
        let want = mailbox_rpm[1] * 100;
        let slack = 500i32.max(want / 4);
        if (r.rpm2 - want).abs() > slack {
            return Err(format!("fan 2 reads {} rpm where the firmware reads {want}", r.rpm2));
        }
    }

    Ok(format!(
        "{}, fans {}/{} rpm, control 0x{:02X}",
        if temp_absent { "no temperature register".to_string() } else { format!("CPU {} C", r.cpu) },
        r.rpm1,
        r.rpm2,
        r.manual
    ))
}

impl EcFans for EmbeddedController {
    fn hold_fans(&self, l1: i32, l2: i32, ceiling: i32) -> bool {
        self.hold_fans_levels(l1, l2, ceiling)
    }
    fn release_fans(&self) -> bool {
        self.release_fans_now()
    }
    fn last_error(&self) -> String {
        self.last_error_text()
    }
    fn resting(&self) -> bool {
        self.is_resting()
    }
    fn map_name(&self) -> String {
        self.map().name
    }
    fn timeouts(&self) -> i32 {
        EmbeddedController::timeouts(self)
    }
    fn read_all(&self) -> EcReading {
        self.read()
    }
    fn probe_fan_write(&self, safe_level: i32, ceiling: i32) -> (String, i32) {
        EmbeddedController::probe_fan_write(self, safe_level, ceiling)
    }
}

// ---------- a pretend EC for the preview build ----------
struct DemoState {
    ram: [u8; 256],
    status: u8, // OBF/IBF as a real controller would show them
    phase: i32, // 0 idle, 1 got read cmd, 2 got write cmd, 3 write cmd + address
    address: u8,
    output: u8,
    last_tick: Instant,
    seed: u64,
}

/// Registers in an array, the handshake honoured.
pub struct DemoEcPorts {
    s: Mutex<DemoState>,
}

impl DemoEcPorts {
    pub fn new() -> DemoEcPorts {
        let mut ram = [0u8; 256];
        ram[0x57] = 48;
        ram[0xB7] = 41;
        Self::set_rpm(&mut ram, 0xB0, 2650);
        Self::set_rpm(&mut ram, 0xB2, 2480);
        ram[0x63] = 0x78;
        ram[0x95] = 0x30;
        ram[0x96] = 100;
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
        DemoEcPorts { s: Mutex::new(DemoState { ram, status: 0, phase: 0, address: 0, output: 0, last_tick: Instant::now(), seed }) }
    }
    fn set_rpm(ram: &mut [u8; 256], at: usize, rpm: i32) {
        ram[at] = (rpm & 0xFF) as u8;
        ram[at + 1] = ((rpm >> 8) & 0xFF) as u8;
    }
    fn tick(s: &mut DemoState) {
        if s.last_tick.elapsed().as_secs_f64() < 1.0 {
            return;
        }
        s.last_tick = Instant::now();
        s.seed ^= s.seed << 13;
        s.seed ^= s.seed >> 7;
        s.seed ^= s.seed << 17;
        let delta = (s.seed % 3) as i32 - 1; // -1, 0, 1
        s.ram[0x57] = (s.ram[0x57] as i32 + delta).clamp(36, 90) as u8;
        if s.ram[0x63] > 0 {
            s.ram[0x63] -= 1;
        }
        if s.ram[0x62] == 0x06 {
            let (a, b) = (s.ram[0x34] as i32 * 100, s.ram[0x35] as i32 * 100);
            Self::set_rpm(&mut s.ram, 0xB0, a);
            Self::set_rpm(&mut s.ram, 0xB2, b);
        }
    }
}

impl Default for DemoEcPorts {
    fn default() -> Self {
        Self::new()
    }
}

impl EcPorts for DemoEcPorts {
    fn read(&self, port: u8) -> Result<u8, u32> {
        let mut s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        Self::tick(&mut s);
        if port == 0x66 {
            return Ok(s.status);
        }
        let v = s.output;
        s.status &= !0x01;
        Ok(v)
    }
    fn write(&self, port: u8, value: u8) -> Result<(), u32> {
        let mut s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        if port == 0x66 {
            s.phase = if value == 0x80 { 1 } else if value == 0x81 { 2 } else { 0 };
            return Ok(());
        }
        match s.phase {
            1 => {
                s.output = s.ram[value as usize];
                s.status |= 0x01;
                s.phase = 0;
            }
            2 => {
                s.address = value;
                s.phase = 3;
            }
            3 => {
                let a = s.address as usize;
                s.ram[a] = value;
                s.phase = 0;
            }
            _ => {}
        }
        Ok(())
    }
}

// PORT-DONE: Ec.cs fully ported (EmbeddedController, VerifyReading, DemoEcPorts).
