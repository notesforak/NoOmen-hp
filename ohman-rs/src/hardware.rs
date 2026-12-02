// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the `IHardware` interface, `SystemInfo`, `GpuPowerState` and `DemoHardware` (Hardware.cs).
// The real implementation is `bios::Bios`; `DemoHardware` is the simulated machine for previews and non-admin runs.

use anyhow::Result;
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    pub valid: bool,
    /// byte 3: 0 = legacy (modes 0x00/0x01/0x02), 1 = current (0x30/0x31/0x50)
    pub thermal_policy: i32,
    /// byte 4 bit 0
    pub sw_fan_control: bool,
    /// byte 5 (W)
    pub default_pl4: i32,
    /// byte 8 (W), base for the "+15 W" slider
    pub default_concurrent_tdp: i32,
    /// byte 7: bitmask of graphics modes the firmware offers (1 iGPU-only, 2 Hybrid, 4 Discrete, 8 Advanced Optimus)
    pub gpu_modes: i32,
    pub raw: Vec<u8>,
}

impl SystemInfo {
    /// First 12 bytes as hex, for logs and reports.
    pub fn hex(&self) -> String {
        crate::bios::hex(&self.raw, 12)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GpuPowerState {
    pub custom_tgp: bool,
    pub ppab: bool,
    pub d_state: i32,
    pub peak_temp: i32,
}

impl std::fmt::Display for GpuPowerState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cTGP={} PPAB={} D{} peak={}",
            self.custom_tgp as i32, self.ppab as i32, self.d_state, self.peak_temp
        )
    }
}

/// The firmware's interface. All methods take `&self`: implementations serialise calls themselves.
pub trait Hardware: Send + Sync {
    fn is_demo(&self) -> bool;
    /// 0x10. WARNING: this is also the firmware's "user-defined state" keep-alive trigger (hp-wmi.c). Only call it
    /// when you intend to hold a manual/max fan state; calling it while fans are meant to be automatic freezes them.
    fn get_fan_count(&self) -> Result<i32>;
    /// Fan count from 0x2C / the fan table (0x2F): plain reads with no side effects.
    fn get_fan_count_passive(&self) -> Result<i32>;
    /// Highest level in the firmware's own fan table (0x2F); -1 when unavailable.
    fn get_fan_table_max(&self) -> Result<i32>;
    /// {fan1, fan2} in units of 100 RPM.
    fn get_fan_levels(&self) -> Result<[i32; 2]>;
    /// BIOS thermal sensor (0x23, index 1 = ambient), degrees C.
    fn get_temperature(&self) -> Result<i32>;
    fn get_max_fan(&self) -> Result<bool>;
    fn get_gpu_power(&self) -> Result<GpuPowerState>;
    fn get_system_info(&self) -> Result<SystemInfo>;
    /// OGH sets `fan_control_by_bios` = true on battery (BiosAutoFanControlInDc).
    fn set_mode(&self, mode: u8, fan_control_by_bios: bool) -> Result<()>;
    fn set_max_fan(&self, on: bool) -> Result<()>;
    fn set_fan_levels(&self, fan1: i32, fan2: i32) -> Result<()>;
    fn set_concurrent_tdp(&self, watts: i32) -> Result<()>;
    /// 0x29 {PL2, PL1, FF, FF}: the payload OGH sends on AMD boards whose platform file has a PL1.
    fn set_cpu_power_limits(&self, pl1: i32, pl2: i32) -> Result<()>;
    fn set_gpu_power(&self, custom_tgp: bool, ppab: bool, peak_temp: i32) -> Result<()>;
    /// Graphics mode: 0 Hybrid, 1 Discrete, 2 Optimus, 3 iGPU only. Legacy mailbox (command 1 read / 2 write, type 0x52).
    fn get_gpu_mode(&self) -> Result<i32>;
    /// Takes effect after a restart on every generation before HP's "26C1" cycle.
    fn set_gpu_mode(&self, mode: i32) -> Result<()>;
    /// Raw mailbox call under any command id (the keyboard lighting uses 0x20009). Only the real BIOS has one; the demo errors.
    fn call_cmd(&self, _command: u32, _command_type: u32, _data: &[u8], _out_size: usize) -> Result<Vec<u8>> {
        Err(anyhow::anyhow!("no BIOS mailbox on simulated hardware"))
    }
}

// ---------------------------------------------------------------- simulated hardware

struct DemoState {
    rng: u64,
    f1: i32,
    f2: i32,
    temp: i32,
    max: bool,
    mode: u8,
    tdp: i32,
    ppab: bool,
    m1: i32,
    m2: i32,
    gpu_mode: i32,
}

/// Simulated hardware for UI preview / non-elevated runs.
pub struct DemoHardware {
    s: Mutex<DemoState>,
}

impl DemoHardware {
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
        DemoHardware {
            s: Mutex::new(DemoState {
                rng: seed,
                f1: 27,
                f2: 25,
                temp: 41,
                max: false,
                mode: 0x30,
                tdp: 30,
                ppab: false,
                m1: -1,
                m2: -1,
                gpu_mode: 0,
            }),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, DemoState> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for DemoHardware {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoState {
    /// Random integer in [-1, 1] (xorshift; no rand crate).
    fn jitter(&mut self) -> i32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng % 3) as i32 - 1
    }
}

impl Hardware for DemoHardware {
    fn is_demo(&self) -> bool {
        true
    }
    fn get_fan_count(&self) -> Result<i32> {
        Ok(2)
    }
    fn get_fan_count_passive(&self) -> Result<i32> {
        Ok(2)
    }
    fn get_fan_table_max(&self) -> Result<i32> {
        Ok(46)
    }
    fn get_fan_levels(&self) -> Result<[i32; 2]> {
        let mut s = self.lock();
        let t1 = if s.max { 57 } else if s.m1 >= 0 { s.m1 } else if s.mode == 0x31 { 36 } else if s.mode == 0x30 { 28 } else { 22 };
        let t2 = if s.max { 57 } else if s.m2 >= 0 { s.m2 } else if s.mode == 0x31 { 34 } else if s.mode == 0x30 { 26 } else { 20 };
        let d1 = (t1 - s.f1).signum() * (t1 - s.f1).abs().min(3);
        let d2 = (t2 - s.f2).signum() * (t2 - s.f2).abs().min(3);
        s.f1 += d1;
        s.f2 += d2;
        Ok([s.f1, s.f2])
    }
    fn get_temperature(&self) -> Result<i32> {
        let mut s = self.lock();
        let j = s.jitter();
        s.temp = (s.temp + j).clamp(34, 52);
        Ok(s.temp)
    }
    fn get_max_fan(&self) -> Result<bool> {
        Ok(self.lock().max)
    }
    fn get_gpu_power(&self) -> Result<GpuPowerState> {
        let s = self.lock();
        Ok(GpuPowerState { custom_tgp: true, ppab: s.ppab, d_state: 1, peak_temp: 87 })
    }
    fn get_system_info(&self) -> Result<SystemInfo> {
        Ok(SystemInfo {
            valid: true,
            thermal_policy: 1,
            sw_fan_control: true,
            default_pl4: 159,
            default_concurrent_tdp: 30,
            gpu_modes: 3,
            raw: vec![0x8C, 0, 0x35, 1, 1, 0x9F, 0, 3, 0x1E],
        })
    }
    fn set_mode(&self, mode: u8, _fan_control_by_bios: bool) -> Result<()> {
        self.lock().mode = mode;
        Ok(())
    }
    fn set_max_fan(&self, on: bool) -> Result<()> {
        self.lock().max = on;
        Ok(())
    }
    // 0 is a level, not the absence of one: the firmware stops the fan on it and owners can ask for it.
    fn set_fan_levels(&self, a: i32, b: i32) -> Result<()> {
        let mut s = self.lock();
        s.m1 = if a >= 0 { a } else { -1 };
        s.m2 = if b >= 0 { b } else { -1 };
        Ok(())
    }
    fn set_concurrent_tdp(&self, w: i32) -> Result<()> {
        self.lock().tdp = w;
        Ok(())
    }
    fn set_cpu_power_limits(&self, _pl1: i32, _pl2: i32) -> Result<()> {
        Ok(())
    }
    fn set_gpu_power(&self, _c: bool, p: bool, _t: i32) -> Result<()> {
        self.lock().ppab = p;
        Ok(())
    }
    fn get_gpu_mode(&self) -> Result<i32> {
        Ok(self.lock().gpu_mode)
    }
    fn set_gpu_mode(&self, m: i32) -> Result<()> {
        self.lock().gpu_mode = m;
        Ok(())
    }
}
