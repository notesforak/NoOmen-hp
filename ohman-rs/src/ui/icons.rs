// SPDX-License-Identifier: GPL-3.0-or-later
// The icons of Ui.cs / Controls.cs: SVG-style path data (24-unit box: M L H V C A Z, absolute and relative) read into polylines.
// Plain Rust, no egui, so it builds with the CLI and is covered by tests; ui/controls_paint.rs draws the result (icon_stroke /
// icon_fill). WPF's Geometry.Parse does this in the C#.
//
// PORT-NOTE: only the commands the icons use are read (M m L l H h V v C c A a Z z, with implicit repeats). Anything else ends the
// path at that point instead of guessing.

use std::f64::consts::PI;

// ---------------------------------------------------------------- the icon strings of Ui.cs (24-unit box)
pub const FAN: &str = "M12 12 C9.6 8.4 8.4 5 10.3 2 C14.6 2.4 15.9 6.6 12 9 M12 12 C15.3 13.2 17.6 16.2 16.6 19.6 C12.5 20.6 9.4 17.6 12 15 M12 12 C11.1 15.4 8 17.8 4.6 16.4 C4 12.2 7.2 9.8 12 9";
pub const LEAF: &str = "M4 20 C4 11 10 4 20 4 C20 13 14 20 4 20 Z M4 20 L13 11";
pub const SCALE: &str = "M12 3 L12 21 M8 21 L16 21 M4 7 L20 7 M4 7 L1.5 13 A2.5 2 0 0 0 6.5 13 Z M20 7 L17.5 13 A2.5 2 0 0 0 22.5 13 Z";
pub const BOLT: &str = "M13 2 L4 14 L11 14 L10 22 L20 9 L13 9 Z";
pub const ICO_HOME_RING: &str = "M12 3.5 A8.5 8.5 0 1 0 12 20.5 A8.5 8.5 0 1 0 12 3.5 Z";
pub const ICO_HOME_DOT: &str = "M12 8.6 A3.4 3.4 0 1 0 12 15.4 A3.4 3.4 0 1 0 12 8.6 Z";
pub const ICO_UPDATE: &str = "M12 4 V14.2 M7.6 10.2 L12 14.8 L16.4 10.2 M4.6 19 H19.4";
pub const ICO_FANS: &str = "M3 8.5 C5.5 5.5 8.5 11.5 12 8.5 C15.5 5.5 18.5 11.5 21 8.5 M3 15.5 C5.5 12.5 8.5 18.5 12 15.5 C15.5 12.5 18.5 18.5 21 15.5";
pub const ICO_BENCH: &str = "M4.2 17.5 A8.5 8.5 0 1 1 19.8 17.5 M12 13.5 L16.2 9.3";
pub const ICO_BENCH_DOT: &str = "M12 12 A1.5 1.5 0 1 0 12 15 A1.5 1.5 0 1 0 12 12 Z";
pub const ICO_KBD: &str = "M2.5 7.5 A2 2 0 0 1 4.5 5.5 H19.5 A2 2 0 0 1 21.5 7.5 V16.5 A2 2 0 0 1 19.5 18.5 H4.5 A2 2 0 0 1 2.5 16.5 Z M6 9.5 H6.4 M9.8 9.5 H10.2 M13.6 9.5 H14 M17.4 9.5 H17.8 M6 12.5 H6.4 M9.8 12.5 H10.2 M13.6 12.5 H14 M17.4 12.5 H17.8 M7.5 15.5 H16.5";

#[derive(Clone, Debug, PartialEq)]
pub struct SubPath {
    pub pts: Vec<(f64, f64)>,
    pub closed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub subs: Vec<SubPath>,
}

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scan<'a> {
    fn skip(&mut self) {
        while self.i < self.b.len() && (self.b[self.i] == b' ' || self.b[self.i] == b',' || self.b[self.i] == b'\t' || self.b[self.i] == b'\n' || self.b[self.i] == b'\r') {
            self.i += 1;
        }
    }
    fn at_number(&mut self) -> bool {
        self.skip();
        self.i < self.b.len() && (self.b[self.i].is_ascii_digit() || self.b[self.i] == b'-' || self.b[self.i] == b'+' || self.b[self.i] == b'.')
    }
    fn number(&mut self) -> Option<f64> {
        self.skip();
        let s = self.i;
        if self.i < self.b.len() && (self.b[self.i] == b'-' || self.b[self.i] == b'+') {
            self.i += 1;
        }
        let mut dot = false;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c.is_ascii_digit() {
                self.i += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.i += 1;
            } else {
                break;
            }
        }
        if self.i < self.b.len() && (self.b[self.i] == b'e' || self.b[self.i] == b'E') {
            self.i += 1;
            if self.i < self.b.len() && (self.b[self.i] == b'-' || self.b[self.i] == b'+') {
                self.i += 1;
            }
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                self.i += 1;
            }
        }
        std::str::from_utf8(&self.b[s..self.i]).ok()?.parse().ok()
    }
    /// An arc flag is a single 0 or 1 and may be glued to the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        match self.b.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Some(false)
            }
            Some(b'1') => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }
}

fn cubic(out: &mut Vec<(f64, f64)>, p0: (f64, f64), p1: (f64, f64), p2: (f64, f64), p3: (f64, f64)) {
    const N: usize = 16;
    for k in 1..=N {
        let t = k as f64 / N as f64;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0, a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1));
    }
}

/// SVG endpoint arc (spec F.6.5) as points after the start, ending exactly at (x2, y2).
fn arc(out: &mut Vec<(f64, f64)>, p1: (f64, f64), rx: f64, ry: f64, phi_deg: f64, fa: bool, fs: bool, p2: (f64, f64)) {
    let (x1, y1) = p1;
    let (x2, y2) = p2;
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || (x1 == x2 && y1 == y2) {
        out.push(p2);
        return;
    }
    let phi = phi_deg.to_radians();
    let (cp, sp) = (phi.cos(), phi.sin());
    let (dx, dy) = ((x1 - x2) / 2.0, (y1 - y2) / 2.0);
    let (x1p, y1p) = (cp * dx + sp * dy, -sp * dx + cp * dy);
    let lambda = x1p * x1p / (rx * rx) + y1p * y1p / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = (num / den).max(0.0).sqrt();
    if fa == fs {
        coef = -coef;
    }
    let (cxp, cyp) = (coef * rx * y1p / ry, -coef * ry * x1p / rx);
    let (cx, cy) = (cp * cxp - sp * cyp + (x1 + x2) / 2.0, sp * cxp + cp * cyp + (y1 + y2) / 2.0);
    let u = ((x1p - cxp) / rx, (y1p - cyp) / ry);
    let v = ((-x1p - cxp) / rx, (-y1p - cyp) / ry);
    let theta1 = u.1.atan2(u.0);
    let mut dtheta = (u.0 * v.1 - u.1 * v.0).atan2(u.0 * v.0 + u.1 * v.1);
    if !fs && dtheta > 0.0 {
        dtheta -= 2.0 * PI;
    } else if fs && dtheta < 0.0 {
        dtheta += 2.0 * PI;
    }
    let n = ((dtheta.abs() / (PI / 12.0)).ceil() as usize).max(1);
    for k in 1..=n {
        if k == n {
            out.push(p2);
            break;
        }
        let t = theta1 + dtheta * k as f64 / n as f64;
        out.push((cx + rx * t.cos() * cp - ry * t.sin() * sp, cy + rx * t.cos() * sp + ry * t.sin() * cp));
    }
}

impl Icon {
    pub fn parse(d: &str) -> Icon {
        let mut sc = Scan { b: d.as_bytes(), i: 0 };
        let mut subs: Vec<SubPath> = Vec::new();
        let mut cur: Option<SubPath> = None;
        let (mut x, mut y) = (0.0_f64, 0.0_f64);
        let (mut sx, mut sy) = (0.0_f64, 0.0_f64);
        let mut cmd = b' ';
        loop {
            sc.skip();
            if sc.i >= sc.b.len() {
                break;
            }
            let c = sc.b[sc.i];
            if c.is_ascii_alphabetic() {
                cmd = c;
                sc.i += 1;
                if cmd == b'Z' || cmd == b'z' {
                    if let Some(mut s) = cur.take() {
                        s.closed = true;
                        subs.push(s);
                    }
                    x = sx;
                    y = sy;
                    // a command after Z starts a new subpath at the start point
                    cur = None;
                    continue;
                }
            } else if !sc.at_number() {
                break;
            }
            let rel = cmd.is_ascii_lowercase();
            let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
            match cmd.to_ascii_uppercase() {
                b'M' => {
                    let (Some(a), Some(b)) = (sc.number(), sc.number()) else { break };
                    if let Some(s) = cur.take() {
                        subs.push(s);
                    }
                    x = ox + a;
                    y = oy + b;
                    sx = x;
                    sy = y;
                    cur = Some(SubPath { pts: vec![(x, y)], closed: false });
                    cmd = if rel { b'l' } else { b'L' }; // further pairs are lines
                }
                b'L' => {
                    let (Some(a), Some(b)) = (sc.number(), sc.number()) else { break };
                    x = ox + a;
                    y = oy + b;
                    cur.get_or_insert_with(|| SubPath { pts: vec![(sx, sy)], closed: false }).pts.push((x, y));
                }
                b'H' => {
                    let Some(a) = sc.number() else { break };
                    x = ox + a;
                    cur.get_or_insert_with(|| SubPath { pts: vec![(sx, sy)], closed: false }).pts.push((x, y));
                }
                b'V' => {
                    let Some(b) = sc.number() else { break };
                    y = oy + b;
                    cur.get_or_insert_with(|| SubPath { pts: vec![(sx, sy)], closed: false }).pts.push((x, y));
                }
                b'C' => {
                    let mut v = [0.0_f64; 6];
                    let mut ok = true;
                    for k in 0..6 {
                        match sc.number() {
                            Some(n) => v[k] = n,
                            None => ok = false,
                        }
                    }
                    if !ok {
                        break;
                    }
                    let p0 = (x, y);
                    let (p1, p2, p3) = ((ox + v[0], oy + v[1]), (ox + v[2], oy + v[3]), (ox + v[4], oy + v[5]));
                    let s = cur.get_or_insert_with(|| SubPath { pts: vec![(sx, sy)], closed: false });
                    cubic(&mut s.pts, p0, p1, p2, p3);
                    x = p3.0;
                    y = p3.1;
                }
                b'A' => {
                    let (Some(rx), Some(ry), Some(rot)) = (sc.number(), sc.number(), sc.number()) else { break };
                    let (Some(fa), Some(fs)) = (sc.flag(), sc.flag()) else { break };
                    let (Some(a), Some(b)) = (sc.number(), sc.number()) else { break };
                    let p1 = (x, y);
                    let p2 = (ox + a, oy + b);
                    let s = cur.get_or_insert_with(|| SubPath { pts: vec![(sx, sy)], closed: false });
                    arc(&mut s.pts, p1, rx, ry, rot, fa, fs, p2);
                    x = p2.0;
                    y = p2.1;
                }
                _ => break,
            }
        }
        if let Some(s) = cur.take() {
            subs.push(s);
        }
        Icon { subs }
    }

    /// (min x, min y, max x, max y) of every point, or None when empty.
    pub fn bounds(&self) -> Option<(f64, f64, f64, f64)> {
        let mut it = self.subs.iter().flat_map(|s| s.pts.iter());
        let first = it.next()?;
        let mut b = (first.0, first.1, first.0, first.1);
        for p in it {
            b.0 = b.0.min(p.0);
            b.1 = b.1.min(p.1);
            b.2 = b.2.max(p.0);
            b.3 = b.3.max(p.1);
        }
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_arc_bounds() {
        let i = Icon::parse(ICO_HOME_DOT);
        assert_eq!(i.subs.len(), 1);
        assert!(i.subs[0].closed);
        let (x0, y0, x1, y1) = i.bounds().unwrap();
        assert!((x0 - 8.6).abs() < 0.01 && (x1 - 15.4).abs() < 0.01, "{x0} {x1}");
        assert!((y0 - 8.6).abs() < 0.01 && (y1 - 15.4).abs() < 0.01, "{y0} {y1}");
    }

    #[test]
    fn lines_and_h_v() {
        let i = Icon::parse("M1 2 H5 V6 L9 9 Z");
        assert_eq!(i.subs.len(), 1);
        assert_eq!(i.subs[0].pts, vec![(1.0, 2.0), (5.0, 2.0), (5.0, 6.0), (9.0, 9.0)]);
        assert!(i.subs[0].closed);
    }

    #[test]
    fn several_subpaths_and_relative() {
        let i = Icon::parse(ICO_KBD);
        assert!(i.subs.len() >= 10);
        let j = Icon::parse("m1 1 l2 0 0 3");
        assert_eq!(j.subs[0].pts, vec![(1.0, 1.0), (3.0, 1.0), (3.0, 4.0)]);
    }

    #[test]
    fn cubic_ends_at_target() {
        let i = Icon::parse("M0 0 C1 1 2 1 3 0");
        let last = *i.subs[0].pts.last().unwrap();
        assert!((last.0 - 3.0).abs() < 1e-9 && last.1.abs() < 1e-9);
    }

    #[test]
    fn every_icon_parses() {
        for d in [FAN, LEAF, SCALE, BOLT, ICO_HOME_RING, ICO_HOME_DOT, ICO_UPDATE, ICO_FANS, ICO_BENCH, ICO_BENCH_DOT, ICO_KBD] {
            let i = Icon::parse(d);
            let (x0, y0, x1, y1) = i.bounds().unwrap();
            assert!(x0 >= -0.5 && y0 >= -0.5 && x1 <= 24.5 && y1 <= 24.5, "{d}: {x0} {y0} {x1} {y1}");
        }
    }
}
