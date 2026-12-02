// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Keyboard.cs (item 7d), the part without drawing: the key layouts (`KeyDef`, `build`), the HID usage of every drawn key,
// the match between drawn keys and the lamps of a LampArray (`bind_lamps`), the follower table the engine uses to copy colours
// to lamps no key owns (`followers`), and the state/geometry of the board view (`KeyboardModel`: colours with the 35 % ease, the
// smooth blend, key rectangles, hit test with the 11 px snap). Painting and pointer events are in ui/keyboard_paint.rs (gui).
//
// Zones follow HP's four-zone firmware order (0 right, 1 middle, 2 left, 3 WASD), the order of the colour table; the ZONE_*
// constants live in engine/light.rs and are re-exported here.

use crate::hid::LampArray;
use crate::lighting::Rgb;
use crate::log;
use std::collections::HashSet;

pub use crate::engine::light::{ZONE_LEFT, ZONE_MIDDLE, ZONE_RIGHT, ZONE_WASD};

pub const OFF_CAP: Rgb = Rgb { r: 0x1F, g: 0x1C, b: 0x1A };
pub const OFF_LEGEND: Rgb = Rgb { r: 0x84, g: 0x7F, b: 0x7B };
pub const WIN_LEGEND: Rgb = Rgb { r: 0xA2, g: 0x9D, b: 0x99 };
pub const MINI_OFF: Rgb = Rgb { r: 0x2B, g: 0x28, b: 0x26 };
pub const CARD: Rgb = Rgb { r: 0x16, g: 0x13, b: 0x11 };

/// C# `KeyDef`.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyDef {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// A zone index (0..3), or after `bind_lamps` the id of the lamp that lights this key.
    pub zone: usize,
    pub index: usize,
    pub on_numpad: bool,
    /// HID usage on the keyboard page (0x07), 0 when we have no name for this key.
    pub usage: u16,
}

impl KeyDef {
    pub fn row(&self) -> i32 {
        self.y as i32
    }
}

/// Zone indices in left-to-right reading order, for chips and legends.
pub fn display_order(zones: usize) -> Vec<usize> {
    if zones == 4 { vec![ZONE_LEFT, ZONE_MIDDLE, ZONE_RIGHT, ZONE_WASD] } else { vec![0] }
}

pub fn zone_name(zones: usize, zone: usize) -> &'static str {
    if zones != 4 {
        return "Keyboard";
    }
    if zone == ZONE_LEFT {
        "Left"
    } else if zone == ZONE_MIDDLE {
        "Middle"
    } else if zone == ZONE_RIGHT {
        "Right"
    } else {
        "WASD"
    }
}

/// "Tab:1.5" -> ("Tab", 1.5); a spec without a usable colon is all label, width 1.
fn split_spec(spec: &str) -> (String, f64) {
    if let Some(c) = spec.rfind(':') {
        if c > 0 {
            let w = spec[c + 1..].parse::<f64>().unwrap_or(1.0);
            return (spec[..c].to_string(), w);
        }
    }
    (spec.to_string(), 1.0)
}

/// A compact laptop keyboard (the Transcend 14 shape); with numpad adds the 4-column block on the right.
pub fn build(numpad: bool, zones: usize) -> Vec<KeyDef> {
    let mut keys: Vec<KeyDef> = Vec::new();
    let rows: [&[&str]; 6] = [
        &["Esc", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "Del"],
        &["`", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-", "=", "\u{232B}:2.2"],
        &["Tab:1.5", "Q", "W", "E", "R", "T", "Y", "U", "I", "O", "P", "[", "]", "\\:1.7"],
        &["Caps:1.8", "A", "S", "D", "F", "G", "H", "J", "K", "L", ";", "'", "Enter:2.4"],
        &["Shift:2.3", "Z", "X", "C", "V", "B", "N", "M", ",", ".", "/", "Shift:2.9"],
        &["Ctrl", "Fn", "Win", "Alt", " :6.4", "Alt", "Ctrl", "\u{25C0}", "\u{25B2}\u{25BC}", "\u{25B6}"],
    ];
    let mut y = 0.0;
    let mut idx = 0usize;
    for row in rows.iter() {
        let mut x = 0.0;
        for spec in row.iter() {
            let (label, w) = split_spec(spec);
            keys.push(KeyDef { label: label.trim().to_string(), x, y, w, h: 1.0, zone: 0, index: idx, on_numpad: false, usage: 0 });
            idx += 1;
            x += w;
        }
        y += 1.0;
    }
    if numpad {
        let nx = 15.3;
        let np: [&[&str]; 5] = [&["Num", "/", "*", "-"], &["7", "8", "9", "+"], &["4", "5", "6", ""], &["1", "2", "3", "Ent"], &["0:2", ".", ""]];
        let mut ny = 1.0;
        for row in np.iter() {
            let mut x = nx;
            for spec in row.iter() {
                let (label, w) = split_spec(spec);
                if !label.is_empty() {
                    keys.push(KeyDef { label, x, y: ny, w, h: 1.0, zone: 0, index: idx, on_numpad: true, usage: 0 });
                    idx += 1;
                }
                x += w;
            }
            ny += 1.0;
        }
    }
    for k in keys.iter_mut() {
        k.usage = usage_of(k);
    }
    for k in keys.iter_mut() {
        if zones != 4 {
            k.zone = 0;
            continue;
        }
        let mid = k.x + k.w / 2.0;
        let wasd = k.label == "W" || k.label == "A" || k.label == "S" || k.label == "D";
        // Edges from an owner's photo of an 8912 lit in four colours (#65): R, F, V, 5 and F5 are the left zone's last keys, ], ', /
        // and F12 the middle's, and on the bottom row everything after the right Alt is the right zone.
        let right_from = if k.row() == 5 { 11.4 } else { 13.25 };
        k.zone = if wasd {
            ZONE_WASD
        } else if mid < 5.9 {
            ZONE_LEFT
        } else if mid < right_from {
            ZONE_MIDDLE
        } else {
            ZONE_RIGHT
        };
    }
    keys
}

/// HID Usage Tables, Keyboard/Keypad page (0x07). Only the keys this layout draws.
const USAGES: &[(&str, u16)] = &[
    ("Esc", 0x29), ("Enter", 0x28), ("Tab", 0x2B), ("Caps", 0x39), ("Del", 0x4C), ("`", 0x35), ("-", 0x2D), ("=", 0x2E), ("[", 0x2F),
    ("]", 0x30), ("\\", 0x31), (";", 0x33), ("'", 0x34), (",", 0x36), (".", 0x37), ("/", 0x38),
    ("F1", 0x3A), ("F2", 0x3B), ("F3", 0x3C), ("F4", 0x3D), ("F5", 0x3E), ("F6", 0x3F), ("F7", 0x40), ("F8", 0x41), ("F9", 0x42),
    ("F10", 0x43), ("F11", 0x44), ("F12", 0x45),
    ("1", 0x1E), ("2", 0x1F), ("3", 0x20), ("4", 0x21), ("5", 0x22), ("6", 0x23), ("7", 0x24), ("8", 0x25), ("9", 0x26), ("0", 0x27),
    ("Num", 0x53), ("Ent", 0x58), ("Win", 0xE3), ("Fn", 0x00),
];

fn lookup_usage(l: &str) -> u16 {
    if l.len() == 1 {
        let c = l.as_bytes()[0];
        if c.is_ascii_uppercase() {
            return 0x04 + (c - b'A') as u16;
        }
    }
    USAGES.iter().find(|(n, _)| *n == l).map(|(_, u)| *u).unwrap_or(0)
}

/// The HID usage for one drawn key. Labels alone are not enough: this layout has two Shifts, two Ctrls, two Alts and a numpad that
/// repeats every digit, so the key's place on the board decides.
fn usage_of(k: &KeyDef) -> u16 {
    let l = k.label.as_str();
    if k.on_numpad {
        let b = l.as_bytes();
        if b.len() == 1 && (b'1'..=b'9').contains(&b[0]) {
            return 0x59 + (b[0] - b'1') as u16;
        }
        match l {
            "0" => return 0x62,
            "." => return 0x63,
            "/" => return 0x54,
            "*" => return 0x55,
            "-" => return 0x56,
            "+" => return 0x57,
            _ => {}
        }
    }
    let left = k.x < 7.0;
    match l {
        "Shift" => return if left { 0xE1 } else { 0xE5 },
        "Ctrl" => return if left { 0xE0 } else { 0xE4 },
        "Alt" => return if left { 0xE2 } else { 0xE6 },
        "\u{232B}" => return 0x2A, // backspace
        "\u{25C0}" => return 0x50, // left
        "\u{25B6}" => return 0x4F, // right
        "\u{25B2}\u{25BC}" => return 0x52, // one key for up and down on this shape; call it up
        "" => return 0x2C, // the space bar is drawn with a blank label
        _ => {}
    }
    lookup_usage(l)
}

/// Point each drawn key at the lamp that lights it. The device says which key each of its lamps is under, so the match is the
/// hardware's own; any key the device did not name falls back to the nearest lamp by position. Afterwards a key's `zone` is its lamp
/// id and the rest of the app carries on in zone indices exactly as it does with four.
pub fn bind_lamps(keys: &mut [KeyDef], la: &LampArray) {
    bind_lamps_log(keys, la, true);
}

fn bind_lamps_log(keys: &mut [KeyDef], la: &LampArray, write_log: bool) {
    let mut max_x = 0.0f64;
    let mut max_y = 0.0f64;
    for k in keys.iter() {
        max_x = max_x.max(k.x + k.w);
        max_y = max_y.max(k.y + k.h);
    }
    if max_x <= 0.0 || max_y <= 0.0 || la.lamp_count == 0 {
        return;
    }
    let mut by_usage: std::collections::HashMap<u16, usize> = std::collections::HashMap::new();
    for i in 0..la.lamp_count {
        let u = la.key_usage.get(i).copied().unwrap_or(0);
        if u != 0 && u != 0xFFFF {
            by_usage.entry(u).or_insert(i);
        }
    }
    let mut named = 0;
    let mut claimed = vec![false; la.lamp_count];
    let mut rest: Vec<usize> = Vec::new();
    for (n, k) in keys.iter_mut().enumerate() {
        if k.usage != 0 {
            if let Some(&lamp) = by_usage.get(&k.usage) {
                k.zone = lamp;
                claimed[lamp] = true;
                named += 1;
                continue;
            }
        }
        rest.push(n);
    }
    // By position second, and to a lamp no other key has. Fn, and the right Ctrl a MAX 16 does not have (it has Copilot there), used
    // to land on the left arrow's lamp and paint it twice.
    for n in rest {
        let k = &mut keys[n];
        let z = nearest(la, (k.x + k.w / 2.0) / max_x, (k.y + k.h / 2.0) / max_y, &claimed);
        k.zone = z;
        claimed[z] = true;
    }
    if write_log {
        log::write(&format!("lamparray: {} of {} drawn keys matched a lamp by HID usage; the rest by position", named, keys.len()));
    }
}

/// The lamp closest to a point given as a fraction of the board, in the device's own bounding box. An unclaimed lamp wins only when
/// it is within a key's width of the nearest one: a key whose own lamp is taken shares it rather than reaching across the board.
fn nearest(la: &LampArray, fx: f64, fy: f64, claimed: &[bool]) -> usize {
    let want = fx * la.width_micrometres as f64;
    let want_y = fy * la.height_micrometres as f64;
    let mut best: Option<usize> = None;
    let mut any = 0usize;
    let mut best_d = f64::MAX;
    let mut any_d = f64::MAX;
    for i in 0..la.lamp_count {
        let dx = la.x[i] as f64 - want;
        let dy = la.y[i] as f64 - want_y;
        let d = dx * dx + dy * dy;
        if d < any_d {
            any_d = d;
            any = i;
        }
        if !claimed[i] && d < best_d {
            best_d = d;
            best = Some(i);
        }
    }
    const REACH: f64 = 10000.0; // micrometres, about half a key
    match best {
        Some(b) if best_d.sqrt() <= any_d.sqrt() + REACH => b,
        _ => any,
    }
}

/// For every lamp no drawn key owns, the owned lamp it should copy: the one with the same HID usage (a MAX 16 lights its spacebar
/// with five lamps and the drawing has one key there), else the nearest owned lamp on the same row, to its left first. -1 for
/// owned lamps. Built from the same data the keyboard page uses, so the engine gets the same answer with no window open.
pub fn followers(la: &LampArray) -> Vec<i32> {
    let n = la.lamp_count;
    let mut lead = vec![-1i32; n];
    let mut keys = build(n > 90, n);
    bind_lamps_log(&mut keys, la, false);
    let mut owned = vec![false; n];
    for k in keys.iter() {
        if k.zone < n {
            owned[k.zone] = true;
        }
    }
    let mut by_usage: std::collections::HashMap<u16, usize> = std::collections::HashMap::new();
    for i in 0..n {
        let u = la.key_usage.get(i).copied().unwrap_or(0);
        if owned[i] && u > 0x03 && u != 0xFFFF {
            by_usage.entry(u).or_insert(i);
        }
    }
    const ROW: f64 = 5000.0; // micrometres; rows sit ~18 mm apart
    for i in 0..n {
        if owned[i] {
            continue;
        }
        let u = la.key_usage.get(i).copied().unwrap_or(0);
        if u > 0x03 && u != 0xFFFF {
            if let Some(&l) = by_usage.get(&u) {
                lead[i] = l as i32;
                continue;
            }
        }
        let mut left: i32 = -1;
        let mut right: i32 = -1;
        let mut left_d = f64::MAX;
        let mut right_d = f64::MAX;
        for j in 0..n {
            if !owned[j] || ((la.y[j] - la.y[i]) as f64).abs() > ROW {
                continue;
            }
            let dx = (la.x[j] - la.x[i]) as f64;
            if dx <= 0.0 && -dx < left_d {
                left_d = -dx;
                left = j as i32;
            }
            if dx > 0.0 && dx < right_d {
                right_d = dx;
                right = j as i32;
            }
        }
        lead[i] = if left >= 0 { left } else { right };
    }
    lead
}

// ---------------------------------------------------------------- the Primax drawing

/// C# `McuBoard.Layout()`: OGH's own drawing of the keyboard, every key it has. Rows are OGH's rows; x and width are in key pitches
/// (Q to W), with the gap between keys folded into the width like the other layouts. `zone` is the key's index (one colour per key).
pub fn mcu_layout(b: &crate::mcu_keyboard::McuBoard) -> Vec<KeyDef> {
    let q = b.names.iter().position(|n| n == "Q");
    let w = b.names.iter().position(|n| n == "W");
    let (Some(q), Some(w)) = (q, w) else { return Vec::new() };
    let pitch = (b.px[w] - b.px[q]) as f64;
    if pitch <= 0.0 {
        return Vec::new();
    }
    let gap = pitch - b.pw[q] as f64;
    let mut left = i32::MAX;
    let mut rows: Vec<i32> = Vec::new();
    for k in 0..b.names.len() {
        left = left.min(b.px[k]);
        if !rows.contains(&b.py[k]) {
            rows.push(b.py[k]);
        }
    }
    rows.sort();
    let mut keys = Vec::with_capacity(b.names.len());
    for k in 0..b.names.len() {
        let row = rows.iter().position(|r| *r == b.py[k]).unwrap_or(0);
        keys.push(KeyDef {
            label: crate::mcu_keyboard::label_of(&b.names[k]),
            x: (b.px[k] - left) as f64 / pitch,
            y: row as f64,
            w: (b.pw[k] as f64 + gap) / pitch,
            h: 1.0,
            zone: k,
            index: k,
            on_numpad: false,
            usage: b.usage[k],
        });
    }
    keys
}

// ---------------------------------------------------------------- the view's state

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl KRect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

fn clamp01(v: f64) -> f64 {
    v.max(0.0).min(1.0)
}

/// C# `Ease`: 35 % of the way per rendered frame, snapping when one step away.
fn ease(a: u8, b: u8) -> u8 {
    let d = b as i32 - a as i32;
    if d.abs() <= 1 {
        return b;
    }
    (a as f64 + d as f64 * 0.35) as u8
}

/// C# `Mix` (truncating, like the byte cast there).
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = clamp01(t);
    let f = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t) as u8;
    Rgb { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b) }
}

/// C# `Scale`.
pub fn scale(c: Rgb, f: f64) -> Rgb {
    let f = clamp01(f);
    Rgb { r: (c.r as f64 * f) as u8, g: (c.g as f64 * f) as u8, b: (c.b as f64 * f) as u8 }
}

pub fn luma(c: Rgb) -> f64 {
    (0.299 * c.r as f64 + 0.587 * c.g as f64 + 0.114 * c.b as f64) / 255.0
}

/// Snap distance: a little over the gap between keys, and between rows.
const SNAP: f64 = 11.0;

/// C# `KeyboardView` without the drawing.
pub struct KeyboardModel {
    pub keys: Vec<KeyDef>,
    pub interactive: bool,
    pub selectable: bool,
    pub off: bool,
    pub windows_owned: bool,
    /// Effects: blend between the zone colours across the board instead of four hard bands.
    pub smooth: bool,
    /// 0..1: the brightness slider dims the drawing too.
    pub level: f64,
    pub gap: f64,
    pub row_pitch: f64,
    pub selected: HashSet<usize>,
    pub hover: HashSet<usize>,
    shown: Vec<Rgb>,
    target: Vec<Rgb>,
    zones: usize,
    units_w: f64,
    units_h: f64,
    hovered: Option<usize>,
}

impl KeyboardModel {
    /// `Gap = 5, RowPitch = 39` are the page's defaults; the Home mini uses 1.5 and 9.5.
    pub fn new(interactive: bool, gap: f64, row_pitch: f64) -> KeyboardModel {
        KeyboardModel {
            keys: Vec::new(),
            interactive,
            selectable: true,
            off: false,
            windows_owned: false,
            smooth: false,
            level: 1.0,
            gap,
            row_pitch,
            selected: HashSet::new(),
            hover: HashSet::new(),
            shown: Vec::new(),
            target: Vec::new(),
            zones: 1,
            units_w: 15.5,
            units_h: 6.0,
            hovered: None,
        }
    }

    pub fn set_layout(&mut self, keys: Vec<KeyDef>) {
        self.units_w = 0.0;
        self.units_h = 0.0;
        self.zones = 1;
        for k in keys.iter() {
            self.units_w = self.units_w.max(k.x + k.w);
            self.units_h = self.units_h.max(k.y + k.h);
            self.zones = self.zones.max(k.zone + 1);
        }
        self.keys = keys;
    }

    pub fn zones(&self) -> usize {
        self.zones
    }

    pub fn shown(&self) -> &[Rgb] {
        &self.shown
    }

    /// `animate` eases the drawing toward the new colours instead of jumping. Returns true when `tick` has work to do.
    pub fn set_colors(&mut self, c: &[Rgb], animate: bool) -> bool {
        if !animate || self.shown.len() != c.len() {
            self.shown = c.to_vec();
            self.target = c.to_vec();
            return false;
        }
        self.target = c.to_vec();
        self.shown != self.target
    }

    /// One rendered frame of the ease; true while the drawing is still moving.
    pub fn tick(&mut self) -> bool {
        let mut done = true;
        for i in 0..self.shown.len().min(self.target.len()) {
            let a = self.shown[i];
            let b = self.target[i];
            self.shown[i] = Rgb { r: ease(a.r, b.r), g: ease(a.g, b.g), b: ease(a.b, b.b) };
            if self.shown[i] != b {
                done = false;
            }
        }
        !done
    }

    pub fn height(&self) -> f64 {
        self.units_h * self.row_pitch - self.gap
    }

    fn unit(&self, width: f64) -> f64 {
        (width + self.gap) / self.units_w.max(0.0001)
    }

    pub fn key_rect(&self, k: &KeyDef, width: f64) -> KRect {
        let u = self.unit(width);
        KRect { x: k.x * u, y: k.y * self.row_pitch, w: (k.w * u - self.gap).max(1.0), h: (k.h * self.row_pitch - self.gap).max(1.0) }
    }

    fn zone_index(&self, k: &KeyDef) -> usize {
        k.zone.min(self.shown.len().saturating_sub(1))
    }

    pub fn zone_color(&self, k: &KeyDef) -> Rgb {
        if self.shown.is_empty() {
            return OFF_CAP;
        }
        if self.smooth && self.shown.len() > 1 {
            return self.smooth_color(k);
        }
        self.shown[self.zone_index(k)]
    }

    /// The colour a key shows when the zones are blended: the two nearest zone centres, mixed by how far across the board the key
    /// sits. Only a four-zone board has bands to blend; a per-key board already has a colour per key. WASD keeps its own colour and
    /// the sweep runs over the three bands across the board (#87).
    fn smooth_color(&self, k: &KeyDef) -> Rgb {
        if self.zones != 4 || self.shown.len() < 4 {
            return self.shown[self.zone_index(k)];
        }
        if k.zone == ZONE_WASD {
            return self.shown[ZONE_WASD];
        }
        let order = [ZONE_LEFT, ZONE_MIDDLE, ZONE_RIGHT];
        let n = 3i32;
        let t = (k.x + k.w / 2.0) / self.units_w * n as f64 - 0.5;
        let i0f = t.floor();
        let f = t - i0f;
        let i0 = (i0f as i32).max(0).min(n - 1);
        let i1 = (i0f as i32 + 1).max(0).min(n - 1);
        mix(self.shown[order[i0 as usize]], self.shown[order[i1 as usize]], f)
    }

    /// What `OnRender` decides per key, for the painter: fill, legend (colour, alpha 0..255) and the state rings.
    pub fn key_look(&self, k: &KeyDef) -> KeyLook {
        let lit = !self.off && !self.windows_owned && !self.shown.is_empty();
        let lv = 0.35 + 0.65 * clamp01(self.level);
        let any_hover = self.interactive && !self.hover.is_empty();
        let any_sel = self.interactive && !self.selected.is_empty();
        let sel = any_sel && self.selected.contains(&k.index);
        let hov = any_hover && self.hover.contains(&k.index);
        let mut fill;
        let legend;
        let mut legend_a: u8;
        if lit {
            fill = scale(self.zone_color(k), lv);
            if luma(fill) > 0.62 {
                legend = Rgb { r: 0, g: 0, b: 0 };
                legend_a = 0x80;
            } else {
                legend = Rgb { r: 255, g: 255, b: 255 };
                legend_a = 0xCC;
            }
        } else {
            fill = if self.interactive { OFF_CAP } else { MINI_OFF };
            legend = if self.windows_owned { WIN_LEGEND } else { OFF_LEGEND };
            legend_a = 255;
        }
        // keys outside the group under the pointer step back rather than disappear
        if any_hover && !hov && !sel {
            fill = mix(CARD, fill, 0.32);
            legend_a = (legend_a as f64 * 0.45).round() as u8;
        }
        KeyLook { fill, legend, legend_alpha: legend_a, selected: sel, hovered: hov, radius: if self.interactive { 4.0 } else { 2.0 } }
    }

    /// The key under the point, or the nearest one within the snap distance. A point in a gap belongs to whoever is closest, so there
    /// are no dead clicks. Returns an index into `keys`.
    pub fn hit(&self, px: f64, py: f64, width: f64) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_d = f64::MAX;
        for (n, k) in self.keys.iter().enumerate() {
            let r = self.key_rect(k, width);
            if r.contains(px, py) {
                return Some(n);
            }
            let dx = if px < r.x { r.x - px } else if px > r.x + r.w { px - (r.x + r.w) } else { 0.0 };
            let dy = if py < r.y { r.y - py } else if py > r.y + r.h { py - (r.y + r.h) } else { 0.0 };
            let d = dx * dx + dy * dy;
            if d < best_d {
                best_d = d;
                best = Some(n);
            }
        }
        if best_d <= SNAP * SNAP { best } else { None } // past the edge of the board, nothing is hovered
    }

    /// OnMouseMove / OnMouseLeave: `Some(Some(i))` or `Some(None)` when the hovered key changed (C# KeyHovered), `None` otherwise.
    pub fn pointer_moved(&mut self, p: Option<(f64, f64)>, width: f64) -> Option<Option<usize>> {
        if !self.interactive || !self.selectable {
            return None;
        }
        let k = p.and_then(|(x, y)| self.hit(x, y, width));
        if k == self.hovered {
            return None;
        }
        self.hovered = k;
        Some(k)
    }
}

/// How one key is drawn.
#[derive(Clone, Copy, Debug)]
pub struct KeyLook {
    pub fill: Rgb,
    pub legend: Rgb,
    pub legend_alpha: u8,
    pub selected: bool,
    pub hovered: bool,
    pub radius: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_counts_and_zones() {
        let k = build(false, 4);
        assert_eq!(k.len(), 14 + 14 + 14 + 13 + 12 + 10);
        let w = k.iter().find(|k| k.label == "W").unwrap();
        assert_eq!(w.zone, ZONE_WASD);
        let esc = k.iter().find(|k| k.label == "Esc").unwrap();
        assert_eq!(esc.zone, ZONE_LEFT);
        let del = k.iter().find(|k| k.label == "Del").unwrap();
        assert_eq!(del.zone, ZONE_RIGHT);
        assert_eq!(build(false, 1).iter().filter(|k| k.zone != 0).count(), 0);
    }

    #[test]
    fn numpad_adds_keys_and_usages() {
        let k = build(true, 4);
        let np: Vec<_> = k.iter().filter(|k| k.on_numpad).collect();
        assert_eq!(np.len(), 4 + 4 + 3 + 4 + 2);
        let seven = np.iter().find(|k| k.label == "7").unwrap();
        assert_eq!(seven.usage, 0x5F);
        let space = k.iter().find(|k| k.label.is_empty()).unwrap();
        assert_eq!(space.usage, 0x2C);
        let lshift = k.iter().find(|k| k.label == "Shift").unwrap();
        assert_eq!(lshift.usage, 0xE1);
        let q = k.iter().find(|k| k.label == "Q").unwrap();
        assert_eq!(q.usage, 0x14);
    }

    #[test]
    fn ease_snaps_and_moves() {
        assert_eq!(ease(0, 1), 1);
        assert_eq!(ease(0, 100), 35);
        assert_eq!(ease(200, 100), 165);
    }

    #[test]
    fn hit_snaps_across_a_gap() {
        let mut m = KeyboardModel::new(true, 5.0, 39.0);
        m.set_layout(build(false, 4));
        let r = m.key_rect(&m.keys[1].clone(), 590.0);
        // the gap just right of F1 still belongs to F1 or its neighbour, never nothing
        assert!(m.hit(r.x + r.w + 2.0, r.y + 5.0, 590.0).is_some());
        assert!(m.hit(-40.0, -40.0, 590.0).is_none());
    }
}
