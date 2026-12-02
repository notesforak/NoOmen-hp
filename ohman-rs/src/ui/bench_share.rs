// SPDX-License-Identifier: GPL-3.0-or-later
// The Share view of the Benchmark page (BenchUi.cs 724-840: BuildShare, ShareArrow, RenderShare, CopyCard, SaveCard, UserFolder, Short, Clean):
// the card as it will be (drawn by ui/card.rs, the same code that saves it), its layout, its graph, Copy or Save. Item 8b.
// Only built with `--features gui`. This file is include!d at the end of bench_page.rs (same module, same imports).
//
// PORT-NOTE: the preview is an egui texture of the card's pixels, remade only when the run, layout, graph or settings line changes (the C#
// `shareKey`). Copy hands the pixels to egui (`Context::copy_image`); Save writes `Pictures\Ohman\<game> <date time>.png` without ever
// overwriting (create_new, " (2)" ... on a clash) and selects it in Explorer, like SafeFile.WriteNew.
// PORT-NOTE: Left/Right arrow flips the graph in `flip()` (bench_page.rs); the C# ignores the arrows on the Graphs layout, here they just
// change a value that layout does not show.

const ICO_CHEV_L: &str = "M15 5 L8 12 L15 19";
const ICO_CHEV_R: &str = "M9 5 L16 12 L9 19";

/// A small chevron button. `boxed` = the 28x26 pill the graph arrows sit in; false = the bare 24x24 back arrow. Returns true when clicked.
fn share_arrow(ui: &mut egui::Ui, path: &str, cx: f32, boxed: bool, glyph_h: f32, pen: f32) -> bool {
    let size = if boxed { vec2(28.0, 26.0) } else { vec2(24.0, 24.0) };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if boxed {
        let fill = if resp.hovered() { Color32::from_rgb(0x28, 0x23, 0x1F) } else { c32(theme::PILL) };
        ui.painter().rect_filled(rect, egui::CornerRadius::same(7), fill);
    }
    // the glyph's own bounds are 7 x 14 in the 24 box: scale so it is `glyph_h` tall, centred on the button
    let s = glyph_h / 14.0;
    let origin = pos2(rect.center().x - cx * s, rect.center().y - 12.0 * s);
    let icon = Icon::parse(path);
    crate::ui::controls_paint::icon_stroke(ui.painter(), &icon, origin, s, Stroke::new(pen, c32(theme::SEG_TEXT)));
    resp.clicked()
}

/// BenchUi.cs Clean: a name that is safe as a file name.
fn clean_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let t = t.trim().to_string();
    if t.is_empty() { "run".to_string() } else { t }
}

impl BenchPage {
    /// The Share view. `shown` is the finished run being shared.
    pub(crate) fn share_view(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let Some(shown) = self.shown.clone() else {
            self.share_open = false;
            return;
        };
        let layout = engine.sg().share_layout.clamp(0, 2) as usize;
        let (cw, ch) = crate::ui::card::size_of(layout);
        self.share_graph = self.share_graph.min(GRAPH_NAMES.len() - 1);

        // the card, remade only when something it shows changed (C# shareKey)
        let key = format!("{}|{}|{}|{}", shown.id, layout, self.share_graph, shown.settings);
        if key != self.share_key {
            let full = RunStore::full(&shown);
            let all = self.runs().clone();
            let prev = model::previous(&full, &all).cloned();
            match crate::ui::card::render(&full, prev.as_ref(), layout, self.share_graph) {
                Some(cv) => {
                    let img = egui::ColorImage::from_rgba_unmultiplied([cv.pm.width() as usize, cv.pm.height() as usize], cv.pm.data());
                    self.share_tex = Some(ui.ctx().load_texture("share_card", img, egui::TextureOptions::LINEAR));
                    self.share_cv = Some(cv);
                }
                None => {
                    crate::log::write("share preview: the card could not be drawn");
                    self.share_tex = None;
                    self.share_cv = None;
                }
            }
            self.share_key = key; // also after a failure: it is not retried every frame
        }

        let w = ui.available_width();
        // header: back, title, the size it will be
        let mut back = false;
        ui.horizontal(|ui| {
            back = share_arrow(ui, ICO_CHEV_L, 11.5, false, 12.0, 2.4);
            ui.label(RichText::new("Share").font(FontId::new(15.0, sans_semibold())).color(c32(theme::TEXT)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} \u{d7} {} PNG", cw, ch)).font(FontId::new(11.0, FontFamily::Monospace)).color(c32(theme::STATUS)));
            });
        });
        if back {
            self.share_open = false;
            return;
        }

        // the well with the card in it: 330 high, 14 padding, a 1 px edge that shows the card's shape
        ui.add_space(20.0);
        let (well, _) = ui.allocate_exact_size(vec2(w, 330.0), Sense::hover());
        ui.painter().rect_filled(well, egui::CornerRadius::same(10), c32(theme::SUNKEN));
        if let Some(tex) = &self.share_tex {
            let avail = vec2(well.width() - 28.0, well.height() - 28.0);
            let k = (avail.x / cw as f32).min(avail.y / ch as f32);
            let card = Rect::from_center_size(well.center(), vec2(cw as f32 * k, ch as f32 * k));
            ui.painter().image(tex.id(), card, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            ui.painter().rect_stroke(card.expand(1.0), egui::CornerRadius::ZERO, Stroke::new(1.0, Color32::from_rgb(0x34, 0x30, 0x2C)), egui::StrokeKind::Outside);
        }

        // Layout: a word on the left, the choices on the right
        ui.add_space(22.0);
        let mut seg = self.share_lay.take().unwrap_or_else(|| {
            crate::ui::controls::LinkSeg::new(
                &crate::ui::card::LAYOUTS,
                18.0,
                13.0,
                3.0,
                &[Some("The numbers and one graph, 1080 x 1350"), Some("All eight graphs, 1080 x 1350"), Some("The numbers and one graph, 1080 x 1080")],
            )
        });
        if seg.selected() != Some(layout) {
            seg.select(layout, false);
        }
        let mut picked: Option<usize> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Layout").font(FontId::new(14.0, FontFamily::Proportional)).color(c32(theme::TEXT)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                picked = crate::ui::controls_paint::link_seg(ui, &mut seg, accent);
            });
        });
        self.share_lay = Some(seg);
        if let Some(i) = picked {
            let mut sg = engine.sg();
            sg.share_layout = i as i32;
            sg.save();
        }

        // Graph: which of the eight goes on the card (the Graphs layout has all of them)
        let mut dir = 0i32;
        if layout != 1 {
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Graph").font(FontId::new(14.0, FontFamily::Proportional)).color(c32(theme::TEXT)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if share_arrow(ui, ICO_CHEV_R, 12.5, true, 11.0, 2.6) {
                        dir = 1;
                    }
                    if share_arrow(ui, ICO_CHEV_L, 11.5, true, 11.0, 2.6) {
                        dir = -1;
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(GRAPH_NAMES[self.share_graph]).font(FontId::new(13.0, FontFamily::Proportional)).color(c32(theme::TEXT)));
                });
            });
        }
        if dir != 0 {
            let n = GRAPH_NAMES.len() as i32;
            self.share_graph = ((self.share_graph as i32 + dir).rem_euclid(n)) as usize;
        }

        // Copy and Save: the action row every state uses
        ui.add_space(18.0);
        let ready = self.share_cv.is_some();
        let (mut copy, mut save) = (false, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let bw = (w - 8.0 - 110.0).max(80.0);
            let a = ActionSpec { text: "Copy", hint: "to the clipboard", glyph: None, filled: false, glyph_color: accent, primary: true, accent, enabled: ready, centered: false, warn_hint: false };
            copy = action_button(ui, bw, &a);
            let b = ActionSpec { text: "Save", hint: "", glyph: None, filled: false, glyph_color: accent, primary: false, accent, enabled: ready, centered: true, warn_hint: false };
            save = action_button(ui, 110.0, &b);
        });
        if copy {
            self.copy_card(ui.ctx(), engine);
        }
        if save {
            self.save_card(engine);
        }
        self.shape = if layout == 1 { "share-all".into() } else { "share".into() };
    }

    /// BenchUi.cs CopyCard.
    fn copy_card(&mut self, ctx: &egui::Context, engine: &Arc<Engine>) {
        let Some(cv) = self.share_cv.as_ref() else { return };
        let img = egui::ColorImage::from_rgba_unmultiplied([cv.pm.width() as usize, cv.pm.height() as usize], cv.pm.data());
        ctx.copy_image(img);
        engine.fire_toast("Copied: paste it anywhere", false);
    }

    /// BenchUi.cs SaveCard: Pictures\Ohman\<game> <date time>.png, never over an existing file, then selected in Explorer.
    fn save_card(&mut self, engine: &Arc<Engine>) {
        let (Some(cv), Some(shown)) = (self.share_cv.as_ref(), self.shown.as_ref()) else { return };
        let res: Result<std::path::PathBuf, String> = (|| {
            use std::io::Write;
            let home = std::env::var("USERPROFILE").map_err(|_| "Windows did not say where that folder is".to_string())?;
            if home.is_empty() || !std::path::Path::new(&home).is_absolute() {
                return Err("Windows did not say where that folder is".to_string());
            }
            let dir = std::path::Path::new(&home).join("Pictures").join("NoOmen");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let png = cv.png()?;
            let l = shown.local();
            let base = format!("{} {:04}-{:02}-{:02} {:02}{:02}", clean_name(&shown.game), l.year, l.month, l.day, l.hour, l.minute);
            let mut n = 1;
            loop {
                let name = if n == 1 { format!("{}.png", base) } else { format!("{} ({}).png", base, n) };
                let path = dir.join(name);
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(mut f) => {
                        f.write_all(&png).map_err(|e| e.to_string())?;
                        return Ok(path);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 200 => n += 1,
                    Err(e) => return Err(e.to_string()),
                }
            }
        })();
        match res {
            Ok(path) => {
                crate::log::write(&format!("share card saved: {}", path.display()));
                let _ = std::process::Command::new("explorer.exe").arg(format!("/select,\"{}\"", path.display())).spawn();
                engine.fire_toast("Saved to Pictures\\NoOmen", false);
            }
            Err(e) => {
                crate::log::write(&format!("share: {}", e));
                engine.fire_toast(&format!("Could not save: {}", e), true);
            }
        }
    }
}
