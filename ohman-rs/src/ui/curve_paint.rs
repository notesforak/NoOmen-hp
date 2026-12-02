// SPDX-License-Identifier: GPL-3.0-or-later
// The egui side of the fan curve graph (item 7b): painting (Curve.cs OnRender) and the pointer events (OnMouse*). The rules
// (geometry, hit test, drag, legal levels, live label, pulse) are in ui/curve.rs; this file only draws and feeds the pointer in.
// Only built with `--features gui`.
//
// PORT-NOTE: WPF captured the mouse for a drag; here a drag lives while the primary button is down anywhere, and ends the first frame
// it is not (that covers the lost-capture case of OnLostMouseCapture too). The fill under the curve is a Mesh of vertical strips
// (a concave polygon cannot be a convex_polygon, and strips have no anti-aliasing seams). Dashed lines are drawn by hand.

use crate::lighting::Rgb;
use crate::ui::curve::{CurveModel, AXIS_GAP, LABEL_W, PILL_H, PLOT_H, TOTAL_H};
use crate::ui::skin::{c32, c32a};
use crate::ui::theme;
use eframe::egui::{self, pos2, Color32, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke};

const GRID_H: Rgb = Rgb { r: 0x29, g: 0x26, b: 0x23 };
const GRID_V: Rgb = Rgb { r: 0x21, g: 0x1D, b: 0x1A };
const PILL_BG: Rgb = Rgb { r: 0x31, g: 0x2D, b: 0x2A };
const DOT_RING: Rgb = Rgb { r: 0xFC, g: 0xFA, b: 0xF9 };

/// A dashed straight line: `dash` px drawn, `gap` px skipped (DashStyle counts in multiples of the line width; the C# widths are 1).
fn dashed(p: &Painter, a: Pos2, b: Pos2, dash: f32, gap: f32, stroke: Stroke) {
    let len = (b - a).length();
    if len <= 0.0 {
        return;
    }
    let dir = (b - a) / len;
    let mut at = 0.0_f32;
    while at < len {
        let end = (at + dash).min(len);
        p.line_segment([a + dir * at, a + dir * end], stroke);
        at += dash + gap;
    }
}

fn text_size(p: &Painter, s: &str, size: f32) -> egui::Vec2 {
    p.layout_no_wrap(s.to_owned(), FontId::new(size, FontFamily::Monospace), c32(theme::AXIS)).size()
}

/// Draw the graph at the full available width and handle the pointer. Returns the levels when the `Changed` event of the C# fires
/// (while dragging, and once more on release): the caller debounces the saves like the C# page did.
pub fn show(ui: &mut egui::Ui, m: &mut CurveModel, accent: Rgb) -> Option<[i32; 7]> {
    let w = ui.available_width().max(60.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, TOTAL_H as f32), Sense::drag());
    m.width = rect.width() as f64;
    let o = rect.min;
    let mut changed = false;

    // ---- pointer
    let (down, press, latest, hover, moving, shift, now) = ui.input(|i| {
        (i.pointer.primary_down(), i.pointer.press_origin(), i.pointer.latest_pos(), i.pointer.hover_pos(), i.pointer.is_moving(), i.modifiers.shift, i.time)
    });
    if !m.dragging() && down && resp.is_pointer_button_down_on() {
        if let Some(pp) = press {
            m.press((pp.x - o.x) as f64, (pp.y - o.y) as f64);
        }
    }
    if m.dragging() {
        if !down {
            if m.release() {
                changed = true;
            }
        } else if moving {
            if let Some(lp) = latest {
                if m.drag_to((lp.y - o.y) as f64, shift) {
                    changed = true;
                }
            }
        }
    } else if let (Some(hp), true) = (hover, resp.hovered()) {
        m.hover_at((hp.x - o.x) as f64, (hp.y - o.y) as f64);
    } else {
        m.leave();
    }
    if m.dragging() || (m.hover.is_some() && resp.hovered()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // ---- painting
    let p = ui.painter_at(rect);
    let at = |x: f64, y: f64| pos2(o.x + x as f32, o.y + y as f32);
    let (x0, x1) = (m.x0(), m.x1());
    let base = PILL_H + PLOT_H;
    let n = m.temps.len();

    for pct in [100, 75, 50, 25, 0] {
        let y = m.grid_y(pct);
        p.line_segment([at(x0, y), at(x1, y)], Stroke::new(1.0, c32(GRID_H)));
        let s = pct.to_string();
        let sz = text_size(&p, &s, 10.0);
        let ty = (y - sz.y as f64 / 2.0).max(PILL_H).min(base - sz.y as f64);
        p.text(at(LABEL_W - sz.x as f64, ty), egui::Align2::LEFT_TOP, &s, FontId::new(10.0, FontFamily::Monospace), c32(theme::AXIS));
    }
    for i in 0..n {
        let x = m.grid_x(i);
        p.line_segment([at(x, PILL_H), at(x, base)], Stroke::new(1.0, c32(GRID_V)));
        let s = format!("{}\u{b0}", m.temps[i]);
        let sz = text_size(&p, &s, 10.5);
        let tx = if i == 0 { x0 } else if i == n - 1 { x1 - sz.x as f64 } else { x - sz.x as f64 / 2.0 };
        p.text(at(tx, base + AXIS_GAP), egui::Align2::LEFT_TOP, &s, FontId::new(10.5, FontFamily::Monospace), c32(theme::AXIS));
    }

    // the curve: a flat fill below it (strips), then the line with round joins and caps
    let mut mesh = Mesh::default();
    let fill = c32a(accent, 0x1F);
    for i in 1..n {
        let (xa, ya) = (m.x(m.temps[i - 1] as f64), m.y(m.levels[i - 1] as f64));
        let (xb, yb) = (m.x(m.temps[i] as f64), m.y(m.levels[i] as f64));
        let k = mesh.vertices.len() as u32;
        mesh.colored_vertex(at(xa, ya), fill);
        mesh.colored_vertex(at(xb, yb), fill);
        mesh.colored_vertex(at(xb, base), fill);
        mesh.colored_vertex(at(xa, base), fill);
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k, k + 2, k + 3);
    }
    p.add(Shape::mesh(mesh));
    let line = Stroke::new(2.5, c32(accent));
    for i in 1..n {
        p.line_segment([at(m.x(m.temps[i - 1] as f64), m.y(m.levels[i - 1] as f64)), at(m.x(m.temps[i] as f64), m.y(m.levels[i] as f64))], line);
    }
    for i in 0..n {
        p.circle_filled(at(m.x(m.temps[i] as f64), m.y(m.levels[i] as f64)), 1.25, c32(accent));
    }
    if let Some(y) = m.user_floor_y() {
        dashed(&p, at(x0, y), at(x1, y), 4.0, 3.0, Stroke::new(1.0, c32a(accent, 0x90)));
    }
    if !m.read_only {
        for i in 0..n {
            let r = m.handle_radius(i) as f32;
            p.circle(at(m.x(m.temps[i] as f64), m.y(m.levels[i] as f64)), r, c32(theme::CARD), Stroke::new(2.5, c32(accent)));
        }
    }

    // where the chips are right now: a line down the graph, a dot on the curve, the reading above it
    if let Some((lx, ly, label)) = m.live_spot() {
        dashed(&p, at(lx, PILL_H), at(lx, base), 3.0, 4.0, Stroke::new(1.0, c32(theme::AXIS)));
        if let Some(k) = CurveModel::pulse(now) {
            let a = (0x50 as f64 * (1.0 - k)) as u8;
            p.circle_stroke(at(lx, ly), (5.0 + 9.0 * k) as f32, Stroke::new(1.5, c32a(accent, a)));
        }
        p.circle(at(lx, ly), 4.0, c32(accent), Stroke::new(2.0, c32(DOT_RING)));
        let galley = p.layout_no_wrap(label, FontId::new(10.0, FontFamily::Monospace), c32(theme::TEXT));
        let (gw, gh) = (galley.size().x as f64, galley.size().y as f64);
        let pw = gw + 14.0;
        let px = (lx - pw / 2.0).min(x1 - pw).max(x0);
        p.rect_filled(Rect::from_min_size(at(px, 0.0), egui::vec2(pw as f32, 16.0)), 5.0, c32(PILL_BG));
        p.galley(at(px + 7.0, (16.0 - gh) / 2.0), galley, Color32::PLACEHOLDER);
        // the ring breathes: keep frames coming while the reading shows
        ui.ctx().request_repaint();
    }
    if changed { Some(m.levels) } else { None }
}
