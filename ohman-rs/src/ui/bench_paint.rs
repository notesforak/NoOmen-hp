// SPDX-License-Identifier: GPL-3.0-or-later
// BenchUi.cs "small pieces" (lines 1-300), drawn with egui (item 8b): SeriesChart, MiniTile, RecentBars, StepSeg, ActionButton. What a
// piece shows is set by the caller each frame (immediate mode); nothing here knows about the engine. Only built with `--features gui`.
//
// PORT-NOTE: WPF's `Stretch.Uniform` fitted the glyph's own bounds into 12x12 and centred it; `fit_icon` does the same. The pen of a
// glyph stays 2.2 px whatever the scale, as in WPF. Dashed lines are egui's `Shape::dashed_line` (3/4 and 2/3 like the C# DashStyles).
// The rounded dashed outline of an empty RecentBars slot is drawn as four dashed edges (no dashed rounded rect in egui).

use crate::lighting::Rgb;
use crate::ui::bench_ink as ink;
use crate::ui::controls_paint::{icon_stroke, tracked};
use crate::ui::icons::Icon;
use crate::ui::skin::{c32, c32a, sans_semibold};
use crate::ui::theme;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontFamily, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, UiBuilder};
use eframe::egui::text::{LayoutJob, TextFormat};

// ---------------------------------------------------------------- SeriesChart
/// A line with its area under it, gaps where a value is missing; optional dashed reference line and dashed markers around a pause.
pub struct SeriesChart {
    pub values: Vec<f64>,
    /// The x axis is this many values wide; a live run fills it as it goes.
    pub slots: usize,
    pub ref_line: f64,
    pub color: Rgb,
    pub lo: f64,
    pub hi: f64,
    pub min_span: f64,
    /// Value indexes to draw a dashed pause marker before.
    pub marks: Vec<usize>,
}

impl SeriesChart {
    pub const HEIGHT: f32 = 74.0;

    pub fn new(color: Rgb) -> SeriesChart {
        SeriesChart { values: Vec::new(), slots: 100, ref_line: f64::NAN, color, lo: f64::NAN, hi: f64::NAN, min_span: 10.0, marks: Vec::new() }
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        let w = ui.available_width().max(1.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, Self::HEIGHT), Sense::hover());
        let n = self.values.len();
        if n < 2 {
            return;
        }
        let (mut lo, mut hi) = (self.lo, self.hi);
        if lo.is_nan() || hi.is_nan() {
            lo = f64::MAX;
            hi = f64::MIN;
            for v in &self.values {
                if !v.is_nan() {
                    lo = lo.min(*v);
                    hi = hi.max(*v);
                }
            }
            if !self.ref_line.is_nan() {
                lo = lo.min(self.ref_line);
                hi = hi.max(self.ref_line);
            }
            if lo > hi {
                return;
            }
            let span = self.min_span.max(hi - lo);
            let mid = (hi + lo) / 2.0;
            lo = mid - span * 0.62;
            hi = mid + span * 0.55;
        }
        let slots = self.slots.max(n);
        let h = rect.height() as f64;
        let x = |i: usize| rect.min.x + (i as f64 / (slots - 1) as f64 * w as f64) as f32;
        let y = |v: f64| rect.min.y + (4.0 + (1.0 - (v - lo) / (hi - lo)) * (h - 6.0)) as f32;
        let p = ui.painter_at(rect);
        let stroke = Stroke::new(1.4, c32(self.color));
        let fill = c32a(self.color, 31); // opacity 0.12
        let mut start: Option<usize> = None;
        for i in 0..=n {
            let ok = i < n && !self.values[i].is_nan() && !self.marks.contains(&i);
            if ok && start.is_none() {
                start = Some(i);
                continue;
            }
            if ok {
                continue;
            }
            if let Some(s) = start {
                let end = i - 1;
                if end > s {
                    let pts: Vec<Pos2> = (s..=end).map(|k| pos2(x(k), y(self.values[k]))).collect();
                    let mut mesh = Mesh::default();
                    for k in 0..pts.len() - 1 {
                        let (a, b) = (pts[k], pts[k + 1]);
                        let base = mesh.vertices.len() as u32;
                        mesh.colored_vertex(a, fill);
                        mesh.colored_vertex(b, fill);
                        mesh.colored_vertex(pos2(b.x, rect.max.y), fill);
                        mesh.colored_vertex(pos2(a.x, rect.max.y), fill);
                        mesh.add_triangle(base, base + 1, base + 2);
                        mesh.add_triangle(base, base + 2, base + 3);
                    }
                    p.add(Shape::mesh(mesh));
                    p.add(Shape::line(pts, stroke));
                }
                start = if i < n && !self.values[i].is_nan() { Some(i) } else { None };
            }
        }
        if !self.ref_line.is_nan() && self.ref_line > lo && self.ref_line < hi {
            let yy = y(self.ref_line).round() + 0.5;
            p.extend(Shape::dashed_line(&[pos2(rect.min.x, yy), pos2(rect.max.x, yy)], Stroke::new(1.0, c32(ink::REF)), 3.0, 4.0));
        }
        for m in &self.marks {
            let xx = x(*m).round() + 0.5;
            p.extend(Shape::dashed_line(&[pos2(xx, rect.min.y + 4.0), pos2(xx, rect.max.y)], Stroke::new(1.0, c32(ink::WARN_TEXT)), 2.0, 3.0));
        }
    }
}

// ---------------------------------------------------------------- MiniTile
/// One of the four sensors in the strip under the graph: a tracked label, the value, a thin bar. What the big tiles said underneath
/// (peak, watts, clock) is the tooltip.
pub struct MiniTile {
    pub label: &'static str,
    pub value: String,
    pub unit: String,
    pub f1: f64,
    pub k1: Rgb,
    pub f2: f64,
    pub k2: Rgb,
    pub caption: String,
}

impl MiniTile {
    pub const HEIGHT: f32 = 76.0;

    pub fn new(label: &'static str) -> MiniTile {
        MiniTile { label, value: "--".into(), unit: String::new(), f1: 0.0, k1: ink::DOT, f2: 0.0, k2: ink::DOT, caption: String::new() }
    }

    pub fn set(&mut self, value: &str, unit: &str, f1: f64, k1: Rgb, f2: f64, k2: Rgb, caption: &str) {
        self.value = value.to_string();
        self.unit = unit.to_string();
        self.f1 = if f1.is_nan() { 0.0 } else { f1.clamp(0.0, 1.0) };
        self.f2 = if f2.is_nan() { 0.0 } else { f2.clamp(0.0, 1.0 - self.f1) };
        self.k1 = k1;
        self.k2 = k2;
        self.caption = caption.to_string();
    }

    pub fn show(&self, ui: &mut egui::Ui, w: f32) {
        let (rect, resp) = ui.allocate_exact_size(vec2(w, Self::HEIGHT), Sense::hover());
        let inner = Rect::from_min_max(pos2(rect.min.x, rect.min.y + 10.0), pos2(rect.max.x - 10.0, rect.max.y - 12.0));
        let mut c = ui.new_child(UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
        tracked(&mut c, self.label, 9.5, 1.3, theme::SECTION);
        c.add_space(6.0);
        let mut job = LayoutJob::default();
        job.append(&self.value, 0.0, TextFormat { font_id: FontId::new(20.0, sans_semibold()), color: c32(theme::TEXT), ..Default::default() });
        job.append(&self.unit, 0.0, TextFormat { font_id: FontId::new(11.0, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
        c.label(job);
        c.add_space(7.0);
        let bw = c.available_width().max(1.0);
        let (br, _) = c.allocate_exact_size(vec2(bw, 3.0), Sense::hover());
        let p = c.painter();
        p.rect_filled(br, 1.5, c32(ink::LINE_B));
        let w1 = bw * self.f1 as f32;
        let w2 = bw * self.f2 as f32;
        if w1 > 0.0 {
            p.rect_filled(Rect::from_min_size(br.min, vec2(w1, 3.0)), 0.0, c32(self.k1));
        }
        if w2 > 0.0 {
            p.rect_filled(Rect::from_min_size(pos2(br.min.x + w1, br.min.y), vec2(w2, 3.0)), 0.0, c32(self.k2));
        }
        if !self.caption.is_empty() {
            resp.on_hover_text(self.caption.clone());
        }
    }
}

// ---------------------------------------------------------------- RecentBars
/// This run beside the ones before it in the same setup: four slots, oldest on the left, the newest in the mode's colour. Slots with no
/// run yet are drawn empty, so the first run and the tenth look like the same page. `oldest_first`: the last one is this run when
/// `last_is_now`. Only the newest four are drawn.
pub fn recent_bars(ui: &mut egui::Ui, oldest_first: &[f64], last_is_now: bool, mode: Rgb) {
    const SLOTS: usize = 4;
    const W: f32 = 22.0;
    const GAP: f32 = 6.0;
    const TOP: f32 = 14.0;
    const H: f32 = 46.0;
    let (rect, _) = ui.allocate_exact_size(vec2(SLOTS as f32 * W + (SLOTS as f32 - 1.0) * GAP, TOP + H), Sense::hover());
    let skip = oldest_first.len().saturating_sub(SLOTS);
    let vals = &oldest_first[skip..];
    let hi = vals.iter().cloned().filter(|v| !v.is_nan()).fold(0.0f64, f64::max);
    let empty = SLOTS - vals.len();
    let p = ui.painter_at(rect.expand(2.0));
    for i in 0..SLOTS {
        let x = rect.min.x + i as f32 * (W + GAP);
        if i < empty {
            let r = Rect::from_min_size(pos2(x + 0.5, rect.min.y + TOP + H - 30.0 + 0.5), vec2(W - 1.0, 29.0));
            let st = Stroke::new(1.0, c32(ink::DOT));
            for seg in [[r.left_top(), r.right_top()], [r.right_top(), r.right_bottom()], [r.right_bottom(), r.left_bottom()], [r.left_bottom(), r.left_top()]] {
                p.extend(Shape::dashed_line(&seg, st, 3.0, 3.0));
            }
            continue;
        }
        let v = vals[i - empty];
        let is_now = last_is_now && i == SLOTS - 1;
        // from zero, so a 6 fps change looks like one; the number above each bar says it exactly
        let h = if hi > 0.0 && v > 0.0 { (v / hi * H as f64).max(4.0) as f32 } else { 4.0 };
        let col = if is_now { c32(mode) } else { Color32::from_rgb(0x3A, 0x35, 0x31) };
        p.rect_filled(Rect::from_min_size(pos2(x, rect.min.y + TOP + H - h), vec2(W, h)), 3.0, col);
        let tc = if is_now { Color32::from_rgb(0xED, 0xEA, 0xE8) } else { Color32::from_rgb(0xA8, 0xA3, 0xA0) };
        p.text(pos2((x + W / 2.0).round(), (rect.min.y + TOP + H - h - 3.0).round()), Align2::CENTER_BOTTOM, ink::f0(v), FontId::new(9.5, FontFamily::Monospace), tc);
    }
}

// ---------------------------------------------------------------- StepSeg
/// One segment of the step strip: a thin progress line, then label and value on one line. The first two cycle through their choices on
/// a click while nothing is running.
pub struct StepSegSpec<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub pct: f64,
    /// "" plain, "on" the step in progress, "dim" done or not yet, "warn" paused
    pub tone: &'a str,
    pub click: bool,
    pub accent: Rgb,
}

/// True when clicked (and `click` is on).
pub fn step_seg(ui: &mut egui::Ui, w: f32, s: &StepSegSpec) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), if s.click { Sense::click() } else { Sense::hover() });
    let p = ui.painter_at(rect);
    let track = Rect::from_min_size(rect.min, vec2(w, 3.0));
    p.rect_filled(track, 1.5, c32(ink::LINE_B));
    let pct = if s.pct.is_nan() { 0.0 } else { s.pct.clamp(0.0, 1.0) };
    let fill = if s.tone == "warn" { ink::WARN } else { s.accent };
    if pct > 0.0 {
        p.rect_filled(Rect::from_min_size(rect.min, vec2(w * pct as f32, 3.0)), 1.5, c32(fill));
    }
    let hov = s.click && resp.hovered();
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let vcol = if hov {
        s.accent
    } else if s.tone == "warn" {
        ink::WARN_TEXT
    } else if s.tone == "dim" {
        theme::DESC
    } else {
        theme::TEXT
    };
    let font = FontId::new(12.5, FontFamily::Proportional);
    let lg = ui.painter().layout_no_wrap(s.label.to_string(), font.clone(), c32(theme::DESC));
    let vg = ui.painter().layout_no_wrap(s.value.to_string(), font, c32(vcol));
    let ty = rect.min.y + 9.0;
    p.galley(pos2(rect.min.x, ty), lg.clone(), Color32::PLACEHOLDER);
    let vx = rect.min.x + lg.size().x + 5.0;
    let (vw, vh) = (vg.size().x, vg.size().y);
    p.galley(pos2(vx, ty), vg, Color32::PLACEHOLDER);
    if s.click && !s.value.is_empty() {
        // the dotted underline that says "this changes when clicked"
        let mut dx = vx;
        while dx < vx + vw {
            p.rect_filled(Rect::from_min_size(pos2(dx, ty + vh + 1.0), vec2(1.0, 1.0)), 0.0, c32(theme::FOOT));
            dx += 3.0;
        }
    }
    if s.click {
        resp.clone().on_hover_text("Click to change");
    }
    s.click && resp.clicked()
}

// ---------------------------------------------------------------- ActionButton
pub struct ActionSpec<'a> {
    pub text: &'a str,
    pub hint: &'a str,
    /// SVG path data in the 24 box (BenchPage's Ico* strings).
    pub glyph: Option<&'a str>,
    pub filled: bool,
    pub glyph_color: Rgb,
    pub primary: bool,
    pub accent: Rgb,
    pub enabled: bool,
    /// The narrow button holds one thing (a count, Run again) and holds it in the middle.
    pub centered: bool,
    /// The hint in the warning colour (ActionButton.Warn).
    pub warn_hint: bool,
}

/// Fit the icon's own bounds into a `size` square, centred (WPF Stretch.Uniform): (origin, scale).
fn fit_icon(icon: &Icon, boxr: Rect) -> (Pos2, f32) {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for s in &icon.subs {
        for q in &s.pts {
            x0 = x0.min(q.0);
            y0 = y0.min(q.1);
            x1 = x1.max(q.0);
            y1 = y1.max(q.1);
        }
    }
    if x0 > x1 {
        return (boxr.min, 1.0);
    }
    let (w, h) = ((x1 - x0).max(0.001), (y1 - y0).max(0.001));
    let sc = (boxr.width() as f64 / w).min(boxr.height() as f64 / h);
    let ox = boxr.min.x as f64 + (boxr.width() as f64 - w * sc) / 2.0 - x0 * sc;
    let oy = boxr.min.y as f64 + (boxr.height() as f64 - h * sc) / 2.0 - y0 * sc;
    (pos2(ox as f32, oy as f32), sc as f32)
}

/// The 40 px action button: a glyph and a word on the left, a quiet hint on the right. True when clicked.
pub fn action_button(ui: &mut egui::Ui, w: f32, s: &ActionSpec) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 40.0), if s.enabled { Sense::click() } else { Sense::hover() });
    let hov = s.enabled && resp.hovered();
    if hov {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let fade = |c: Color32| if s.enabled { c } else { c.gamma_multiply(0.5) };
    let bg = if s.primary {
        c32(s.accent)
    } else if hov {
        Color32::from_rgb(0x28, 0x23, 0x1F)
    } else {
        c32(theme::PILL)
    };
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, fade(bg));
    let white = Color32::WHITE;
    let tcol = if s.primary { white } else { c32(theme::TEXT) };
    let tg = ui.painter().layout_no_wrap(s.text.to_string(), FontId::new(13.5, if s.primary { sans_semibold() } else { FontFamily::Proportional }), fade(tcol));
    let gw = if s.glyph.is_some() { 12.0 + 10.0 } else { 0.0 };
    let content = gw + tg.size().x;
    let mut x = if s.centered { rect.center().x - content / 2.0 } else { rect.min.x + 14.0 };
    let cy = rect.center().y;
    if let Some(path) = s.glyph {
        let icon = Icon::parse(path);
        let (o, sc) = fit_icon(&icon, Rect::from_min_size(pos2(x, cy - 6.0), vec2(12.0, 12.0)));
        let gc = fade(c32(s.glyph_color));
        if s.filled {
            for sub in &icon.subs {
                let pts: Vec<Pos2> = sub.pts.iter().map(|q| pos2(o.x + q.0 as f32 * sc, o.y + q.1 as f32 * sc)).collect();
                if pts.len() >= 3 {
                    p.add(Shape::convex_polygon(pts, gc, Stroke::NONE));
                }
            }
        } else {
            icon_stroke(&p, &icon, o, sc, Stroke::new(2.2, gc));
        }
        x += gw;
    }
    p.galley(pos2(x, cy - tg.size().y / 2.0), tg, Color32::PLACEHOLDER);
    if !s.hint.is_empty() {
        let hc = if s.warn_hint {
            c32(ink::WARN_TEXT)
        } else if s.primary {
            Color32::from_rgba_unmultiplied(255, 255, 255, 0xD9)
        } else {
            c32(theme::STATUS)
        };
        p.text(pos2(rect.max.x - 14.0, cy), Align2::RIGHT_CENTER, s.hint, FontId::new(10.5, FontFamily::Monospace), fade(hc));
    }
    s.enabled && resp.clicked()
}
