// SPDX-License-Identifier: GPL-3.0-or-later
// The mark as pixels (Ui.cs MakeIcon / DrawMark / TempIcon): a rounded square rotated 45 degrees, filled with the same light-to-dark ramp
// as the mark on the rail, in the mode colour. With a label the number sits inside the diamond in white (the tray temperature).
// Plain Rust, no egui and no tray crate: the tray (ui/tray.rs) and the window icon take the RGBA bytes.
//
// PORT-NOTE: GDI+ drew the digits with Segoe UI Bold; here they come from a 3x5 pixel font scaled to the same height (the C# em is
// 0.68 of the box for one or two digits, 0.46 for three: cap height about 0.72 of the em). At 16-32 px a taskbar icon cannot show
// the difference. Anti-aliasing is 4x4 supersampling. WriteIco (build.cmd --make-ico) is not ported: build.rs uses brand\app.ico.

use crate::lighting::Rgb;

const SS: usize = 4; // samples per axis per pixel

/// Toward white for a positive amount, toward black for a negative one (C# Shade).
fn shade(c: Rgb, t: f64) -> [f64; 3] {
    let to = if t > 0.0 { 255.0 } else { 0.0 };
    let k = t.abs();
    let f = |v: u8| (v as f64 + (to - v as f64) * k).round_ties_even();
    [f(c.r), f(c.g), f(c.b)]
}

const DIGITS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b001, 0b001, 0b001], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
    [0b000, 0b000, 0b111, 0b000, 0b000], // -
];

fn glyph(ch: char) -> Option<&'static [u8; 5]> {
    match ch {
        '0'..='9' => Some(&DIGITS[ch as usize - '0' as usize]),
        '-' => Some(&DIGITS[10]),
        _ => None,
    }
}

/// Where the label's pixels are: true at (x, y) in box units (0..size) when a glyph covers it.
struct Label {
    chars: Vec<char>,
    cell: f64,
    left: f64,
    top: f64,
}

impl Label {
    fn new(text: &str, size: f64) -> Label {
        let chars: Vec<char> = text.chars().filter(|c| glyph(*c).is_some()).collect();
        let em = size * if chars.len() >= 3 { 0.46 } else { 0.68 };
        let cap = em * 0.72;
        let cell = cap / 5.0;
        let n = chars.len().max(1) as f64;
        let width = n * 3.0 * cell + (n - 1.0) * cell;
        Label { chars, cell, left: size / 2.0 - width / 2.0, top: size / 2.0 - cap / 2.0 }
    }
    fn covers(&self, x: f64, y: f64) -> bool {
        let gy = (y - self.top) / self.cell;
        if !(0.0..5.0).contains(&gy) {
            return false;
        }
        let gx = (x - self.left) / self.cell;
        if gx < 0.0 {
            return false;
        }
        let slot = (gx / 4.0).floor() as usize; // 3 cells of glyph + 1 of gap
        let inx = gx - slot as f64 * 4.0;
        if slot >= self.chars.len() || inx >= 3.0 {
            return false;
        }
        let rows = glyph(self.chars[slot]).unwrap();
        (rows[gy as usize] >> (2 - inx as usize)) & 1 == 1
    }
}

/// True when the point is inside a rounded square of `side` and corner `radius` centred on (mid, mid), rotated 45 degrees about it.
fn in_mark(x: f64, y: f64, mid: f64, side: f64, radius: f64) -> bool {
    // rotate the point by -45 degrees about the centre
    let (dx, dy) = (x - mid, y - mid);
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let (u, v) = (dx * c + dy * c, -dx * c + dy * c);
    let half = side / 2.0;
    let (qx, qy) = (u.abs() - (half - radius), v.abs() - (half - radius));
    if qx <= 0.0 || qy <= 0.0 {
        return u.abs() <= half && v.abs() <= half;
    }
    qx * qx + qy * qy <= radius * radius
}

/// Straight (non-premultiplied) RGBA, row by row, top first: `size` x `size` pixels.
pub fn mark_rgba(c: Rgb, size: usize, label: Option<&str>) -> Vec<u8> {
    let s = size as f64;
    let mid = s / 2.0;
    let side = s * 0.74;
    let radius = side * if label.is_none() { 0.15 } else { 0.11 };
    // the ramp is vertical in device space: top point light, bottom point dark, ends pushed a little past the shape
    let half = side * 0.71;
    let (y0, y1) = (mid - half - 1.0, mid + half + 1.0);
    let light = shade(c, 0.24);
    let dark = shade(c, -0.28);
    let lab = label.map(|t| Label::new(t, s)).filter(|l| !l.chars.is_empty());
    let mut out = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let (mut n, mut r, mut g, mut b) = (0u32, 0.0, 0.0, 0.0);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f64 + (sx as f64 + 0.5) / SS as f64;
                    let y = py as f64 + (sy as f64 + 0.5) / SS as f64;
                    if !in_mark(x, y, mid, side, radius) {
                        continue;
                    }
                    n += 1;
                    if lab.as_ref().is_some_and(|l| l.covers(x, y)) {
                        r += 255.0;
                        g += 255.0;
                        b += 255.0;
                    } else {
                        let t = ((y - y0) / (y1 - y0)).clamp(0.0, 1.0);
                        r += light[0] + (dark[0] - light[0]) * t;
                        g += light[1] + (dark[1] - light[1]) * t;
                        b += light[2] + (dark[2] - light[2]) * t;
                    }
                }
            }
            if n == 0 {
                continue;
            }
            let i = (py * size + px) * 4;
            let nf = n as f64;
            out[i] = (r / nf).round_ties_even().clamp(0.0, 255.0) as u8;
            out[i + 1] = (g / nf).round_ties_even().clamp(0.0, 255.0) as u8;
            out[i + 2] = (b / nf).round_ties_even().clamp(0.0, 255.0) as u8;
            out[i + 3] = (255.0 * nf / (SS * SS) as f64).round_ties_even() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: Rgb = Rgb { r: 0x3F, g: 0x8C, b: 0xFF };

    #[test]
    fn size_centre_and_corner() {
        let p = mark_rgba(BLUE, 32, None);
        assert_eq!(p.len(), 32 * 32 * 4);
        let centre = (16 * 32 + 16) * 4;
        assert_eq!(p[centre + 3], 255, "the middle of the diamond is opaque");
        assert_eq!(p[3], 0, "the corner of the box is transparent");
    }

    #[test]
    fn gradient_runs_light_to_dark_downwards() {
        let p = mark_rgba(BLUE, 64, None);
        let at = |y: usize| p[(y * 64 + 32) * 4 + 2]; // blue channel down the middle column
        assert!(at(20) > at(44), "top point is lighter than the bottom point");
    }

    #[test]
    fn label_puts_white_in_the_middle() {
        let p = mark_rgba(BLUE, 32, Some("88"));
        let white = p.chunks(4).filter(|px| px[0] == 255 && px[1] == 255 && px[2] == 255 && px[3] == 255).count();
        assert!(white > 10, "digits are drawn in white, got {white}");
        let plain = mark_rgba(BLUE, 32, None);
        assert_ne!(p, plain);
    }
}
