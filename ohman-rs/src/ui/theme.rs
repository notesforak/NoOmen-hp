// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Theme.cs (item 7b, part 1): the palette, the animation maths, and the order of every multiple-choice control.
// Nothing here knows about egui, the window or the hardware, so it builds with the CLI and can be tested without a screen.
// The egui side (Color32 conversion, fonts, Visuals) is ui/skin.rs, added when the egui dependency is.
//
// PORT-NOTE: WPF's animation classes (Glide, GlideColor, Fade, SpringEase, ColorSource) are not ported as types: egui repaints every
// frame, so a control keeps its own `x`/`v` and calls `spring_step` (exact for any dt) or reads `ease_out(t)`. The numbers are
// the C# ones.

use crate::engine::settings::{FanMode, KeyAction};
use crate::lighting::Rgb;

// ---------------------------------------------------------------- colours
pub const ECO: Rgb = Rgb { r: 0x2F, g: 0xBF, b: 0x8F };
pub const BAL: Rgb = Rgb { r: 0x3F, g: 0x8C, b: 0xFF };
pub const PERF: Rgb = Rgb { r: 0xE2, g: 0x57, b: 0x2C };
pub const WARN: Rgb = Rgb { r: 0xF3, g: 0x82, b: 0x1D };
pub const DANGER: Rgb = Rgb { r: 0xFF, g: 0x5C, b: 0x5C };
pub const OK: Rgb = Rgb { r: 0x4A, g: 0xC0, b: 0x6C };

pub const CARD: Rgb = Rgb { r: 0x16, g: 0x13, b: 0x11 };
pub const SUNKEN: Rgb = Rgb { r: 0x0F, g: 0x0D, b: 0x0B };
pub const PILL: Rgb = Rgb { r: 0x20, g: 0x1C, b: 0x19 };
pub const LINE: Rgb = Rgb { r: 0x2C, g: 0x28, b: 0x25 };
pub const TEXT: Rgb = Rgb { r: 0xED, g: 0xEA, b: 0xE8 };
pub const TEXT_HI: Rgb = Rgb { r: 0xF4, g: 0xF1, b: 0xEF };
pub const SEG_TEXT: Rgb = Rgb { r: 0xA8, g: 0xA3, b: 0xA0 };
pub const HEX: Rgb = Rgb { r: 0xA2, g: 0x9D, b: 0x99 };
pub const SUB: Rgb = Rgb { r: 0x96, g: 0x91, b: 0x8D };
pub const DESC: Rgb = Rgb { r: 0x90, g: 0x8B, b: 0x87 };
pub const STATUS: Rgb = Rgb { r: 0x8A, g: 0x85, b: 0x81 };
pub const AXIS: Rgb = Rgb { r: 0x84, g: 0x7F, b: 0x7B };
pub const FOOT: Rgb = Rgb { r: 0x7E, g: 0x79, b: 0x76 };
pub const SECTION: Rgb = Rgb { r: 0x78, g: 0x73, b: 0x70 };

/// The accent follows the performance mode: 0 eco, 1 balanced (also anything unknown), 2 performance.
pub fn mode_color(i: i32) -> Rgb {
    if i == 0 {
        ECO
    } else if i == 2 {
        PERF
    } else {
        BAL
    }
}

/// `c` moved `t` of the way towards `towards`, in straight sRGB: enough for a short accent ramp. (C# casts to byte: truncation.)
pub fn mix(c: Rgb, towards: Rgb, t: f64) -> Rgb {
    let f = |a: u8, b: u8| -> u8 { (a as f64 + (b as f64 - a as f64) * t) as u8 };
    Rgb { r: f(c.r, towards.r), g: f(c.g, towards.g), b: f(c.b, towards.b) }
}

/// The light end of the accent ramp (ColorSource.Light).
pub fn accent_light(c: Rgb) -> Rgb {
    mix(c, Rgb { r: 255, g: 255, b: 255 }, 0.26)
}
/// The dark end of the accent ramp (ColorSource.Dark).
pub fn accent_dark(c: Rgb) -> Rgb {
    mix(c, Rgb { r: 0, g: 0, b: 0 }, 0.30)
}

/// Hue 0..360, saturation and lightness 0..1.
pub fn hsl(h: f64, s: f64, l: f64) -> Rgb {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
    if h < 60.0 {
        r = c;
        g = x;
    } else if h < 120.0 {
        r = x;
        g = c;
    } else if h < 180.0 {
        g = c;
        b = x;
    } else if h < 240.0 {
        g = x;
        b = c;
    } else if h < 300.0 {
        r = x;
        b = c;
    } else {
        r = c;
        b = x;
    }
    let byte = |v: f64| -> u8 { ((v + m) * 255.0).round_ties_even().clamp(0.0, 255.0) as u8 };
    Rgb { r: byte(r), g: byte(g), b: byte(b) }
}

// ---------------------------------------------------------------- animation maths
/// One frame of a damped spring towards `target`. `x` and `v` carry over between frames, so retargeting mid-flight keeps the velocity
/// (no jerk). w0 = 2*pi/duration, zeta = 1 - bounce, Apple's parametrisation; zeta >= 1 is critically damped and never passes the
/// target. Closed form, so the step is exact for any dt.
pub fn spring_step(x: &mut f64, v: &mut f64, target: f64, dt: f64, w0: f64, zeta: f64) {
    let a = *x - target;
    if zeta >= 1.0 {
        let b = *v + w0 * a;
        let e = (-w0 * dt).exp();
        *x = target + (a + b * dt) * e;
        *v = (b - w0 * (a + b * dt)) * e;
    } else {
        let wd = w0 * (1.0 - zeta * zeta).sqrt();
        let b = (*v + zeta * w0 * a) / wd;
        let e = (-zeta * w0 * dt).exp();
        let (c, s) = ((wd * dt).cos(), (wd * dt).sin());
        *x = target + e * (a * c + b * s);
        *v = e * ((wd * b - zeta * w0 * a) * c - (zeta * w0 * b + wd * a) * s);
    }
}

/// CSS cubic-bezier(x1,y1,x2,y2) easing at progress t (0..1), Newton-solved; the M3/Fluent curves are given in this form.
pub fn bezier(x1: f64, y1: f64, x2: f64, y2: f64, t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let mut u = t;
    for _ in 0..8 {
        let x = 3.0 * u * (1.0 - u) * (1.0 - u) * x1 + 3.0 * u * u * (1.0 - u) * x2 + u * u * u - t;
        let d = 3.0 * (1.0 - u) * (1.0 - u) * x1 + 6.0 * u * (1.0 - u) * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        if d.abs() < 1e-6 {
            break;
        }
        u -= x / d;
        if u < 0.0 {
            u = 0.0;
        } else if u > 1.0 {
            u = 1.0;
        }
    }
    3.0 * u * (1.0 - u) * (1.0 - u) * y1 + 3.0 * u * u * (1.0 - u) * y2 + u * u * u
}

/// A lightly under-damped spring over t in 0..1: quick start, ~2 % overshoot, settled by the end.
pub fn spring(t: f64) -> f64 {
    const A: f64 = 6.5;
    const B: f64 = 5.5;
    1.0 - (-A * t).exp() * ((B * t).cos() + A / B * (B * t).sin())
}

/// Ease-out quint: fast, then a long settle, and never past the target, what a resizing window wants.
pub fn ease_out(t: f64) -> f64 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u * u * u
}

/// Ease-out cubic (WPF CubicEase, EaseOut): the glide of a fade or a colour change.
pub fn ease_out_cubic(t: f64) -> f64 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

// ---------------------------------------------------------------- the order of every choice
/// The order of every multiple-choice control, once. The page segment, the tray submenu and the code that ticks them all index the
/// same arrays, so reordering a choice cannot leave one of them pointing elsewhere.
pub struct Choice;

pub const FAN_NAMES: [&str; 4] = ["Auto", "Max", "Curve", "Manual"];
pub const FAN_MODES: [FanMode; 4] = [FanMode::Auto, FanMode::Max, FanMode::Custom, FanMode::Manual];
pub const KEY_NAMES: [&str; 5] = ["Cycle", "Panel", "Max fan", "Run", "Off"];
pub const KEY_ACTIONS: [KeyAction; 5] = [KeyAction::Cycle, KeyAction::Show, KeyAction::MaxFan, KeyAction::Run, KeyAction::Off];
/// Lighting is two settings (mode 0 off / 1 ours / 2 Windows, and the effect) shown as one list.
pub const LIGHT_NAMES: [&str; 6] = ["Off", "Static", "Breathe", "Cycle", "Wave", "Windows"];

impl Choice {
    pub fn of_fan(m: FanMode) -> usize {
        FAN_MODES.iter().position(|x| *x == m).unwrap_or(0)
    }
    pub fn of_key(a: KeyAction) -> usize {
        KEY_ACTIONS.iter().position(|x| *x == a).unwrap_or(0)
    }
    pub fn of_light(mode: i32, effect: i32) -> usize {
        if mode == 2 {
            5
        } else if mode == 0 {
            0
        } else {
            (1 + effect.clamp(0, 3)) as usize
        }
    }
    pub fn light_mode(index: usize) -> i32 {
        if index == 5 {
            2
        } else if index == 0 {
            0
        } else {
            1
        }
    }
    pub fn light_effect(index: usize) -> i32 {
        if (1..=4).contains(&index) { index as i32 - 1 } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_colours() {
        assert_eq!(mode_color(0), ECO);
        assert_eq!(mode_color(1), BAL);
        assert_eq!(mode_color(2), PERF);
        assert_eq!(mode_color(7), BAL);
    }

    #[test]
    fn spring_settles_on_target() {
        let (mut x, mut v) = (0.0, 0.0);
        for _ in 0..600 {
            spring_step(&mut x, &mut v, 10.0, 1.0 / 60.0, 2.0 * std::f64::consts::PI / 0.35, 0.8);
        }
        assert!((x - 10.0).abs() < 1e-6);
    }

    #[test]
    fn critical_spring_never_overshoots() {
        let (mut x, mut v) = (0.0, 0.0);
        for _ in 0..300 {
            spring_step(&mut x, &mut v, 1.0, 1.0 / 60.0, 20.0, 1.0);
            assert!(x <= 1.0 + 1e-9);
        }
    }

    #[test]
    fn easing_ends() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!((spring(1.0) - 1.0).abs() < 0.05);
    }

    #[test]
    fn light_choice_round_trip() {
        for i in 0..6usize {
            assert_eq!(Choice::of_light(Choice::light_mode(i), Choice::light_effect(i)), i);
        }
    }

    #[test]
    fn hsl_primaries() {
        assert_eq!(hsl(0.0, 1.0, 0.5), Rgb::new(255, 0, 0));
        assert_eq!(hsl(120.0, 1.0, 0.5), Rgb::new(0, 255, 0));
        assert_eq!(hsl(240.0, 1.0, 0.5), Rgb::new(0, 0, 255));
    }
}
