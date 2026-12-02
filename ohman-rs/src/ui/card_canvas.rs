// SPDX-License-Identifier: GPL-3.0-or-later
// A small CPU canvas for the share card (item 8b, BenchUi.cs `Card`): tiny-skia paths + fontdue glyph bitmaps from the embedded IBM Plex files,
// then PNG. Only built with `--features gui`.
//
// PORT-NOTE: the C# built a WPF visual tree and let WPF lay it out and render it to a bitmap. Here the card is laid out by hand (ui/card.rs) with
// the same sizes, margins and colours, and drawn on this canvas. Text has no kerning (fontdue reads only the legacy kern table), a hair wider or
// narrower than WPF on some pairs; line height is ascent - descent + gap like WPF's FontFamily.LineSpacing.
// API checked on docs.rs: tiny-skia 0.11.4 (Pixmap::new/fill/fill_path/stroke_path/encode_png, PathBuilder, Stroke, StrokeDash), fontdue 0.9
// (Font::from_bytes, rasterize(char, px) -> (Metrics, Vec<u8>), horizontal_line_metrics(px)).

use crate::lighting::Rgb;
use fontdue::{Font, FontSettings};
use std::sync::OnceLock;
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Face {
    Sans,
    Semi,
    Mono,
}

struct Fonts {
    sans: Font,
    semi: Font,
    mono: Font,
}

fn fonts() -> &'static Fonts {
    static F: OnceLock<Fonts> = OnceLock::new();
    F.get_or_init(|| {
        let load = |b: &'static [u8]| Font::from_bytes(b, FontSettings::default()).expect("embedded font");
        Fonts {
            sans: load(include_bytes!("../../fonts/IBMPlexSans-Regular.ttf")),
            semi: load(include_bytes!("../../fonts/IBMPlexSans-SemiBold.ttf")),
            mono: load(include_bytes!("../../fonts/IBMPlexMono-Regular.ttf")),
        }
    })
}

fn font(face: Face) -> &'static Font {
    let f = fonts();
    match face {
        Face::Sans => &f.sans,
        Face::Semi => &f.semi,
        Face::Mono => &f.mono,
    }
}

/// Height of one line of text: ascent - descent + line gap (WPF's line spacing).
pub fn line_h(face: Face, size: f32) -> f32 {
    font(face).horizontal_line_metrics(size).map(|m| m.new_line_size).unwrap_or(size * 1.3)
}

/// Distance from the top of the line box to the baseline.
pub fn ascent(face: Face, size: f32) -> f32 {
    font(face).horizontal_line_metrics(size).map(|m| m.ascent).unwrap_or(size)
}

/// Advance width of a string, plus `tracking` after every character.
pub fn text_w(face: Face, size: f32, s: &str, tracking: f32) -> f32 {
    let f = font(face);
    s.chars().map(|c| f.metrics(c, size).advance_width + tracking).sum()
}

/// `s` cut with an ellipsis so it fits `max` wide (WPF TextTrimming.CharacterEllipsis).
pub fn fit(face: Face, size: f32, s: &str, max: f32) -> String {
    if text_w(face, size, s, 0.0) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut n = chars.len();
    while n > 0 {
        let t: String = chars[..n].iter().collect::<String>() + "\u{2026}";
        if text_w(face, size, &t, 0.0) <= max {
            return t;
        }
        n -= 1;
    }
    "\u{2026}".to_string()
}

fn paint(c: Rgb, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.r, c.g, c.b, a);
    p.anti_alias = true;
    p
}

fn rot45(cx: f32, cy: f32, x: f32, y: f32) -> (f32, f32) {
    let (dx, dy) = (x - cx, y - cy);
    let k = std::f32::consts::FRAC_1_SQRT_2;
    (cx + dx * k - dy * k, cy + dx * k + dy * k)
}

/// A rounded rectangle as a path; `rot` turns it 45 degrees about its centre (the card's diamond mark).
fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32, rot: bool) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.552_284_75 * r;
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let m = |px: f32, py: f32| if rot { rot45(cx, cy, px, py) } else { (px, py) };
    let mut pb = PathBuilder::new();
    let p = m(x + r, y);
    pb.move_to(p.0, p.1);
    let p = m(x + w - r, y);
    pb.line_to(p.0, p.1);
    let (a, b, c) = (m(x + w - r + k, y), m(x + w, y + r - k), m(x + w, y + r));
    pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
    let p = m(x + w, y + h - r);
    pb.line_to(p.0, p.1);
    let (a, b, c) = (m(x + w, y + h - r + k), m(x + w - r + k, y + h), m(x + w - r, y + h));
    pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
    let p = m(x + r, y + h);
    pb.line_to(p.0, p.1);
    let (a, b, c) = (m(x + r - k, y + h), m(x, y + h - r + k), m(x, y + h - r));
    pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
    let p = m(x, y + r);
    pb.line_to(p.0, p.1);
    let (a, b, c) = (m(x, y + r - k), m(x + r - k, y), m(x + r, y));
    pb.cubic_to(a.0, a.1, b.0, b.1, c.0, c.1);
    pb.close();
    pb.finish()
}

pub struct Canvas {
    pub pm: Pixmap,
}

impl Canvas {
    pub fn new(w: u32, h: u32, bg: Rgb) -> Option<Canvas> {
        let mut pm = Pixmap::new(w, h)?;
        pm.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 255));
        Some(Canvas { pm })
    }

    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: u8) {
        if let Some(p) = rrect_path(x, y, w, h, r, false) {
            self.pm.fill_path(&p, &paint(c, a), FillRule::Winding, Transform::identity(), None);
        }
    }

    /// A rounded square of side `side`, turned 45 degrees, centred on (cx, cy).
    pub fn diamond(&mut self, cx: f32, cy: f32, side: f32, r: f32, c: Rgb) {
        if let Some(p) = rrect_path(cx - side / 2.0, cy - side / 2.0, side, side, r, true) {
            self.pm.fill_path(&p, &paint(c, 255), FillRule::Winding, Transform::identity(), None);
        }
    }

    /// A straight line; `dash` = (on, off) in pixels.
    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, c: Rgb, a: u8, dash: Option<(f32, f32)>) {
        let mut pb = PathBuilder::new();
        pb.move_to(x1, y1);
        pb.line_to(x2, y2);
        if let Some(p) = pb.finish() {
            let mut st = Stroke { width, ..Default::default() };
            if let Some((on, off)) = dash {
                st.dash = StrokeDash::new(vec![on, off], 0.0);
            }
            self.pm.stroke_path(&p, &paint(c, a), &st, Transform::identity(), None);
        }
    }

    /// An open line through the points, round joins.
    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, c: Rgb) {
        if pts.len() < 2 {
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        if let Some(p) = pb.finish() {
            let st = Stroke { width, line_join: tiny_skia::LineJoin::Round, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
            self.pm.stroke_path(&p, &paint(c, 255), &st, Transform::identity(), None);
        }
    }

    /// A closed filled shape through the points.
    pub fn fill_poly(&mut self, pts: &[(f32, f32)], c: Rgb, a: u8) {
        if pts.len() < 3 {
            return;
        }
        let mut pb = PathBuilder::new();
        pb.move_to(pts[0].0, pts[0].1);
        for p in &pts[1..] {
            pb.line_to(p.0, p.1);
        }
        pb.close();
        if let Some(p) = pb.finish() {
            self.pm.fill_path(&p, &paint(c, a), FillRule::Winding, Transform::identity(), None);
        }
    }

    /// Text with its line box starting at `top`; returns the advance width. `tracking` is added after every character.
    pub fn text(&mut self, face: Face, size: f32, x: f32, top: f32, s: &str, c: Rgb, tracking: f32) -> f32 {
        let f = font(face);
        let asc = f.horizontal_line_metrics(size).map(|m| m.ascent).unwrap_or(size);
        let base = top + asc;
        let mut pen = x;
        let (w, h) = (self.pm.width() as i32, self.pm.height() as i32);
        let data = self.pm.data_mut();
        for ch in s.chars() {
            let (m, bm) = f.rasterize(ch, size);
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (base - m.ymin as f32 - m.height as f32).round() as i32;
            for row in 0..m.height {
                let py = gy + row as i32;
                if py < 0 || py >= h {
                    continue;
                }
                for col in 0..m.width {
                    let px = gx + col as i32;
                    if px < 0 || px >= w {
                        continue;
                    }
                    let al = bm[row * m.width + col] as u32;
                    if al == 0 {
                        continue;
                    }
                    let i = ((py * w + px) * 4) as usize;
                    for (k, sc) in [c.r, c.g, c.b].iter().enumerate() {
                        let d = data[i + k] as u32;
                        data[i + k] = ((*sc as u32 * al + d * (255 - al) + 127) / 255) as u8;
                    }
                }
            }
            pen += m.advance_width + tracking;
        }
        pen - x
    }

    /// Text whose right edge is at `right`.
    pub fn text_right(&mut self, face: Face, size: f32, right: f32, top: f32, s: &str, c: Rgb) {
        let w = text_w(face, size, s, 0.0);
        self.text(face, size, right - w, top, s, c, 0.0);
    }

    pub fn png(&self) -> Result<Vec<u8>, String> {
        self.pm.encode_png().map_err(|e| e.to_string())
    }
}
