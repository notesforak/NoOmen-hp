// SPDX-License-Identifier: GPL-3.0-or-later
// The egui side of KeyboardView (item 7d): draws a `KeyboardModel` (ui/keyboard.rs) and feeds the pointer in. Only built with
// `--features gui`. Flat coloured keys; legends only on the interactive map; the selection ring, the hover ring and the faint dark
// outline are the three states of Keyboard.cs OnRender. Hovering or clicking reports the key's position in `model.keys`, which is
// also its `KeyDef.index` (the layout numbers keys in order).

use crate::ui::keyboard::KeyboardModel;
use crate::ui::skin::{c32, c32a};
use eframe::egui::{self, pos2, vec2, Align2, FontFamily, FontId, Rect, Sense, Stroke, StrokeKind};

pub struct KeyboardEvents {
    /// `Some(Some(i))` the pointer entered key i, `Some(None)` it left the board (C# KeyHovered), `None` nothing changed.
    pub hovered: Option<Option<usize>>,
    /// `Some(Some(i))` a key was pressed, `Some(None)` the board was pressed away from any key (C# KeyClicked(null)).
    pub clicked: Option<Option<usize>>,
}

/// Lay the board out at the full available width and draw it. `width` overrides the available width (the C# measures 590 when
/// nothing limits it).
pub fn show(ui: &mut egui::Ui, m: &mut KeyboardModel, width: Option<f32>) -> KeyboardEvents {
    let w = width.unwrap_or_else(|| ui.available_width()).max(40.0);
    let h = m.height().max(1.0) as f32;
    let sense = if m.interactive && m.selectable { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);

    // the 35 % ease per rendered frame
    if m.tick() {
        ui.ctx().request_repaint();
    }

    let local = resp.hover_pos().map(|p| ((p.x - rect.min.x) as f64, (p.y - rect.min.y) as f64));
    let hovered = m.pointer_moved(local, w as f64);
    let mut clicked = None;
    if m.interactive && m.selectable && resp.hovered() {
        let down = ui.input(|i| i.pointer.primary_pressed());
        if down {
            clicked = Some(local.and_then(|(x, y)| m.hit(x, y, w as f64)));
        }
        if local.and_then(|(x, y)| m.hit(x, y, w as f64)).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    let painter = ui.painter_at(rect);
    let white = crate::lighting::Rgb { r: 255, g: 255, b: 255 };
    let black = crate::lighting::Rgb { r: 0, g: 0, b: 0 };
    let ring = crate::lighting::Rgb { r: 0xFC, g: 0xFA, b: 0xF9 };
    for k in m.keys.iter() {
        let kr = m.key_rect(k, w as f64);
        let r = Rect::from_min_size(pos2(rect.min.x + kr.x as f32, rect.min.y + kr.y as f32), vec2(kr.w as f32, kr.h as f32));
        let look = m.key_look(k);
        painter.rect_filled(r, look.radius, c32(look.fill));
        if !m.interactive {
            continue;
        }
        if look.selected {
            painter.rect_stroke(r.shrink(1.0), look.radius, Stroke::new(2.0, c32(ring)), StrokeKind::Middle);
        } else if look.hovered {
            painter.rect_stroke(r.shrink(1.0), look.radius, Stroke::new(2.0, c32a(white, 0x80)), StrokeKind::Middle);
        } else {
            painter.rect_stroke(r.shrink(0.5), look.radius, Stroke::new(1.0, c32a(black, 0x38)), StrokeKind::Middle);
        }
        let label = k.label.trim();
        if !label.is_empty() && r.width() >= 14.0 {
            painter.text(r.center(), Align2::CENTER_CENTER, label, FontId::new(10.0, FontFamily::Monospace), c32a(look.legend, look.legend_alpha));
        }
    }
    KeyboardEvents { hovered, clicked }
}
