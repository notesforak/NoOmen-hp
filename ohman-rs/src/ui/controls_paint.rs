// SPDX-License-Identifier: GPL-3.0-or-later
// The egui side of the small controls (item 7b): Tracked, StripPicker, ValueLink, Seg and LinkSeg drawn and clicked. What each control
// knows (enabled cells, what a click means, the spring of the pill) is in ui/controls.rs; this file lays them out and feeds the
// pointer in. Only built with `--features gui`.
//
// PORT-NOTE: NavBtn (icons from SVG path data) and the Osd window are not here: the icon paths need a small SVG-path reader
// (ui/icons.rs, with the pages in 7c) and the Osd is a separate always-on-top window made with the tray/flash code (7a).
// ValueLink's popup is an egui Area (foreground) closed by a click outside it or Escape; Seg and LinkSeg call `place` every frame
// with the target cell, which is what the spring needs, and ask for repaints while the pill or underline is still moving.

use crate::lighting::Rgb;
use crate::ui::controls::{LinkSeg, Seg, StripPicker, ValueLink};
use crate::ui::icons::Icon;
use crate::ui::skin::{c32, c32a, mono_medium, sans_medium};
use crate::ui::theme;
use eframe::egui::{self, pos2, vec2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};

const RING: Rgb = Rgb { r: 0xFC, g: 0xFA, b: 0xF9 };
const WHITE: Rgb = Rgb { r: 255, g: 255, b: 255 };

fn dt(ui: &egui::Ui) -> f64 {
    ui.input(|i| i.stable_dt) as f64
}

// ---------------------------------------------------------------- Tracked
/// A letter-spaced label (section titles): each glyph on its own, `tracking` px after each one. Mono medium.
pub fn tracked(ui: &mut egui::Ui, text: &str, size: f32, tracking: f32, color: Rgb) {
    let font = FontId::new(size, mono_medium());
    let galleys: Vec<_> = text.chars().map(|c| ui.painter().layout_no_wrap(c.to_string(), font.clone(), c32(color))).collect();
    let w: f32 = galleys.iter().map(|g| g.size().x + tracking).sum();
    let h: f32 = galleys.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let mut x = rect.min.x;
    for g in galleys {
        let gw = g.size().x;
        ui.painter().galley(pos2(x, rect.min.y), g, Color32::PLACEHOLDER);
        x += gw + tracking;
    }
}

// ---------------------------------------------------------------- StripPicker
/// The colour strip at the full available width. Returns the colour when a cell is clicked or dragged over (`Picked`).
pub fn strip_picker(ui: &mut egui::Ui, s: &StripPicker) -> Option<Rgb> {
    let w = ui.available_width().max(40.0);
    let h = StripPicker::HEIGHT as f32;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    let cw = w / s.cells as f32;
    for i in 0..s.cells {
        let r = Rect::from_min_size(pos2(rect.min.x + i as f32 * cw, rect.min.y), vec2(cw + 0.7, h));
        p.rect_filled(r, 0.0, c32(s.color_at(i)));
    }
    if let Some(sel) = s.nearest() {
        let r = Rect::from_min_size(pos2(rect.min.x + sel as f32 * cw + 1.0, rect.min.y + 1.0), vec2((cw - 2.0).max(1.0), h - 2.0));
        p.rect_stroke(r, 0.0, Stroke::new(2.0, c32(RING)), StrokeKind::Middle);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let pressed = resp.clicked() || resp.drag_started() || (resp.dragged() && resp.drag_delta() != egui::Vec2::ZERO);
    if pressed {
        if let Some(pos) = resp.interact_pointer_pos() {
            return Some(s.pick((pos.x - rect.min.x) as f64, w as f64));
        }
    }
    None
}

// ---------------------------------------------------------------- ValueLink
/// A value inside a sentence. Returns the new index when the user chose another item (`Changed`).
pub fn value_link(ui: &mut egui::Ui, v: &mut ValueLink) -> Option<usize> {
    let font = FontId::new(12.5, FontFamily::Proportional);
    let color = if v.editable { theme::BAL } else { theme::TEXT };
    let galley = ui.painter().layout_no_wrap(v.text().to_owned(), font.clone(), c32(color));
    let gs = galley.size();
    // the hover pill pads the word by 4 x 1
    let (rect, resp) = ui.allocate_exact_size(vec2(gs.x + 8.0, gs.y + 2.0), if v.editable { Sense::click() } else { Sense::hover() });
    if v.editable && (resp.hovered() || v.open) {
        ui.painter().rect_filled(rect, 4.0, c32(theme::PILL));
    }
    ui.painter().galley(pos2(rect.min.x + 4.0, rect.min.y + 1.0), galley, Color32::PLACEHOLDER);
    if v.editable && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        v.click();
    }
    let mut chosen = None;
    if v.open {
        let items = v.items.clone();
        let index = v.index();
        let item_w = items
            .iter()
            .map(|t| ui.painter().layout_no_wrap(t.clone(), font.clone(), c32(theme::TEXT)).size().x)
            .fold(0.0, f32::max)
            + 36.0;
        let area = egui::Area::new(resp.id.with("value_link_list"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(rect.min.x, rect.max.y + 2.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(c32(theme::CARD))
                    .stroke(Stroke::new(1.0, c32(theme::LINE)))
                    .corner_radius(6.0)
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(ValueLink::LIST_MAX_H as f32).show(ui, |ui| {
                            for (i, t) in items.iter().enumerate() {
                                let col = if i == index { theme::TEXT_HI } else { theme::TEXT };
                                let g = ui.painter().layout_no_wrap(t.clone(), font.clone(), c32(col));
                                let (r, rr) = ui.allocate_exact_size(vec2(item_w, g.size().y + 10.0), Sense::click());
                                if i == index || rr.hovered() {
                                    ui.painter().rect_filled(r, 4.0, c32(theme::PILL));
                                }
                                ui.painter().galley(pos2(r.min.x + 12.0, r.min.y + 5.0), g, Color32::PLACEHOLDER);
                                if rr.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if rr.clicked() {
                                    chosen = Some(i);
                                }
                            }
                        });
                    });
            });
        let (pressed, pos, esc) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.latest_pos(), i.key_pressed(egui::Key::Escape)));
        let outside = pressed && pos.map_or(true, |p| !area.response.rect.contains(p)) && !resp.hovered();
        if esc || outside {
            v.open = false;
        }
    }
    chosen.and_then(|i| v.choose(i))
}

// ---------------------------------------------------------------- Seg
/// A filled segment. Returns the cell the user clicked (`Picked`: not the selected one, not a disabled one).
pub fn seg(ui: &mut egui::Ui, s: &mut Seg, accent: Rgb) -> Option<usize> {
    let m = s.kind.metrics();
    let n = s.count();
    let mono = s.mono;
    let label_font = move |sel: bool| -> FontId {
        match mono {
            Some(sz) => FontId::new(sz as f32, if sel { mono_medium() } else { FontFamily::Monospace }),
            None => FontId::new(m.font as f32, if sel { sans_medium() } else { FontFamily::Proportional }),
        }
    };
    let galleys: Vec<_> = (0..n)
        .map(|i| {
            let sel = s.selected() == Some(i);
            ui.painter().layout_no_wrap(s.names[i].clone(), label_font(sel), c32(s.label_color(i, false)))
        })
        .collect();
    let text_h = galleys.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let cell_h = text_h + 2.0 * m.pad_y as f32;
    let pad = m.pad as f32;
    // cell widths: shared equally (Page, Compact) or the text plus padding (Row)
    let widths: Vec<f32> = if s.kind.uniform() {
        let total = ui.available_width().max(40.0);
        vec![((total - 2.0 * pad) / n.max(1) as f32).max(1.0); n]
    } else {
        galleys.iter().map(|g| g.size().x + 2.0 * m.pad_x as f32).collect()
    };
    let total_w = widths.iter().sum::<f32>() + 2.0 * pad;
    let (rect, base) = ui.allocate_exact_size(vec2(total_w, cell_h + 2.0 * pad), Sense::hover());
    ui.painter().rect_filled(rect, m.radius as f32, c32(theme::SUNKEN));
    let origin = pos2(rect.min.x + pad, rect.min.y + pad);
    let mut xs = Vec::with_capacity(n);
    let mut x = 0.0_f32;
    for w in &widths {
        xs.push(x);
        x += *w;
    }
    // interact first (hover state decides the label colours), then draw the pill, then the labels
    let mut out = None;
    let mut hovered = vec![false; n];
    for i in 0..n {
        let r = Rect::from_min_size(pos2(origin.x + xs[i], origin.y), vec2(widths[i], cell_h));
        let mut resp = ui.interact(r, base.id.with(("seg", i)), Sense::click());
        hovered[i] = resp.hovered();
        if hovered[i] {
            ui.ctx().set_cursor_icon(if s.is_enabled(i) { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default });
        }
        if let Some(t) = s.tip(i) {
            resp = resp.on_hover_text(t.to_owned());
        }
        if resp.clicked() {
            if let Some(k) = s.click(i) {
                out = Some(k);
            }
        }
    }
    if let Some(k) = s.selected() {
        if k < n {
            s.place(xs[k] as f64, widths[k] as f64, dt(ui), true);
            let pr = Rect::from_min_size(pos2(origin.x + s.pill_x as f32, origin.y), vec2(s.pill_w as f32, cell_h));
            ui.painter().rect_filled(pr, m.inner as f32, c32(accent));
            let moving = (s.pill_x - xs[k] as f64).abs() > 0.05 || (s.pill_w - widths[k] as f64).abs() > 0.05 || s.vx.abs() > 0.05 || s.vw.abs() > 0.05;
            if moving {
                ui.ctx().request_repaint();
            }
        }
    }
    for i in 0..n {
        let sel = s.selected() == Some(i);
        let col = c32(s.label_color(i, hovered[i])).gamma_multiply(s.opacity(i) as f32);
        let g = ui.painter().layout_no_wrap(s.names[i].clone(), label_font(sel), col);
        let r = Rect::from_min_size(pos2(origin.x + xs[i], origin.y), vec2(widths[i], cell_h));
        let at = r.center() - g.size() / 2.0;
        ui.painter().galley(at, g, Color32::PLACEHOLDER);
    }
    out
}

// ---------------------------------------------------------------- LinkSeg
/// A row of text links with the sliding accent underline. Returns the clicked link (`Picked`).
pub fn link_seg(ui: &mut egui::Ui, s: &mut LinkSeg, accent: Rgb) -> Option<usize> {
    let n = s.names.len();
    let font = FontId::new(s.size as f32, FontFamily::Proportional);
    let under = s.under as f32;
    let gap = s.gap as f32;
    let galleys: Vec<_> = (0..n).map(|i| ui.painter().layout_no_wrap(s.names[i].clone(), font.clone(), c32(s.label_color(i, false)))).collect();
    let text_h = galleys.iter().map(|g| g.size().y).fold(0.0, f32::max);
    let total_w: f32 = galleys.iter().map(|g| g.size().x).sum::<f32>() + gap * n.saturating_sub(1) as f32;
    let (rect, base) = ui.allocate_exact_size(vec2(total_w, text_h + under), Sense::hover());
    let mut xs = Vec::with_capacity(n);
    let mut x = 0.0_f32;
    for g in &galleys {
        xs.push(x);
        x += g.size().x + gap;
    }
    let mut out = None;
    for i in 0..n {
        let gw = galleys[i].size().x;
        let r = Rect::from_min_size(pos2(rect.min.x + xs[i], rect.min.y), vec2(gw, text_h + under));
        let mut resp = ui.interact(r, base.id.with(("link", i)), Sense::click());
        let hov = resp.hovered();
        if hov {
            ui.ctx().set_cursor_icon(if s.is_enabled(i) { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Default });
        }
        if let Some(t) = s.tip(i) {
            resp = resp.on_hover_text(t.to_owned());
        }
        if resp.clicked() {
            if let Some(k) = s.click(i) {
                out = Some(k);
            }
        }
        let col = c32(s.label_color(i, hov)).gamma_multiply(s.opacity(i) as f32);
        let g = ui.painter().layout_no_wrap(s.names[i].clone(), font.clone(), col);
        ui.painter().galley(pos2(r.min.x, r.min.y), g, Color32::PLACEHOLDER);
    }
    if let Some(k) = s.selected() {
        if k < n {
            s.place(xs[k] as f64, galleys[k].size().x as f64, dt(ui), true);
            let lr = Rect::from_min_size(pos2(rect.min.x + s.line_x as f32, rect.max.y - 1.0), vec2(s.line_w as f32, 1.0));
            ui.painter().rect_filled(lr, 0.0, c32a(accent, 255));
            let moving = (s.line_x - xs[k] as f64).abs() > 0.05 || (s.line_w - galleys[k].size().x as f64).abs() > 0.05 || s.vx.abs() > 0.05 || s.vw.abs() > 0.05;
            if moving {
                ui.ctx().request_repaint();
            }
        }
    }
    let _ = WHITE;
    out
}

// ---------------------------------------------------------------- icons
fn icon_points(icon: &Icon, origin: Pos2, scale: f32) -> Vec<(Vec<Pos2>, bool)> {
    icon.subs.iter().map(|s| (s.pts.iter().map(|p| pos2(origin.x + p.0 as f32 * scale, origin.y + p.1 as f32 * scale)).collect(), s.closed)).collect()
}

/// The icon's outline with a pen of `stroke` (the pen stays this wide whatever the scale, like the C# geometry transform).
/// `origin` is where the icon's (0, 0) lands; `scale` is 0.75 for the 24-unit icons in an 18 px box.
pub fn icon_stroke(p: &Painter, icon: &Icon, origin: Pos2, scale: f32, stroke: Stroke) {
    for (pts, closed) in icon_points(icon, origin, scale) {
        if pts.len() < 2 {
            continue;
        }
        p.add(if closed { Shape::closed_line(pts, stroke) } else { Shape::line(pts, stroke) });
    }
}

/// The icon filled (the dots; each closed subpath is convex there).
pub fn icon_fill(p: &Painter, icon: &Icon, origin: Pos2, scale: f32, color: Color32) {
    for (pts, closed) in icon_points(icon, origin, scale) {
        if closed && pts.len() >= 3 {
            p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
    }
}
