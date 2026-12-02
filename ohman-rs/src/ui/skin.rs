// SPDX-License-Identifier: GPL-3.0-or-later
// The egui side of the look (item 7b): colour conversion, the IBM Plex fonts, the dark Visuals. Only built with `--features gui`.
// API checked on docs.rs (egui 0.37.0, 2026-11-29): Painter::{rect_filled, rect_stroke(.., StrokeKind), circle, text(pos, Align2, text, FontId, Color32)}.
//
// PORT-NOTE: Theme.LoadFonts wrote the fonts beside the app and handed WPF a directory; egui takes the bytes, so they are
// include_bytes!'d from ohman-rs\fonts (COPY_ASSETS.bat copies that folder out of the original zip, OFL.txt with it).

use crate::lighting::Rgb;
use crate::ui::theme;
use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily};

pub fn c32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// With an alpha 0..255 (straight, not premultiplied), like WPF's Color.FromArgb.
pub fn c32a(c: Rgb, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, a)
}

/// The family of the medium / semibold weights, which egui has no weight switch for: a family of their own.
pub fn sans_medium() -> FontFamily {
    FontFamily::Name("plex-sans-medium".into())
}
pub fn sans_semibold() -> FontFamily {
    FontFamily::Name("plex-sans-semibold".into())
}
pub fn mono_medium() -> FontFamily {
    FontFamily::Name("plex-mono-medium".into())
}

/// IBM Plex Sans / Mono replace egui's default proportional and monospace faces; the heavier weights are named families.
pub fn load_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let faces: [(&str, &'static [u8]); 5] = [
        ("plex-sans", include_bytes!("../../fonts/IBMPlexSans-Regular.ttf")),
        ("plex-sans-medium", include_bytes!("../../fonts/IBMPlexSans-Medium.ttf")),
        ("plex-sans-semibold", include_bytes!("../../fonts/IBMPlexSans-SemiBold.ttf")),
        ("plex-mono", include_bytes!("../../fonts/IBMPlexMono-Regular.ttf")),
        ("plex-mono-medium", include_bytes!("../../fonts/IBMPlexMono-Medium.ttf")),
    ];
    for (name, bytes) in faces {
        f.font_data.insert(name.to_owned(), FontData::from_static(bytes).into());
    }
    // the plain faces go first in the built-in families, so egui's own fonts stay as the fallback for symbols
    f.families.entry(FontFamily::Proportional).or_default().insert(0, "plex-sans".to_owned());
    f.families.entry(FontFamily::Monospace).or_default().insert(0, "plex-mono".to_owned());
    // a named family falls back to the plain face of its kind, then to egui's defaults
    f.families.insert(sans_medium(), vec!["plex-sans-medium".to_owned(), "plex-sans".to_owned()]);
    f.families.insert(sans_semibold(), vec!["plex-sans-semibold".to_owned(), "plex-sans".to_owned()]);
    f.families.insert(mono_medium(), vec!["plex-mono-medium".to_owned(), "plex-mono".to_owned()]);
    ctx.set_fonts(f);
}

/// The dark window look: the palette of Theme.cs on egui's Visuals. `accent` follows the performance mode.
pub fn apply_visuals(ctx: &egui::Context, accent: Rgb) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = c32(theme::SUNKEN);
    v.window_fill = c32(theme::CARD);
    v.extreme_bg_color = c32(theme::SUNKEN);
    v.faint_bg_color = c32(theme::PILL);
    v.override_text_color = Some(c32(theme::TEXT));
    v.selection.bg_fill = c32a(accent, 0x90);
    v.hyperlink_color = c32(accent);
    v.window_stroke = egui::Stroke::new(1.0, c32(theme::LINE));
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, c32(theme::LINE));
    ctx.set_visuals(v);
}
