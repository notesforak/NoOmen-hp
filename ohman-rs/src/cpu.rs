// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Cpu.cs. The CPU's own registers, through the driver.
//
// The ACPI zone Windows exposes is whatever the firmware put there: sometimes the package sensor, sometimes a skin sensor, on a few
// boards a constant 28. The CPU itself knows, and says so in a register only ring 0 can read, along with the power limits it is
// holding and why it is slowing down.
//
// Intel (SDM vol. 4, cross-checked against LibreHardwareMonitor's IntelCpu.cs): TjMax in IA32_TEMPERATURE_TARGET 0x1A2 bits 23:16;
// the distance below it and the throttle flags in IA32_PACKAGE_THERM_STATUS 0x1B1; PL1/PL2 in MSR_PKG_POWER_LIMIT 0x610, scaled by
// MSR_RAPL_POWER_UNIT 0x606; energy in MSR_PKG_ENERGY_STATUS 0x611.
// AMD (Amd17Cpu.cs): the die temperature is not an MSR but SMN register THM_TCON_CUR_TMP 0x59800; energy is MSR_PKG_ENERGY_STAT
// 0xC001029B.
//
// Reads, and on Intel one write: MSR_PKG_POWER_LIMIT, which the stock signed IntelMSR module allow-lists (is_allowed_msr_write:
// MSR_PKG_POWER_LIMIT among six), to set the limit OGH itself sets per mode.

use crate::driver::{self, OpenError, PawnIoModule};
use crate::log;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// What one poll said. NaN where this CPU or this driver cannot say.
#[derive(Clone, Debug)]
pub struct CpuTelemetry {
    pub die_temp: f64, // the package sensor, degrees C
    pub tj_max: i32,   // where the CPU starts to throttle; 0 = unknown
    pub pl1: f64,
    pub pl2: f64, // watts allowed, long and short term
    pub pl1_on: bool,
    pub pl2_on: bool,
    pub pl_locked: bool,
    pub watts: f64,       // package power over the last poll interval
    pub mhz: f64,         // what the cores actually ran at over that interval
    pub throttle: String, // "" or why the CPU is being held back right now
}

impl Default for CpuTelemetry {
    fn default() -> Self {
        CpuTelemetry {
            die_temp: f64::NAN,
            tj_max: 0,
            pl1: f64::NAN,
            pl2: f64::NAN,
            pl1_on: false,
            pl2_on: false,
            pl_locked: false,
            watts: f64::NAN,
            mhz: f64::NAN,
            throttle: String::new(),
        }
    }
}

/// The CPU's registers behind an interface, so the preview build can pretend to have them.
pub trait CpuRegisters: Send + Sync {
    /// One full reading. Serialised: the sensor loop polls every couple of seconds and the driver check polls eighty times in two,
    /// and the energy counter is a difference against the last call, so two callers sharing an instance would take each other's
    /// measurement window.
    fn poll(&self) -> anyhow::Result<CpuTelemetry>;
    /// A light poll (C# `Poll(false)`): the temperature and limits only. The driver report samples this eighty times in two
    /// seconds to characterise the die sensor, and a full poll would spoil two other things each time: the clock pins the caller to
    /// core 0, so the spread would be one core measured through an affinity change rather than the sensor free-running; and the
    /// energy counter is a difference against the last call, so eighty calls leave the sensor thread a window too short to divide
    /// by and its wattage drops out for a tick.
    fn poll_light(&self) -> anyhow::Result<CpuTelemetry> {
        self.poll()
    }
    fn describe(&self) -> String {
        String::new()
    }
    /// Set the package limits OGH sets for this mode. None when they are in place, else why not. The first value read is kept and
    /// put back by `restore_package_limits`.
    fn set_package_limits(&self, _pl1: i32, _pl2: i32) -> Option<String> {
        Some("not on this CPU".to_string())
    }
    fn restore_package_limits(&self) {}
}

// ---------- shared pieces ----------
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize;
    fn GetCurrentThread() -> *mut c_void;
}

// Architectural on both vendors. APERF counts cycles the core actually ran, MPERF counts them at the base clock, so their ratio over
// an interval is the average multiplier for that interval. Windows' "% Processor Performance" counter is a sampled estimate of the
// same ratio, which is why it was the number people kept reporting as wrong.
const IA32_MPERF: u32 = 0xE7;
const IA32_APERF: u32 = 0xE8;

/// Per-instance bookkeeping behind the poll lock.
struct Core {
    last_energy: u64,
    last_energy_at: Option<Instant>,
    energy_unit: f64, // joules per count, read once from the CPU
    last_aperf: u64,
    last_mperf: u64,
    have_clock: bool,
    base_mhz: f64, // max non-turbo, set by the vendor part
    base_tried: bool,
    light: bool,
}

impl Core {
    fn new() -> Core {
        Core { last_energy: 0, last_energy_at: None, energy_unit: 0.0, last_aperf: 0, last_mperf: 0, have_clock: false, base_mhz: 0.0, base_tried: false, light: false }
    }

    /// Energy counters are 32-bit and wrap; the difference over the interval is the power.
    fn power(&mut self, now: u64) -> f64 {
        if self.light {
            return f64::NAN; // and leave the window for the caller that owns it
        }
        let t = Instant::now();
        let mut w = f64::NAN;
        if let Some(prev) = self.last_energy_at {
            let secs = t.duration_since(prev).as_secs_f64();
            let delta = now.wrapping_sub(self.last_energy) & 0xFFFF_FFFF;
            if secs > 0.2 && secs < 120.0 {
                w = delta as f64 * self.energy_unit / secs;
            }
        }
        self.last_energy = now;
        self.last_energy_at = Some(t);
        w
    }

    /// The average clock since the last call. Both counters are per core, so a thread that moved cores between calls would
    /// difference one core's counter against another's and produce nonsense; the reads are pinned to core 0 for that reason, and the
    /// result is that core's clock rather than a package average, which is the same thing the Windows counter approximates.
    fn clock(&mut self, m: &PawnIoModule) -> f64 {
        if self.base_mhz <= 0.0 || self.light {
            return f64::NAN;
        }
        let (mut a, mut mp) = (0u64, 0u64);
        let cur = unsafe { GetCurrentThread() };
        let prev = unsafe { SetThreadAffinityMask(cur, 1) };
        // Zero means the mask was refused, and an unpinned pair can difference one core's counter against another's for a ratio that
        // looks entirely plausible. No reading beats a wrong one.
        let mut ok = false;
        if prev != 0 {
            if let Some(x) = msr(m, IA32_APERF) {
                a = x;
                if let Some(y) = msr(m, IA32_MPERF) {
                    mp = y;
                    ok = true;
                }
            }
            unsafe { SetThreadAffinityMask(cur, prev) };
        }
        if !ok {
            return f64::NAN;
        }
        let mut mhz = f64::NAN;
        if self.have_clock {
            let da = a.wrapping_sub(self.last_aperf);
            let dm = mp.wrapping_sub(self.last_mperf);
            // A core that was parked reports no cycles, and a migration that slipped past the pin reports a ratio no chip can hold.
            // Both mean "no reading this time", never a number.
            if dm > 0 && da > 0 && da < dm.saturating_mul(12) {
                mhz = self.base_mhz * da as f64 / dm as f64;
            }
        }
        self.last_aperf = a;
        self.last_mperf = mp;
        self.have_clock = true;
        if mhz > 200.0 && mhz < 12000.0 { mhz } else { f64::NAN }
    }
}

fn msr(m: &PawnIoModule, reg: u32) -> Option<u64> {
    let mut o = [0u64; 1];
    if m.call("ioctl_read_msr", &[reg as u64], &mut o) { Some(o[0]) } else { None }
}

fn write_msr(m: &PawnIoModule, reg: u32, v: u64) -> bool {
    m.call("ioctl_write_msr", &[reg as u64, v], &mut [])
}

const CPU_KEY: &str = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";

/// The nominal clock the kernel recorded at boot, which is the base clock on every machine we have seen. Only a fallback: Intel
/// states it exactly in a register.
fn nominal_mhz() -> f64 {
    driver::hklm_dword(CPU_KEY, "~MHz").map_or(0.0, |v| v as f64)
}

/// The vendor the kernel recorded at boot; no CPUID instruction needed from here.
pub fn vendor() -> String {
    driver::hklm_string(CPU_KEY, "VendorIdentifier").unwrap_or_default()
}

/// Cached: the settings row asks on every refresh and a CPU does not change under us.
pub fn is_intel() -> bool {
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| vendor().to_ascii_lowercase().contains("intel"))
}

/// The register set for this machine's CPU, or the reason (and whether the driver device itself was absent).
pub fn open() -> Result<Arc<dyn CpuRegisters>, OpenError> {
    let v = vendor();
    if is_intel() {
        let m = driver::open("IntelMSR")?;
        let c: Arc<dyn CpuRegisters> = Arc::new(IntelCpu::new(m));
        return Ok(c);
    }
    if v.to_ascii_lowercase().contains("amd") {
        let m = driver::open("AMDFamily17")?;
        let c: Arc<dyn CpuRegisters> = Arc::new(AmdCpu::new(m));
        return Ok(c);
    }
    Err(OpenError { why: format!("unknown CPU vendor '{v}'"), device_absent: false })
}

/// Serialised poll: `light` is set for the duration of one call only.
fn serialised(core: &Mutex<Core>, full: bool, f: impl FnOnce(&mut Core) -> CpuTelemetry) -> CpuTelemetry {
    let mut c = core.lock().unwrap_or_else(|e| e.into_inner());
    c.light = !full;
    let t = f(&mut *c);
    c.light = false;
    t
}

// ---------- Intel ----------
const IA32_THERM_STATUS: u32 = 0x19C;
const IA32_TEMPERATURE_TARGET: u32 = 0x1A2;
const IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;
const MSR_RAPL_POWER_UNIT: u32 = 0x606;
const MSR_PKG_POWER_LIMIT: u32 = 0x610;
const MSR_PKG_ENERGY_STATUS: u32 = 0x611;
const MSR_PLATFORM_INFO: u32 = 0xCE;
const LIMIT_BITS: u64 = 0x7FFF | (0x7FFFu64 << 32);

pub struct IntelCpu {
    m: PawnIoModule,
    core: Mutex<Core>,
    tj_max: AtomicI32,
    power_unit: Mutex<f64>,    // watts per count; 0 = not read yet
    limits: Mutex<(u64, bool)>, // (the value before Ohman, known)
}

impl IntelCpu {
    pub fn new(m: PawnIoModule) -> IntelCpu {
        IntelCpu { m, core: Mutex::new(Core::new()), tj_max: AtomicI32::new(0), power_unit: Mutex::new(0.0), limits: Mutex::new((0, false)) }
    }

    fn pu(&self) -> f64 {
        *self.power_unit.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn set_pu(&self, v: f64) {
        *self.power_unit.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }

    fn poll_core(&self, c: &mut Core) -> CpuTelemetry {
        let m = &self.m;
        let mut t = CpuTelemetry::default();
        let mut tj = self.tj_max.load(Ordering::Relaxed);
        if tj == 0 {
            if let Some(v) = msr(m, IA32_TEMPERATURE_TARGET) {
                tj = ((v >> 16) & 0xFF) as i32;
                if tj == 0 {
                    tj = 100;
                }
                self.tj_max.store(tj, Ordering::Relaxed);
            }
        }
        t.tj_max = tj;
        if tj > 0 {
            if let Some(v) = msr(m, IA32_PACKAGE_THERM_STATUS) {
                if (v & 0x8000_0000) != 0 {
                    t.die_temp = (tj - ((v >> 16) & 0x7F) as i32) as f64;
                    // Each status bit has a sticky log bit above it, which is history and not wanted here.
                    if (v & (1 << 0)) != 0 {
                        t.throttle = "thermal".to_string();
                    } else if (v & (1 << 2)) != 0 {
                        t.throttle = "PROCHOT".to_string();
                    } else if (v & (1 << 10)) != 0 {
                        t.throttle = "power limit".to_string();
                    }
                }
            }
        }
        // 0x19C is per core, but the current limit it reports is a package-level regulator decision, so whichever core this thread
        // landed on is a fair sample.
        if t.throttle.is_empty() {
            if let Some(v) = msr(m, IA32_THERM_STATUS) {
                if (v & (1 << 12)) != 0 {
                    t.throttle = "current limit".to_string();
                }
            }
        }
        let mut pu = self.pu();
        if pu == 0.0 {
            if let Some(v) = msr(m, MSR_RAPL_POWER_UNIT) {
                pu = 1.0 / (1u64 << (v & 0xF)) as f64;
                self.set_pu(pu);
                c.energy_unit = 1.0 / (1u64 << ((v >> 8) & 0x1F)) as f64;
            }
        }
        if pu > 0.0 {
            if let Some(v) = msr(m, MSR_PKG_POWER_LIMIT) {
                t.pl1 = (v & 0x7FFF) as f64 * pu;
                t.pl1_on = (v & (1 << 15)) != 0;
                t.pl2 = ((v >> 32) & 0x7FFF) as f64 * pu;
                t.pl2_on = (v & (1 << 47)) != 0;
                t.pl_locked = (v & (1 << 63)) != 0;
            }
        }
        if c.energy_unit > 0.0 {
            if let Some(v) = msr(m, MSR_PKG_ENERGY_STATUS) {
                t.watts = c.power(v & 0xFFFF_FFFF);
            }
        }
        // Bits 15:8 are the max non-turbo ratio, times the 100 MHz bus clock every part since Sandy Bridge uses. Read once; it does
        // not change.
        if !c.base_tried {
            c.base_tried = true;
            if let Some(v) = msr(m, MSR_PLATFORM_INFO) {
                c.base_mhz = ((v >> 8) & 0xFF) as f64 * 100.0;
            }
            if c.base_mhz <= 0.0 {
                c.base_mhz = nominal_mhz();
            }
        }
        t.mhz = c.clock(m);
        t
    }
}

impl CpuRegisters for IntelCpu {
    fn poll(&self) -> anyhow::Result<CpuTelemetry> {
        Ok(serialised(&self.core, true, |c| self.poll_core(c)))
    }
    fn poll_light(&self) -> anyhow::Result<CpuTelemetry> {
        Ok(serialised(&self.core, false, |c| self.poll_core(c)))
    }
    fn describe(&self) -> String {
        let tj = self.tj_max.load(Ordering::Relaxed);
        format!("Intel MSR{}", if tj > 0 { format!(" \u{b7} TjMax {tj}") } else { String::new() })
    }

    fn set_package_limits(&self, pl1: i32, pl2: i32) -> Option<String> {
        let mut lim = self.limits.lock().unwrap_or_else(|e| e.into_inner());
        let m = &self.m;
        if self.pu() == 0.0 {
            let Some(v) = msr(m, MSR_RAPL_POWER_UNIT) else { return Some("power unit unreadable".to_string()) };
            self.set_pu(1.0 / (1u64 << (v & 0xF)) as f64);
        }
        let pu = self.pu();
        let Some(v) = msr(m, MSR_PKG_POWER_LIMIT) else { return Some("0x610 unreadable".to_string()) };
        if (v & (1 << 63)) != 0 {
            return Some("0x610 is locked by the firmware".to_string());
        }
        if !lim.1 {
            *lim = (v, true);
            log::write(&format!(
                "cpu limits before NoOmen: PL1 {:.0} W, PL2 {:.0} W",
                (v & 0x7FFF) as f64 * pu,
                ((v >> 32) & 0x7FFF) as f64 * pu
            ));
        }
        // The value is OGH's own for this mode (Platforms.CpuLimits); 15..125 W is a sanity bound, PL2 never under PL1.
        let w1 = 15i32.max(125i32.min(pl1)) as f64;
        let w2 = w1.max(125i32.min(pl2) as f64);
        let u1 = ((w1 / pu).round_ties_even() as u64) & 0x7FFF;
        let u2 = ((w2 / pu).round_ties_even() as u64) & 0x7FFF;
        // Time windows and clamp bits stay as the firmware set them; only the two limits and their enables move.
        let nv = (v & !LIMIT_BITS) | u1 | (1 << 15) | (u2 << 32) | (1 << 47);
        if nv == v {
            return None;
        }
        if !write_msr(m, MSR_PKG_POWER_LIMIT, nv) {
            return Some("the driver refused the write".to_string());
        }
        match msr(m, MSR_PKG_POWER_LIMIT) {
            Some(back) if (back & LIMIT_BITS) == (nv & LIMIT_BITS) => None,
            _ => Some("written, but 0x610 did not keep it".to_string()),
        }
    }

    fn restore_package_limits(&self) {
        let lim = self.limits.lock().unwrap_or_else(|e| e.into_inner());
        let (first, known) = *lim;
        if !known {
            return;
        }
        let Some(v) = msr(&self.m, MSR_PKG_POWER_LIMIT) else { return };
        if v == first || (v & (1 << 63)) != 0 {
            return;
        }
        if write_msr(&self.m, MSR_PKG_POWER_LIMIT, first) {
            log::write("cpu limits put back as they were before NoOmen");
        }
    }
}

// ---------- AMD ----------
const THM_TCON_CUR_TMP: u64 = 0x0005_9800;
const MSR_PWR_UNIT: u32 = 0xC001_0299;
const MSR_PKG_ENERGY_STAT: u32 = 0xC001_029B;

/// AMD Ryzen, family 17h to 1Ah. No power limits or throttle reasons: those live in the SMU's power-management table, which is a
/// different module and a much larger job.
pub struct AmdCpu {
    m: PawnIoModule,
    core: Mutex<Core>,
    pci: Option<crate::ec::NamedMutex>, // the SMN goes through PCI config space, which every tool serialises on this name
}

impl AmdCpu {
    pub fn new(m: PawnIoModule) -> AmdCpu {
        AmdCpu { m, core: Mutex::new(Core::new()), pci: crate::ec::open_mutex(r"Global\Access_PCI") }
    }

    fn smn(&self, addr: u64) -> Option<u32> {
        let held = self.pci.as_ref().is_some_and(|p| p.wait(250));
        let mut o = [0u64; 1];
        let ok = self.m.call("ioctl_read_smn", &[addr], &mut o);
        if held {
            if let Some(p) = &self.pci {
                p.release();
            }
        }
        if ok { Some(o[0] as u32) } else { None }
    }

    fn poll_core(&self, c: &mut Core) -> CpuTelemetry {
        let mut t = CpuTelemetry::default();
        if let Some(r) = self.smn(THM_TCON_CUR_TMP) {
            // bits 31:21 in eighths of a degree; bit 19 shifts the range down by 49 (Zen 2 and later).
            let mut tctl = ((r >> 21) & 0x7FF) as f64 * 0.125;
            if (r & (1 << 19)) != 0 {
                tctl -= 49.0;
            }
            if tctl > 0.0 && tctl < 130.0 {
                t.die_temp = tctl;
            }
        }
        if c.energy_unit == 0.0 {
            if let Some(v) = msr(&self.m, MSR_PWR_UNIT) {
                c.energy_unit = 1.0 / (1u64 << ((v >> 8) & 0x1F)) as f64;
            }
        }
        if c.energy_unit > 0.0 {
            if let Some(v) = msr(&self.m, MSR_PKG_ENERGY_STAT) {
                t.watts = c.power(v & 0xFFFF_FFFF);
            }
        }
        // No equivalent of Intel's platform-info register here, so the kernel's nominal figure it is.
        if !c.base_tried {
            c.base_tried = true;
            c.base_mhz = nominal_mhz();
        }
        t.mhz = c.clock(&self.m);
        t
    }
}

impl CpuRegisters for AmdCpu {
    fn poll(&self) -> anyhow::Result<CpuTelemetry> {
        Ok(serialised(&self.core, true, |c| self.poll_core(c)))
    }
    fn poll_light(&self) -> anyhow::Result<CpuTelemetry> {
        Ok(serialised(&self.core, false, |c| self.poll_core(c)))
    }
    fn describe(&self) -> String {
        "AMD SMN + MSR".to_string()
    }
}

// ---------- simulated, for the preview build ----------
pub struct DemoCpu {
    s: Mutex<(f64, u64)>, // (temperature, random state)
}

impl DemoCpu {
    pub fn new() -> DemoCpu {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
        DemoCpu { s: Mutex::new((52.0, seed)) }
    }
}

impl Default for DemoCpu {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuRegisters for DemoCpu {
    fn poll(&self) -> anyhow::Result<CpuTelemetry> {
        let mut g = self.s.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = |n: u64| -> u64 {
            g.1 ^= g.1 << 13;
            g.1 ^= g.1 >> 7;
            g.1 ^= g.1 << 17;
            g.1 % n
        };
        let d = next(5) as f64 - 2.0; // -2..2
        let w = 12.0 + next(9) as f64;
        let mhz = 2300.0 + next(1800) as f64;
        g.0 = (g.0 + d).clamp(38.0, 88.0);
        let temp = g.0;
        Ok(CpuTelemetry {
            die_temp: temp,
            tj_max: 110,
            pl1: 45.0,
            pl2: 80.0,
            pl1_on: true,
            pl2_on: true,
            watts: w,
            mhz,
            throttle: if temp > 84.0 { "power limit".to_string() } else { String::new() },
            ..CpuTelemetry::default()
        })
    }
    fn describe(&self) -> String {
        "simulated".to_string()
    }
}

// PORT-DONE: Cpu.cs fully ported (CpuTelemetry, CpuRegisters, IntelCpu, AmdCpu, DemoCpu, Vendor/IsIntel/Open).
