// SPDX-License-Identifier: GPL-3.0-or-later
// The share card (item 8b, BenchUi.cs `Card`): one stored run drawn as a 1080-wide picture, three layouts (Summary, Graphs, Square). What was
// measured, on what, and anything that would make the number not mean what it seems to. Never the user's or the PC's name.
// Only built with `--features gui` (ui/card_canvas.rs draws it on the CPU). The layouts themselves are in card_layouts.rs (include!d at the end).
//
// PORT-NOTE: WPF laid the card out from a visual tree; here every block is placed by hand with the same sizes, margins and colours as the C#
// (the numbers in the comments are the C# margins). Text is a hair different from WPF's (no kerning).

use super::bench_ink as ink;
use super::bench_model::{run_graph, RunGraph};
use super::card_canvas::{ascent, fit, line_h, text_w, Canvas, Face};
use crate::bench::BenchRun;
use crate::engine::MODE_NAMES;
use crate::lighting::Rgb;
use crate::ui::theme;

const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}
const BG: Rgb = rgb(0x0F, 0x0D, 0x0B);
const PANEL: Rgb = rgb(0x16, 0x13, 0x11);
const TEXT: Rgb = rgb(0xED, 0xEA, 0xE8);
const SUB: Rgb = rgb(0x96, 0x91, 0x8D);
const DIM: Rgb = rgb(0xA8, 0xA3, 0xA0);
const LINE: Rgb = rgb(0x2C, 0x28, 0x25);

pub const LAYOUTS: [&str; 3] = ["Summary", "Graphs", "Square"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Card.SizeOf
pub fn size_of(layout: usize) -> (u32, u32) {
    if layout == 2 { (1080, 1080) } else { (1080, 1350) }
}

/// Card.Render: layout 0..2, graph 0..7 (the one graph Summary and Square show).
pub fn render(r: &BenchRun, prev: Option<&BenchRun>, layout: usize, graph: usize) -> Option<Canvas> {
    let layout = layout.min(2);
    let graph = graph.min(7);
    let (w, h) = size_of(layout);
    let mut c = Canvas::new(w, h, BG)?;
    match layout {
        0 => summary(&mut c, r, prev, graph),
        1 => graphs(&mut c, r, prev),
        _ => square(&mut c, r, prev, graph),
    }
    Some(c)
}

fn dash_or(v: f64) -> String {
    if v.is_nan() { "\u{2014}".to_string() } else { ink::f0(v) }
}

fn date_long(r: &BenchRun) -> String {
    let l = r.local();
    format!("{} {} {}", l.day, MONTHS[(l.month.clamp(1, 12) - 1) as usize], l.year)
}

/// 12345 -> "12,345" (C# "N0", invariant).
fn n0(n: i32) -> String {
    let s = n.max(0).to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Card.Header: the mode, the game, the setup, chips (or the flags in one line), and the ohman mark at the right. Returns its height.
fn header(c: &mut Canvas, r: &BenchRun, prev: Option<&BenchRun>, x: f32, y: f32, w: f32, game_size: f32, setup_size: f32, chips: bool) -> f32 {
    let acc = theme::mode_color(r.mode_index);
    let mut yy = y;
    let ml = line_h(Face::Sans, 22.0);
    c.diamond(x + 2.0 + 7.0, yy + ml / 2.0, 14.0, 3.0, acc); // 14 px, margin 2 left, 12 gap
    let mode = MODE_NAMES.get(r.mode_index.max(0) as usize).copied().unwrap_or("");
    let t = if chips { format!("{} mode", mode) } else { format!("{} mode \u{b7} {}", mode, date_long(r)) };
    c.text(Face::Sans, 22.0, x + 28.0, yy, &t, SUB, 0.0);
    yy += ml + 8.0;
    let g = fit(Face::Semi, game_size, &r.game, 760.0);
    c.text(Face::Semi, game_size, x, yy, &g, TEXT, 0.0);
    yy += line_h(Face::Semi, game_size);
    let mut setup: Vec<String> = Vec::new();
    if !r.res_long().is_empty() {
        setup.push(r.res_long());
    }
    if r.hz > 0 {
        setup.push(format!("{} Hz", r.hz));
    }
    if !r.settings.is_empty() {
        setup.push(r.settings.clone());
    }
    if !setup.is_empty() {
        yy += 6.0;
        let s = fit(Face::Sans, setup_size, &setup.join(" \u{b7} "), 936.0);
        c.text(Face::Sans, setup_size, x, yy, &s, SUB, 0.0);
        yy += line_h(Face::Sans, setup_size);
    }
    if chips {
        yy += 16.0;
        let ch = line_h(Face::Mono, 19.0) + 14.0;
        let mut items: Vec<(String, Rgb)> = vec![(date_long(r), DIM)];
        if let Some(p) = prev {
            let d = r.avg_fps - p.avg_fps;
            items.push((format!("{} fps vs {}", ink::delta(d), p.day()), ink::delta_color(d)));
        }
        for f in r.flags() {
            items.push((f, ink::WARN_TEXT));
        }
        let (mut cx, mut cy) = (x, yy);
        for (s, col) in items {
            let cw = text_w(Face::Mono, 19.0, &s, 0.0) + 28.0;
            if cx > x && cx + cw + 12.0 > x + w {
                cx = x;
                cy += ch + 8.0;
            }
            c.rrect(cx, cy, cw, ch, 8.0, PANEL, 255);
            c.text(Face::Mono, 19.0, cx + 14.0, cy + 7.0, &s, col, 0.0);
            cx += cw + 12.0;
        }
        yy = cy + ch + 8.0;
    } else if !r.flags().is_empty() {
        yy += 10.0;
        let s = fit(Face::Mono, 19.0, &r.flags().join(" \u{b7} "), 936.0);
        c.text(Face::Mono, 19.0, x, yy, &s, ink::WARN_TEXT, 0.0);
        yy += line_h(Face::Mono, 19.0);
    }
    // the mark, top right (margin top 4)
    let tw = text_w(Face::Semi, 30.0, "noomen", 0.0);
    let total = 2.0 + 18.0 + 12.0 + tw;
    let mx = x + w - total;
    let mh = line_h(Face::Semi, 30.0);
    c.diamond(mx + 2.0 + 9.0, y + 4.0 + mh / 2.0, 18.0, 3.0, acc);
    c.text(Face::Semi, 30.0, mx + 32.0, y + 4.0, "noomen", TEXT, 0.0);
    yy - y
}

/// Card.Footer height.
fn footer_h() -> f32 {
    1.5 + 24.0 + line_h(Face::Mono, 17.0) + 8.0 + line_h(Face::Mono, 17.0)
}

/// Card.Footer: a rule, what it ran on, the app and the site. Its bottom edge is at `bottom`.
fn footer(c: &mut Canvas, r: &BenchRun, x: f32, bottom: f32, w: f32, span: bool) {
    let top = bottom - footer_h();
    c.line(x, top + 0.75, x + w, top + 0.75, 1.5, LINE, 255, None);
    let lh = line_h(Face::Mono, 17.0);
    let m1: Vec<&str> = [r.model.as_str(), r.gpu.as_str(), r.cpu.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    let mut m2: Vec<String> = vec![if r.on_ac { "AC".to_string() } else { "battery".to_string() }];
    if span {
        m2.push(format!("{} measured", ink::clock(r.measured_sec)));
    }
    if !r.gpu_driver.is_empty() {
        m2.push(format!("driver {}", r.gpu_driver));
    }
    m2.push(format!("{} frames", n0(r.frames)));
    m2.push(format!("NoOmen {}", r.app));
    let a1 = fit(Face::Mono, 17.0, &m1.join(" \u{b7} "), 700.0);
    let a2 = fit(Face::Mono, 17.0, &m2.join(" \u{b7} "), 700.0);
    let y1 = top + 1.5 + 24.0;
    c.text(Face::Mono, 17.0, x, y1, &a1, SUB, 0.0);
    c.text(Face::Mono, 17.0, x, y1 + lh + 8.0, &a2, SUB, 0.0);
    c.text_right(Face::Mono, 17.0, x + w, bottom - lh, "NoOmen on GitHub", SUB);
}

/// A value and its smaller unit on one baseline; returns the width. `draw` false only measures.
fn value_unit(c: &mut Canvas, draw: bool, x: f32, top: f32, v: &str, vsize: f32, unit: &str, usize_: f32, vcol: Rgb) -> f32 {
    let vw = text_w(Face::Semi, vsize, v, 0.0);
    let uw = text_w(Face::Sans, usize_, unit, 0.0);
    if draw {
        c.text(Face::Semi, vsize, x, top, v, vcol, 0.0);
        let base = top + ascent(Face::Semi, vsize);
        c.text(Face::Sans, usize_, x + vw, base - ascent(Face::Sans, usize_), unit, SUB, 0.0);
    }
    vw + uw
}

/// Card.Big: a large number with its tracked caps label under it, bottom-aligned on `row_bottom`. Returns the width it takes, margin included.
fn big_h(size: f32) -> f32 {
    let lab = if size > 150.0 { 18.0 } else { 16.0 };
    0.84 * size + 14.0 + line_h(Face::Sans, lab)
}
fn big(c: &mut Canvas, x: f32, row_bottom: f32, v: &str, size: f32, col: Rgb, label: &str) -> f32 {
    let lab = if size > 150.0 { 18.0 } else { 16.0 };
    let y0 = row_bottom - big_h(size);
    c.text(Face::Semi, size, x, y0 - 0.26 * size, v, col, 0.0);
    c.text(Face::Sans, lab, x + 4.0, y0 + 0.84 * size + 14.0, label, SUB, 3.0);
    let w = text_w(Face::Semi, size, v, 0.0).max(4.0 + text_w(Face::Sans, lab, label, 3.0));
    w + if size > 150.0 { 56.0 } else { 44.0 }
}

/// Card.Pair: a number with its unit, and what it is under it. Height 46 line + 4 + 20 line + 30 margin.
fn pair_h() -> f32 {
    line_h(Face::Semi, 46.0) + 4.0 + line_h(Face::Sans, 20.0) + 30.0
}
fn pair(c: &mut Canvas, x: f32, y: f32, v: &str, unit: &str, extra: &str, label: &str) {
    let us = if unit.starts_with('\u{b0}') { 30.0 } else { 24.0 };
    value_unit(c, true, x, y, v, 46.0, unit, us, TEXT);
    let t = if extra.is_empty() { label.to_string() } else { format!("{} \u{b7} {}", label, extra) };
    c.text(Face::Sans, 20.0, x, y + line_h(Face::Semi, 46.0) + 4.0, &t, SUB, 0.0);
}

fn nice(x: f64) -> f64 {
    let p = 10f64.powf(x.log10().floor());
    let m = x / p;
    (if m <= 1.0 { 1.0 } else if m <= 2.0 { 2.0 } else if m <= 2.5 { 2.5 } else if m <= 5.0 { 5.0 } else { 10.0 }) * p
}

/// Card.CardChart: a graph second by second, its area, a dashed reference (the 1% low, or the peak), and three round grid lines with their
/// values on the right when there is room for them. (x, y, w, h) is the chart's own box.
fn chart(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, g: &RunGraph, labels: bool) {
    let pw = (w - if labels { 56.0 } else { 0.0 }) as f64;
    let ph = (h - 4.0) as f64;
    if pw <= 10.0 || ph <= 10.0 {
        return;
    }
    let v = &g.values;
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for &q in v {
        if !q.is_nan() {
            lo = lo.min(q);
            hi = hi.max(q);
        }
    }
    if !g.ref_line.is_nan() {
        lo = lo.min(g.ref_line);
        hi = hi.max(g.ref_line);
    }
    if lo > hi {
        return;
    }
    let span = g.min_span.max(hi - lo);
    let mut step = nice(span / 2.0);
    let mut g0 = (lo / step).floor() * step;
    let mut g2 = g0 + 3.0 * step;
    while g2 < hi {
        step = nice(step * 1.5);
        g0 = (lo / step).floor() * step;
        g2 = g0 + 3.0 * step;
    }
    let top_pad = if labels { 20.0 } else { 8.0 };
    let mut yf: Box<dyn Fn(f64) -> f64> = Box::new(move |val| ph - (val - g0) / (g2 - g0) * (ph - top_pad));
    if !labels {
        let pad = g.min_span.max(hi - lo) * 0.12;
        let mid = (lo + hi) / 2.0;
        let half = g.min_span.max(hi - lo) / 2.0 + pad;
        let (a, b) = (mid - half, mid + half);
        yf = Box::new(move |val| ph - (val - a) / (b - a) * ph);
        c.line(x, y + ph as f32 + 0.5, x + pw as f32, y + ph as f32 + 0.5, 1.5, LINE, 255, None);
    }
    if labels {
        let lh = line_h(Face::Mono, 17.0);
        for i in 0..=3 {
            let gv = g0 + i as f64 * step;
            let gy = yf(gv).round() as f32 + 0.5;
            c.line(x, y + gy, x + pw as f32, y + gy, 1.5, LINE, 255, None);
            if i == 0 {
                continue;
            }
            let s = if step < 1.0 { format!("{:.1}", gv) } else { format!("{:.0}", gv) };
            c.text(Face::Mono, 17.0, x + pw as f32 + 12.0, y + gy - lh / 2.0, &s, SUB, 0.0);
        }
    }
    let n = v.len();
    if n >= 2 {
        let pts: Vec<(f32, f32)> = v.iter().enumerate().filter(|(_, q)| !q.is_nan()).map(|(i, q)| (x + (i as f64 / (n - 1) as f64 * pw) as f32, y + yf(*q) as f32)).collect();
        if pts.len() >= 2 {
            let base = y + ph as f32;
            let mut area: Vec<(f32, f32)> = Vec::with_capacity(pts.len() + 2);
            area.push((pts[0].0, base));
            area.extend(pts.iter().cloned());
            area.push((pts[pts.len() - 1].0, base));
            c.fill_poly(&area, g.color, 31); // 12 %
            c.polyline(&pts, if labels { 2.2 } else { 2.0 }, g.color);
        }
    }
    if !g.ref_line.is_nan() {
        let gy = y + yf(g.ref_line).round() as f32 + 0.5;
        c.line(x, gy, x + pw as f32, gy, 2.0, SUB, 255, Some((7.0, 7.0)));
    }
}

/// Card.ChartPanel: the rounded panel with its title line, the legend (or the average), and the chart. `h` = the panel's height.
fn chart_panel(c: &mut Canvas, r: &BenchRun, g: &RunGraph, x: f32, y: f32, w: f32, h: f32) {
    c.rrect(x, y, w, h, 20.0, PANEL, 255);
    let (px, py) = (x + 32.0, y + 26.0);
    let over = format!("{} over {} measured{}", g.name, ink::clock(r.measured_sec), if r.warm_sec >= 1.0 { format!(", after {} warm-up", ink::clock(r.warm_sec)) } else { String::new() });
    let th = line_h(Face::Sans, 22.0);
    c.text(Face::Sans, 22.0, px, py, &over, TEXT, 0.0);
    let right = x + w - 32.0;
    let cy = py + th / 2.0;
    if g.name == "FPS" {
        let (w1, w2) = (text_w(Face::Sans, 18.0, "FPS", 0.0), text_w(Face::Sans, 18.0, "1% low", 0.0));
        let lh = line_h(Face::Sans, 18.0);
        let x0 = right - (28.0 + w1 + 50.0 + w2);
        c.rrect(x0, cy - 1.5, 20.0, 3.0, 0.0, g.color, 255);
        c.text(Face::Sans, 18.0, x0 + 28.0, cy - lh / 2.0, "FPS", SUB, 0.0);
        let dx = x0 + 28.0 + w1 + 22.0;
        c.line(dx, cy, dx + 20.0, cy, 3.0, SUB, 255, Some((3.6, 3.6)));
        c.text(Face::Sans, 18.0, x0 + 28.0 + w1 + 50.0, cy - lh / 2.0, "1% low", SUB, 0.0);
    } else {
        let s = format!("avg {}{}{}", g.big, g.unit.trim(), if g.peak.is_empty() { String::new() } else { format!(" \u{b7} {}", g.peak) });
        c.text_right(Face::Mono, 18.0, right, cy - line_h(Face::Mono, 18.0) / 2.0, &s, SUB);
    }
    let ct = py + th + 16.0;
    let ch = (y + h - 26.0) - ct;
    chart(c, px, ct, w - 64.0, ch, g, true);
}

/// Card.Mini: a small panel with the graph's name, its words and its headline number, and the chart.
fn mini(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, g: &RunGraph, sub: &str, labels: bool) {
    c.rrect(x, y, w, h, 16.0, PANEL, 255);
    let head = line_h(Face::Semi, 30.0); // the headline number sets the row's height
    let cy = y + 12.0 + head / 2.0;
    let l19 = line_h(Face::Sans, 19.0);
    let tw = c.text(Face::Sans, 19.0, x + 22.0, cy - l19 / 2.0, g.name, TEXT, 0.0);
    if !sub.is_empty() {
        let l17 = line_h(Face::Sans, 17.0);
        c.text(Face::Sans, 17.0, x + 22.0 + tw, cy - l17 / 2.0, &format!(" \u{b7} {}", sub), SUB, 0.0);
    }
    let us = if g.unit.starts_with('\u{b0}') { 22.0 } else { 18.0 };
    let total = value_unit(c, false, 0.0, 0.0, &g.big, 30.0, &g.unit, us, TEXT);
    value_unit(c, true, x + w - 22.0 - total, cy - head / 2.0, &g.big, 30.0, &g.unit, us, TEXT);
    let ct = y + 12.0 + head + if labels { 12.0 } else { 6.0 };
    let ch = (y + h - 14.0) - ct;
    chart(c, x + 22.0, ct, w - 44.0, ch, g, labels);
}

include!("card_layouts.rs");
