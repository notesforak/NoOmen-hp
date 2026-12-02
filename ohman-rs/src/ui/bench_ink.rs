// SPDX-License-Identifier: GPL-3.0-or-later
// BenchUi.cs `Ink`: the benchmark's own colours and the number formats the page, the Runs list and the share card all use (item 8b).
// Plain Rust, no egui, so it builds with the CLI and has tests. The series are kept apart from every mode accent: amber is never
// Performance's orange, violet is never Balanced's blue.

use crate::lighting::Rgb;

pub const CPU: Rgb = Rgb { r: 0xE8, g: 0xB3, b: 0x4A };
pub const GPU: Rgb = Rgb { r: 0xA9, g: 0x8B, b: 0xF2 };
pub const FAN: Rgb = Rgb { r: 0xA8, g: 0xA3, b: 0xA0 };
pub const GOOD: Rgb = Rgb { r: 0x7F, g: 0xD4, b: 0x9A };
pub const WARN: Rgb = Rgb { r: 0xF3, g: 0x82, b: 0x1D };
pub const WARN_TEXT: Rgb = Rgb { r: 0xF3, g: 0xA3, b: 0x5C };
pub const BIN: Rgb = Rgb { r: 0x5A, g: 0x54, b: 0x50 };
pub const HINT: Rgb = Rgb { r: 0x6F, g: 0x6A, b: 0x66 };
pub const REF: Rgb = Rgb { r: 0x8A, g: 0x85, b: 0x81 };
pub const DOT: Rgb = Rgb { r: 0x4A, g: 0x45, b: 0x41 };
pub const LINE_B: Rgb = Rgb { r: 0x2C, g: 0x28, b: 0x25 };

fn bad(v: f64) -> bool {
    v.is_nan() || v.is_infinite()
}

/// "0" with no decimals; NaN / infinity are "--". (.NET rounds the midpoint away from zero.)
pub fn f0(v: f64) -> String {
    if bad(v) { "--".into() } else { format!("{}", v.round() as i64) }
}
pub fn f1(v: f64) -> String {
    if bad(v) { "--".into() } else { format!("{:.1}", round_away(v, 1)) }
}
pub fn f2(v: f64) -> String {
    if bad(v) { "--".into() } else { format!("{:.2}", round_away(v, 2)) }
}

fn round_away(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

/// Rpm as "1.2k" from 1000 up.
pub fn k(rpm: f64) -> String {
    if rpm.is_nan() {
        "--".into()
    } else if rpm >= 1000.0 {
        format!("{:.1}k", round_away(rpm / 1000.0, 1))
    } else {
        format!("{}", rpm.round() as i64)
    }
}

/// A change in fps as the page, the Runs list and the card all write it: a sign (a real minus), no decimals.
pub fn delta(d: f64) -> String {
    format!("{}{}", if d >= 0.0 { "+" } else { "\u{2212}" }, d.abs().round() as i64)
}

/// Its colour: grey under half a frame, green up, amber down.
pub fn delta_color(d: f64) -> Rgb {
    if d.abs() < 0.5 {
        REF
    } else if d > 0.0 {
        GOOD
    } else {
        WARN_TEXT
    }
}

/// m:ss. (Math.Round is banker's rounding.)
pub fn clock(s: f64) -> String {
    let s = if s.is_nan() || s < 0.0 { 0.0 } else { s };
    let t = s.round_ties_even() as i64;
    format!("{}:{:02}", t / 60, t % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(f0(f64::NAN), "--");
        assert_eq!(f0(86.5), "87");
        assert_eq!(f1(12.34), "12.3");
        assert_eq!(f2(1.234), "1.23");
        assert_eq!(k(950.0), "950");
        assert_eq!(k(1250.0), "1.3k");
        assert_eq!(k(f64::NAN), "--");
    }

    #[test]
    fn deltas() {
        assert_eq!(delta(3.2), "+3");
        assert_eq!(delta(-3.2), "\u{2212}3");
        assert_eq!(delta(0.0), "+0");
        assert_eq!(delta_color(0.4), REF);
        assert_eq!(delta_color(2.0), GOOD);
        assert_eq!(delta_color(-2.0), WARN_TEXT);
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(61.4), "1:01");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(179.6), "3:00");
    }
}
