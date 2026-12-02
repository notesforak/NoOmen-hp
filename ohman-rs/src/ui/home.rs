// SPDX-License-Identifier: GPL-3.0-or-later
// The texts of the Home page (item 7c): what Ui.cs Refresh / UpdateFooter / OnSensors / ReadHardwareAsync put into the labels, as plain
// functions of numbers and strings. No egui and no Engine in here, so it builds with the CLI and is tested; ui/pages/home.rs (egui)
// calls these with values read from the engine and the sensor snapshot.
//
// PORT-NOTE: C# `ToString("0")` rounds halves away from zero; `r0` does the same (f64::round), not the ties-to-even used elsewhere.

use crate::engine::settings::GpuLevel;
use crate::sensors::SensorSnapshot;

/// C# `x.ToString("0")`.
pub fn r0(x: f64) -> String {
    format!("{}", x.round() as i64)
}

/// The big temperature number: "--" until there is one.
pub fn big_temp(t: f64) -> String {
    if t.is_nan() { "--".to_string() } else { r0(t) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempLevel {
    Normal,
    Warn,
    Danger,
}

/// TempBrush: at or above the guard's CPU limit is red, at or above the profile's warn level amber, else the normal text.
pub fn temp_level(t: f64, guard_cpu_hot: i32, warn_at: i32) -> TempLevel {
    if t.is_nan() {
        TempLevel::Normal
    } else if t >= guard_cpu_hot as f64 {
        TempLevel::Danger
    } else if t >= warn_at as f64 {
        TempLevel::Warn
    } else {
        TempLevel::Normal
    }
}

pub fn gpu_name(g: GpuLevel) -> &'static str {
    match g {
        GpuLevel::Max => "GPU max",
        GpuLevel::Boost => "GPU boost",
        GpuLevel::Base => "GPU base",
    }
}

/// Whether the chassis reading is worth showing: a real number from a board where somebody has seen what it means.
pub fn show_chassis(c: i32, use_chassis: bool) -> bool {
    c > 0 && use_chassis
}

/// The grey status at the right of the Home title: the GPU power level or the CPU+GPU budget, then the ambient temperature.
/// A board with neither has no wattage to show (CurrentTdp there is a leftover slider offset with nothing under it).
pub fn home_status(has_gpu_power: bool, gpu: GpuLevel, has_power_gain: bool, tdp: i32, chassis: Option<i32>) -> String {
    let head = if has_gpu_power {
        gpu_name(gpu).to_string()
    } else if has_power_gain {
        format!("{tdp} W")
    } else {
        String::new()
    };
    match chassis {
        Some(c) => format!("{head} · ambient {c}°"),
        None => head,
    }
}

/// The three pieces of the CPU caption: head ("CPU · 12% · 3.4 GHz"), watts (" · 25 W", the limits tooltip hangs off it), tail
/// (" · <why it is throttled>").
pub fn cpu_caption(s: &SensorSnapshot) -> (String, String, String) {
    let mut head = "CPU".to_string();
    if !s.cpu_load.is_nan() {
        head.push_str(&format!(" · {}%", r0(s.cpu_load)));
    }
    if !(s.cpu_mhz.is_nan() || s.cpu_mhz <= 0.0) {
        head.push_str(&format!(" · {:.1} GHz", s.cpu_mhz / 1000.0));
    }
    let watts = if s.cpu_watts.is_nan() { String::new() } else { format!(" · {} W", r0(s.cpu_watts)) };
    let tail = if s.throttle.is_empty() { String::new() } else { format!(" · {}", s.throttle) };
    (head, watts, tail)
}

pub fn gpu_caption(s: &SensorSnapshot) -> String {
    let mut t = "GPU".to_string();
    if !s.gpu_load.is_nan() {
        t.push_str(&format!(" · {}%", r0(s.gpu_load)));
    }
    if !s.gpu_watts.is_nan() {
        t.push_str(&format!(" · {} W", r0(s.gpu_watts)));
    }
    t
}

/// The tooltip on the CPU wattage: what it is measured against. None without the driver.
pub fn power_limits(pl1: f64, pl2: f64) -> Option<String> {
    let a = if pl1.is_nan() { None } else { Some(format!("PL1: {} W", r0(pl1))) };
    let b = if pl2.is_nan() { None } else { Some(format!("PL2: {} W", r0(pl2))) };
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} · {b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// Footer, right: "AC · 80%" / "Battery 63%", nothing when the percentage is unknown.
pub fn footer_right(battery_percent: i32, on_battery: bool) -> String {
    if (0..=100).contains(&battery_percent) {
        format!("{}{}%", if on_battery { "Battery " } else { "AC · " }, battery_percent)
    } else {
        String::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Ok,
    Warn,
    Danger,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Footer {
    pub dot: Dot,
    pub text: String,
    /// the text is drawn in the danger colour (the thermal guard line), else the footer grey
    pub text_danger: bool,
    pub tooltip: Option<String>,
}

pub struct FooterInput<'a> {
    pub demo: bool,
    pub bios_ok: bool,
    pub guard_active: bool,
    pub guard_chassis: i32,
    /// seconds since the last heartbeat; None = never
    pub heartbeat_age: Option<f64>,
    /// the clock time of that heartbeat, "HH:mm:ss", for the tooltip
    pub heartbeat_clock: &'a str,
    pub heartbeat_sec: i32,
    pub short_model: &'a str,
    pub fan_count: i32,
}

/// UpdateFooter. A firmware without the fan table reports no count; "-1 fans" is worse than saying nothing.
pub fn footer(i: &FooterInput) -> Footer {
    if i.demo {
        return Footer { dot: Dot::Warn, text: "Demo · run as administrator".into(), text_danger: false, tooltip: None };
    }
    if !i.bios_ok {
        return Footer { dot: Dot::Danger, text: "Firmware unavailable".into(), text_danger: false, tooltip: None };
    }
    if i.guard_active {
        return Footer { dot: Dot::Danger, text: format!("Thermal guard · ambient {}°", i.guard_chassis), text_danger: true, tooltip: None };
    }
    let fresh = i.heartbeat_age.map_or(false, |a| a < i.heartbeat_sec as f64 * 2.5);
    let mut text = i.short_model.to_string();
    if i.fan_count > 0 {
        text.push_str(&format!(" · {} fans", i.fan_count));
    }
    let tip = format!(
        "NoOmen is driving this laptop's firmware{}",
        if fresh { format!(", last refreshed {}", i.heartbeat_clock) } else { "; the refresh is overdue".to_string() }
    );
    Footer { dot: if fresh { Dot::Ok } else { Dot::Warn }, text, text_danger: false, tooltip: Some(tip) }
}

/// The red banner on Home: BIOS unavailable, or read-only (unsupported board / desktop). None = no banner.
pub fn error_banner(bios_ok: bool, read_only: bool, demo: bool, desktop: bool, board: &str, last_error: &str) -> Option<String> {
    if !((!bios_ok || read_only) && !demo) {
        return None;
    }
    Some(if !bios_ok {
        format!("BIOS interface unavailable: {last_error}")
    } else if desktop {
        format!("Desktops aren't supported (board {board}). Read-only: nothing is written to the firmware and OMEN Gaming Hub stays in charge.")
    } else {
        format!("Unsupported laptop (board {board}). Read-only: nothing is written to the firmware. Run tools\\support-info.cmd and open a GitHub issue to add it.")
    })
}

pub const FIRST_HERE_NOTE: &str = "You're the first to try this on your laptop. If it works, tell us on Discord or Reddit and we'll mark it verified.";

/// The sub-captions of the GPU power row in Settings (Refresh).
pub fn gpu_row_sub(auto: bool, g: GpuLevel) -> &'static str {
    if auto {
        "Follows the mode"
    } else if g == GpuLevel::Max {
        "Custom TGP + PPAB"
    } else if g == GpuLevel::Boost {
        "PPAB"
    } else {
        "Base TGP"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_away_from_zero() {
        assert_eq!(r0(44.5), "45");
        assert_eq!(r0(45.4), "45");
        assert_eq!(big_temp(f64::NAN), "--");
    }

    #[test]
    fn temp_levels() {
        assert_eq!(temp_level(f64::NAN, 90, 80), TempLevel::Normal);
        assert_eq!(temp_level(79.0, 90, 80), TempLevel::Normal);
        assert_eq!(temp_level(80.0, 90, 80), TempLevel::Warn);
        assert_eq!(temp_level(90.0, 90, 80), TempLevel::Danger);
    }

    #[test]
    fn status_line() {
        assert_eq!(home_status(true, GpuLevel::Boost, true, 45, Some(42)), "GPU boost · ambient 42°");
        assert_eq!(home_status(false, GpuLevel::Base, true, 45, None), "45 W");
        assert_eq!(home_status(false, GpuLevel::Base, false, 0, None), "");
        assert!(!show_chassis(42, false) && show_chassis(42, true) && !show_chassis(0, true));
    }

    #[test]
    fn captions() {
        let mut s = SensorSnapshot::default();
        assert_eq!(cpu_caption(&s), ("CPU".to_string(), String::new(), String::new()));
        assert_eq!(gpu_caption(&s), "GPU");
        s.cpu_load = 12.4;
        s.cpu_mhz = 3400.0;
        s.cpu_watts = 24.6;
        s.throttle = "power limit".into();
        s.gpu_load = 3.0;
        s.gpu_watts = 9.2;
        assert_eq!(cpu_caption(&s), ("CPU · 12% · 3.4 GHz".to_string(), " · 25 W".to_string(), " · power limit".to_string()));
        assert_eq!(gpu_caption(&s), "GPU · 3% · 9 W");
    }

    #[test]
    fn limits_and_battery() {
        assert_eq!(power_limits(45.0, 65.0).unwrap(), "PL1: 45 W · PL2: 65 W");
        assert_eq!(power_limits(f64::NAN, 65.0).unwrap(), "PL2: 65 W");
        assert!(power_limits(f64::NAN, f64::NAN).is_none());
        assert_eq!(footer_right(80, false), "AC · 80%");
        assert_eq!(footer_right(63, true), "Battery 63%");
        assert_eq!(footer_right(-1, true), "");
    }

    #[test]
    fn footers() {
        let base = FooterInput { demo: false, bios_ok: true, guard_active: false, guard_chassis: 50, heartbeat_age: Some(10.0), heartbeat_clock: "12:00:00", heartbeat_sec: 30, short_model: "Victus 16", fan_count: 2 };
        let f = footer(&base);
        assert_eq!((f.dot, f.text.as_str()), (Dot::Ok, "Victus 16 · 2 fans"));
        let stale = FooterInput { heartbeat_age: Some(200.0), ..base };
        assert_eq!(footer(&stale).dot, Dot::Warn);
        let none = FooterInput { fan_count: -1, heartbeat_age: None, ..stale };
        assert_eq!(footer(&none).text, "Victus 16");
        let g = footer(&FooterInput { guard_active: true, ..none });
        assert!(g.text_danger && g.text == "Thermal guard · ambient 50°");
        assert_eq!(footer(&FooterInput { bios_ok: false, ..none }).text, "Firmware unavailable");
        assert_eq!(footer(&FooterInput { demo: true, ..none }).text, "Demo · run as administrator");
    }

    #[test]
    fn banners() {
        assert!(error_banner(true, false, false, false, "8BD5", "").is_none());
        assert!(error_banner(false, false, true, false, "8BD5", "x").is_none());
        assert_eq!(error_banner(false, false, false, false, "8BD5", "no mailbox").unwrap(), "BIOS interface unavailable: no mailbox");
        assert!(error_banner(true, true, false, true, "X", "").unwrap().starts_with("Desktops aren't supported"));
        assert!(error_banner(true, true, false, false, "X", "").unwrap().starts_with("Unsupported laptop (board X)"));
    }
}
