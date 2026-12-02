// SPDX-License-Identifier: GPL-3.0-or-later
// The styled widgets of Ui.xaml (item 7c): the switch (38x21 in settings rows, 40x22 on the pages), the slider (2 px rail, 14 px
// thumb, both in the accent), the text field, and the text styles (Title, Row, RowSub, Cap, Hint, Mono, MonoFoot, Link).
// The numbers are the XAML's. Only built with `--features gui`.
//
// PORT-NOTE: WPF ran the switch knob with a 160 ms CubicEase storyboard; here `animate_bool_with_time` gives the 0..1 and the
// ease-out is applied on top. The hover dims the track to 0.85 like the trigger did.

use crate::lighting::Rgb;
use crate::ui::skin::{c32, sans_semibold};
use crate::ui::theme;
use eframe::egui::{self, pos2, vec2, Color32, FontFamily, FontId, Margin, Rect, RichText, Sense, Stroke};

pub const SWITCH_OFF: Rgb = Rgb { r: 0x36, g: 0x32, b: 0x2F };
pub const KNOB_OFF: Rgb = Rgb { r: 0x8A, g: 0x85, b: 0x81 };
pub const TRACK: Rgb = Rgb { r: 0x31, g: 0x2D, b: 0x2A };
pub const LINE2: Rgb = Rgb { r: 0x27, g: 0x23, b: 0x20 };
pub const EDGE: Rgb = Rgb { r: 0x34, g: 0x30, b: 0x29 };
pub const WELL: Rgb = Rgb { r: 0x0D, g: 0x0B, b: 0x0A };

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

// ---------------------------------------------------------------- switch
/// The toggle. `big`: 40x22 with a 16 px knob (on the pages); else 38x21 with 15 px (in settings rows). True when clicked (the new
/// value is already in `on`).
pub fn switch(ui: &mut egui::Ui, on: &mut bool, big: bool, accent: Rgb) -> bool {
    switch_resp(ui, on, big, accent).0
}

/// `switch` that also hands back the Response (for a tooltip, like the XAML's ToolTip on a ToggleButton).
pub fn switch_resp(ui: &mut egui::Ui, on: &mut bool, big: bool, accent: Rgb) -> (bool, egui::Response) {
    let (w, h, knob, travel) = if big { (40.0, 22.0, 16.0, 18.0) } else { (38.0, 21.0, 15.0, 17.0) };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let mut clicked = false;
    if resp.clicked() {
        *on = !*on;
        clicked = true;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let t = ease_out(ui.ctx().animate_bool_with_time(resp.id, *on, 0.16));
    let dim = if resp.hovered() { 0.85 } else { 1.0 };
    let track = if t >= 1.0 { c32(accent) } else if t <= 0.0 { c32(SWITCH_OFF) } else { c32(SWITCH_OFF).lerp_to_gamma(c32(accent), t) };
    let p = ui.painter();
    p.rect_filled(rect, 11.0, track.gamma_multiply(dim));
    let kc = if t >= 1.0 { Color32::WHITE } else if t <= 0.0 { c32(KNOB_OFF) } else { c32(KNOB_OFF).lerp_to_gamma(Color32::WHITE, t) };
    p.circle_filled(pos2(rect.min.x + 3.0 + knob / 2.0 + travel * t, rect.center().y), knob / 2.0, kc);
    (clicked, resp)
}

// ---------------------------------------------------------------- slider
/// The slider: `value` between `min` and `max`, snapped to `step` (0 = free). `width` None = the available width. True while the
/// user is changing it (the caller debounces the save like the C# timers). `enabled` false dims it to 0.45 and ignores the pointer.
pub fn slider(ui: &mut egui::Ui, value: &mut f64, min: f64, max: f64, step: f64, width: Option<f32>, enabled: bool, accent: Rgb) -> bool {
    let w = width.unwrap_or_else(|| ui.available_width()).max(30.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 16.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let span = (max - min).max(1e-9);
    let mut changed = false;
    if enabled && (resp.dragged() || resp.clicked() || resp.drag_started()) {
        if let Some(pt) = resp.interact_pointer_pos() {
            let f = ((pt.x - rect.min.x - 7.0) / (rect.width() - 14.0)).clamp(0.0, 1.0) as f64;
            let mut v = min + f * span;
            if step > 0.0 {
                v = (min + ((v - min) / step).round() * step).clamp(min, max);
            }
            if v != *value {
                *value = v;
                changed = true;
            }
        }
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let a = if enabled { 1.0 } else { 0.45 };
    let f = ((*value - min) / span).clamp(0.0, 1.0) as f32;
    let x = rect.min.x + 7.0 + f * (rect.width() - 14.0);
    let y = rect.center().y;
    let p = ui.painter();
    p.line_segment([pos2(rect.min.x + 7.0, y), pos2(rect.max.x - 7.0, y)], Stroke::new(2.0, c32(TRACK).gamma_multiply(a)));
    p.line_segment([pos2(rect.min.x + 7.0, y), pos2(x, y)], Stroke::new(2.0, c32(accent).gamma_multiply(a)));
    p.circle_filled(pos2(x, y), 7.0, c32(accent).gamma_multiply(a));
    changed
}

// ---------------------------------------------------------------- field
/// A single-line text field: sunken, 8 px corners, mono 12.5, padding 10x7. True when the text changed.
pub fn field(ui: &mut egui::Ui, text: &mut String, width: f32) -> bool {
    field_tip(ui, text, width, None)
}

/// `field` with the tooltip of the XAML's ToolTip property (shown over the whole text box).
pub fn field_tip(ui: &mut egui::Ui, text: &mut String, width: f32, tip: Option<&str>) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(c32(theme::SUNKEN)).corner_radius(8.0).inner_margin(Margin::symmetric(10 as _, 7 as _)).show(ui, |ui| {
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .frame(egui::Frame::NONE)
                .desired_width((width - 20.0).max(10.0))
                .font(FontId::new(12.5, FontFamily::Monospace))
                .text_color(c32(theme::TEXT)),
        );
        changed = r.changed();
        if let Some(t) = tip {
            r.on_hover_text(t);
        }
    });
    changed
}

// ---------------------------------------------------------------- text styles
fn rt(text: &str, size: f32, fam: FontFamily, c: Rgb) -> RichText {
    RichText::new(text).font(FontId::new(size, fam)).color(c32(c))
}
/// Title: 15, semibold.
pub fn title(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 15.0, sans_semibold(), theme::TEXT))
}
/// Row: 14.
pub fn row(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 14.0, FontFamily::Proportional, theme::TEXT))
}
/// RowSub: 12, wraps, 3 px above.
pub fn row_sub(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add_space(3.0);
    ui.label(rt(text, 12.0, FontFamily::Proportional, theme::DESC))
}
/// Cap: 12.5, wraps.
pub fn cap(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 12.5, FontFamily::Proportional, theme::SUB))
}
/// Hint: 13, wraps.
pub fn hint(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 13.0, FontFamily::Proportional, theme::SUB))
}
/// Mono: 11 in the status grey.
pub fn mono(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 11.0, FontFamily::Monospace, theme::STATUS))
}
/// MonoFoot: 11 in the footer grey.
pub fn mono_foot(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.label(rt(text, 11.0, FontFamily::Monospace, theme::FOOT))
}
/// MonoVal: 13, right aligned in 52 px.
pub fn mono_val(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(vec2(52.0, 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.label(rt(text, 13.0, FontFamily::Monospace, theme::TEXT));
    });
}
/// Link: 12.5 in the accent, a hand cursor. The response says whether it was clicked.
pub fn link(ui: &mut egui::Ui, text: &str, accent: Rgb) -> egui::Response {
    let r = ui.add(egui::Label::new(rt(text, 12.5, FontFamily::Proportional, accent)).sense(Sense::click()));
    if r.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    r
}

/// A 1 px divider line across the available width (Line brush).
pub fn divider(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 1.0)), 0.0, c32(theme::LINE));
}
