// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Platform.cs: platform profiles. Everything model-specific lives here so that adding a laptop means adding a
// profile, not touching the engine or the UI. A board that is not listed still runs: `generic` builds a profile from
// what the firmware reports about itself.

use crate::ec::EcMap;

/// How OGH itself sets the CPU package limit on a board: 0x29 {PL1, PL2, FF, FF} through the mailbox (AMD boards, e.g.
/// 8BCD), or MSR_PKG_POWER_LIMIT through its driver (8E41). Ohman's MSR route needs PawnIO; without it nothing is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuLimitRoute {
    None,
    Mailbox,
    Msr,
}

/// The controls a board's firmware refuses through the mailbox. Set from evidence, one board at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DriverFor(pub u8);

impl DriverFor {
    pub const NONE: DriverFor = DriverFor(0);
    pub const FAN_LEVELS: DriverFor = DriverFor(1);
    pub const MAX_FAN: DriverFor = DriverFor(2);
    pub fn contains(self, other: DriverFor) -> bool {
        other.0 != 0 && self.0 & other.0 == other.0
    }
}

/// When to stop trusting the curve and force the fans, and when it is safe to stop forcing them. The chassis numbers
/// belong to this board's 0x23 sensor, so they are model data like the curve itself.
#[derive(Clone, Debug)]
pub struct GuardLimits {
    // Raised from 90/56 engage and 78/48 release after owners reported it firing on machines that were merely working.
    // A backstop for a stopped fan or a chassis with nowhere to put its heat; 95 is fifteen under any TjMax seen.
    pub cpu_hot: i32,
    pub chassis_hot: i32, // engage at or above either
    pub cpu_safe: i32,
    pub chassis_safe: i32, // release after safe_seconds below both
    pub safe_seconds: i32,
    pub stall_cpu: i32,
    pub stall_level_sum: i32, // warm, but both fans reading under ~500 rpm
    pub max_fan_cool_below: i32,
    pub max_fan_cool_seconds: i32, // when a max-fan session hands itself back
    pub warn_at: i32,              // the amber temperature on the Home page
}

impl Default for GuardLimits {
    fn default() -> Self {
        GuardLimits {
            cpu_hot: 95,
            chassis_hot: 62,
            cpu_safe: 85,
            chassis_safe: 54,
            safe_seconds: 60,
            stall_cpu: 75,
            stall_level_sum: 10,
            max_fan_cool_below: 60,
            max_fan_cool_seconds: 120,
            warn_at: 80,
        }
    }
}

/// The software fan curve the vendor app runs on this model (OGH stores it in profiles.json). Fan level = RPM/100.
/// Auto mode drives the fans with this because the firmware's own fallback is not reliable after software control:
/// measured 2026-09-08, after max fan expired the firmware first reapplied the last written level (0) for minutes.
#[derive(Clone, Debug)]
pub struct FanCurve {
    pub cpu_temps: Vec<i32>,
    pub cpu_levels: Vec<i32>,
    pub gpu_temps: Vec<i32>,
    pub gpu_levels: Vec<i32>,
    pub ir_temps: Vec<i32>, // BIOS chassis/IR sensor (0x23)
    pub ir_levels: Vec<i32>,
    pub floor: i32,
    pub ceiling: i32, // OGH's bounds; the firmware's own table never goes below 19
    /// Whether the chassis sensor is allowed to raise the fans. Its reading is not on a scale we know on a board nobody
    /// has measured (an owner's 8BCD sits at 54 C idle). The thermal guard already refuses to trust this sensor until it
    /// has read cool once; the curve had no such caution.
    pub use_chassis: bool,
    /// False when the two fans follow their own curves. Profile curves are always linked; only a custom curve unlinks.
    pub linked: bool,
    pub step_per_tick: i32, // OGH moves ~3 levels per update
    pub fallback: i32,      // level used when no temperature is available at all
}

fn interp(xs: &[i32], ys: &[i32], x: f64) -> i32 {
    if xs.is_empty() {
        return 0;
    }
    if x <= xs[0] as f64 {
        return ys[0];
    }
    for i in 1..xs.len() {
        if x <= xs[i] as f64 {
            let t = (x - xs[i - 1] as f64) / ((xs[i] - xs[i - 1]) as f64);
            return (ys[i - 1] as f64 + t * ((ys[i] - ys[i - 1]) as f64)).round_ties_even() as i32;
        }
    }
    ys[ys.len() - 1]
}

impl Default for FanCurve {
    fn default() -> Self {
        FanCurve {
            cpu_temps: vec![50, 55, 60, 65, 70, 75, 80, 85, 90],
            cpu_levels: vec![23, 23, 25, 32, 39, 46, 46, 46, 49],
            gpu_temps: vec![50, 55, 60, 65, 70, 75, 80, 85, 90],
            gpu_levels: vec![23, 25, 31, 35, 46, 46, 46, 46, 46],
            ir_temps: vec![40, 52],
            ir_levels: vec![0, 46],
            floor: 18,
            ceiling: 57,
            use_chassis: true,
            linked: true,
            step_per_tick: 3,
            fallback: 35,
        }
    }
}

impl FanCurve {
    /// OGH's own curve for the Transcend 14, read out of its profiles.json. Every unverified OMEN inherits it and
    /// rescales it to whatever its own fan table tops out at, which is the best guess available.
    pub fn transcend14() -> FanCurve {
        FanCurve::default()
    }

    /// Target level pair for the given temperatures (NaN = sensor unavailable).
    pub fn target(&self, cpu: f64, gpu: f64, ir: f64) -> [i32; 2] {
        // Without a CPU or GPU reading (first seconds after start, or sensors broken) use the conservative fallback;
        // the chassis sensor alone is not enough to judge how hot the silicon is.
        let silicon = !cpu.is_nan() || !gpu.is_nan();
        let c = if cpu.is_nan() { 0 } else { interp(&self.cpu_temps, &self.cpu_levels, cpu) };
        let g = if gpu.is_nan() { 0 } else { interp(&self.gpu_temps, &self.gpu_levels, gpu) };
        let r = if ir.is_nan() || !self.use_chassis { 0 } else { interp(&self.ir_temps, &self.ir_levels, ir) };
        // Unlinked: fan 1 follows the CPU curve and fan 2 the GPU curve (0x2C reports them in that order). It takes both
        // readings to honour: with one sensor missing there is no second curve to follow, so linked is the safe answer.
        if !self.linked && !cpu.is_nan() && !gpu.is_nan() {
            return [self.clamp(c.max(r)), self.clamp(g.max(r))];
        }
        let lvl = if silicon { c.max(g.max(r)) } else { self.fallback.max(r) };
        [self.clamp(lvl), self.clamp(lvl)]
    }

    /// Move one step from the current level towards the target, like OGH's smoothing.
    pub fn step(&self, current: i32, target: i32) -> i32 {
        if target <= 0 {
            return 0; // off is a destination, not a level to ramp towards
        }
        if current < self.floor {
            // coming from off/unknown: get to the floor quickly
            return self.floor.max(target.min(self.floor + self.step_per_tick * 2));
        }
        let d = target - current;
        if d.abs() <= self.step_per_tick {
            return target;
        }
        current + d.signum() * self.step_per_tick
    }

    pub fn clamp(&self, level: i32) -> i32 {
        self.floor.max(self.ceiling.min(level))
    }

    /// Clamp, except that off stays off. The floor is the lowest speed a fan will hold, so 1..17 still comes up to it,
    /// but 0 is a level the owner may ask for. Exactly 0, not "0 or less": -1 is the engine's "no level written yet"
    /// sentinel and treating it as off would stop the fans on the strength of a value that means nothing is known.
    pub fn clamp_or_off(&self, level: i32) -> i32 {
        if level == 0 { 0 } else { self.clamp(level) }
    }

    /// Stretch the level tables to a different ceiling (models whose levels are percent rather than rpm/100).
    pub fn rescale(&mut self, new_ceiling: i32) {
        if new_ceiling == self.ceiling || new_ceiling <= 0 {
            return;
        }
        let f = new_ceiling as f64 / self.ceiling as f64;
        let scale = |v: &mut Vec<i32>| {
            for x in v.iter_mut() {
                *x = (*x as f64 * f).round_ties_even() as i32;
            }
        };
        scale(&mut self.cpu_levels);
        scale(&mut self.gpu_levels);
        scale(&mut self.ir_levels);
        self.fallback = (self.fallback as f64 * f).round_ties_even() as i32;
        self.ceiling = new_ceiling;
    }
}

/// What the app knows about one laptop model. Values come from the vendor app's own behaviour and logs.
#[derive(Clone, Debug)]
pub struct PlatformProfile {
    pub name: String,        // human name
    pub boards: Vec<String>, // DMI baseboard product ids this profile applies to (Win32_BaseBoard.Product)
    pub thermal_policy: i32, // expected byte 3 of system-design data (1 = modes 0x30/0x31/0x50)
    pub mode_eco: u8,
    pub mode_balanced: u8,
    pub mode_performance: u8,
    pub mode_cool: u8,
    pub tdp_base: i32,     // concurrent CPU+GPU budget: base ...
    pub tdp_gain_max: i32, // ... and the "Smart Performance Gain" range
    pub gpu_base: [u8; 4],
    pub gpu_boost: [u8; 4],
    pub gpu_max: [u8; 4],
    pub key_event_id: u32, // hpqBEvnt of the OMEN key
    pub key_event_data: u32,
    // Features that not every OMEN has. A model without one keeps the row hidden and never sends the command.
    pub has_power_gain: bool, // 0x29 concurrent CPU+GPU budget ("Smart Performance Gain")
    pub has_gpu_power: bool,  // 0x22 cTGP / PPAB (discrete NVIDIA GPU with Dynamic Boost)
    /// The CPU package limit OGH's AdaptivePowerControl sets on entering each mode (Eco, Balanced, Performance), in
    /// watts, from OGH's own log on that board. None = Ohman never writes one.
    pub cpu_pl1: Option<Vec<i32>>,
    pub cpu_pl2: i32, // 0 = the same as PL1, which is what OGH's 0x29 payload carries on AMD
    pub cpu_limit_via: CpuLimitRoute,
    pub curve: FanCurve,
    pub rpm_per_level: i32, // what one fan level is worth on screen; 0 = the levels are already a percentage
    pub guard: GuardLimits,
    pub verified: bool, // false = built at run time from the firmware's answers (generic mode)
    /// What the mailbox cannot do on this board and the driver can. The reason the Home page asks the owner to install it.
    pub driver_for: DriverFor,
    /// This generation's EC layout, or None: no map, no EC access, ever (see ec.rs).
    pub ec: Option<EcMap>,
    pub notes: String,
}

impl Default for PlatformProfile {
    fn default() -> Self {
        PlatformProfile {
            name: String::new(),
            boards: Vec::new(),
            thermal_policy: 1,
            mode_eco: 0x30,
            mode_balanced: 0x30,
            mode_performance: 0x31,
            mode_cool: 0x50,
            tdp_base: 30,
            tdp_gain_max: 15,
            gpu_base: [0, 0, 1, 75],
            gpu_boost: [0, 1, 1, 87],
            gpu_max: [1, 1, 1, 87],
            key_event_id: 29,
            key_event_data: 8613,
            has_power_gain: true,
            has_gpu_power: true,
            cpu_pl1: None,
            cpu_pl2: 0,
            cpu_limit_via: CpuLimitRoute::None,
            curve: FanCurve::transcend14(),
            rpm_per_level: 100,
            guard: GuardLimits::default(),
            verified: true,
            driver_for: DriverFor::NONE,
            ec: None,
            notes: String::new(),
        }
    }
}

/// Board families the Linux hp-wmi driver drives through the same 0x1A mode command. Used to build a generic profile
/// for a board that has no verified entry yet; the firmware's system-design data decides the rest.
pub mod families {
    // Boards the Linux hp-wmi driver recognises as OMEN, from BOTH of its tables: omen_thermal_profile_boards[] and the
    // later hp_wmi_feature_boards[] DMI table, whose omen_v1 entries use the same profile set (COOL = 0x50).
    // Checked against drivers/platform/x86/hp/hp-wmi.c on 2026-09-13.
    pub const OMEN: &[&str] = &[
        "84DA", "84DB", "84DC", "8572", "8573", "8574", "8575", "8600", "8601", "8602", "8603", "8604", "8605", "8606", "8607", "860A",
        "8746", "8747", "8748", "8749", "874A", "8786", "8787", "8788", "878A", "878B", "878C", "87B5", "886B", "886C", "88C8", "88CB", "88D1", "88D2", "88F4", "88F5",
        "88F6", "88F7", "88FD", "88FE", "88FF", "8900", "8901", "8902", "8912", "8917", "8918", "8949", "894A", "89EB", "8A15", "8A42", "8A43", "8BAD", "8C58", "8E41",
        // hp_wmi_feature_boards[]: driven with omen_v1 / omen_v1_legacy / omen_v1_no_ec params
        "8A44", "8A4D", "8BA9", "8BAA", "8BAB", "8BB3", "8BC2", "8BCA", "8BCD", "8C76", "8C77", "8C78", "8D26", "8D41", "8D87", "8D88", "8DD6", "8E35",
    ];
    pub const OMEN_FORCE_V0: &[&str] = &["8607", "8746", "8747", "8748", "8749", "874A"]; // report v1 but want v0 bytes
    pub const VICTUS: &[&str] = &["88F8", "8A25"]; // 0x00 default, 0x01 performance, 0x03 quiet
    pub const VICTUS_S: &[&str] = &["8A3D", "8B2F", "8BBE", "8BD4", "8BD5", "8C99", "8C9C"]; // 0x00 default, 0x01 performance

    pub fn is_in(list: &[&str], board: &str) -> bool {
        list.iter().any(|b| b.eq_ignore_ascii_case(board))
    }

    /// The 2025 OMEN MAX. Its EC is laid out differently from every generation before it, and the classic addresses
    /// written there corrupt its state (OmenCore issue #60: Caps Lock panic blink).
    pub const OMEN_MAX: &[&str] = &["8D41", "8D42", "8D87", "8D88"];

    /// Whether the legacy EC map is worth *trying* on this board. Being a candidate earns nothing on its own:
    /// EmbeddedController.Verify has to recognise its own registers on the actual machine before a byte is written.
    /// The one hard exclusion is the 2025 OMEN MAX, where there is nothing to prove and no reason to go looking.
    pub fn ec_candidate(board: &str) -> bool {
        !board.is_empty() && !is_in(OMEN_MAX, board)
    }
}

