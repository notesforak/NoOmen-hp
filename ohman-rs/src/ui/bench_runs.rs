// SPDX-License-Identifier: GPL-3.0-or-later
// BenchPage part 3 (include!d at the end of bench_page.rs): the Runs view. BenchUi.cs BuildRuns / RenderRuns / SetBig / Row / RunBars /
// BigTile / ExportCsv.
//
// PORT-NOTE: "Export CSV" writes to <USERPROFILE>\Documents\Ohman (the C# asked Windows for the Documents folder; a redirected
// Documents folder is not followed here) with a UTF-8 BOM and the comma separator (the C# took the list separator from the culture).
// PORT-NOTE: the delete bin asks on the first click and deletes on the second after 500 ms, as in the C#; the ask lapses when the
// pointer leaves the row.

const ICO_TRASH: &str = "M5 7 H19 M10 7 V5 H14 V7 M7 7 L8 19 H16 L17 7 M10.5 10.5 V15.5 M13.5 10.5 V15.5";
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn row_tip(r: &BenchRun) -> String {
    let c = r.local();
    let when = format!("{} {} {}, {:02}:{:02}", c.day, MONTHS[(c.month.clamp(1, 12) - 1) as usize], c.year, c.hour, c.minute);
    if r.settings.is_empty() { when } else { format!("{} \u{b7} {}", when, r.settings) }
}

/// The big BEST / LAST tile text: "86 fps" and "\u{25cf} Best \u{b7} 71 low \u{b7} 29 Nov".
fn big_tile(ui: &mut egui::Ui, w: f32, left: bool, r: &BenchRun, what: &str, tail: &str, d: Option<f64>) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, 94.0), Sense::hover());
    let p = ui.painter_at(rect);
    let x = rect.min.x + if left { 0.0 } else { 16.0 };
    let mut job = LayoutJob::default();
    job.append(&ink::f0(r.avg_fps), 0.0, TextFormat { font_id: FontId::new(42.0, sans_semibold()), color: c32(theme::TEXT), ..Default::default() });
    job.append(" fps", 0.0, TextFormat { font_id: FontId::new(15.0, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
    let g = p.layout_job(job);
    let gh = g.size().y;
    p.galley(pos2(x, rect.min.y + 8.0), g, Color32::PLACEHOLDER);
    let mut sub = LayoutJob::default();
    let f = |c: Rgb, s: f32| TextFormat { font_id: FontId::new(s, FontFamily::Proportional), color: c32(c), ..Default::default() };
    sub.append("\u{25cf} ", 0.0, f(theme::mode_color(r.mode_index), 10.0));
    sub.append(&format!("{} \u{b7} ", what), 0.0, f(theme::SUB, 12.5));
    sub.append(&(if r.low1.is_nan() { "\u{2014}".to_string() } else { ink::f0(r.low1) }), 0.0, f(theme::TEXT, 12.5));
    sub.append(&format!(" low{}", tail), 0.0, f(theme::SUB, 12.5));
    if let Some(d) = d {
        sub.append(" \u{b7} ", 0.0, f(theme::SUB, 12.5));
        sub.append(&format!("{} fps", ink::delta(d)), 0.0, f(ink::delta_color(d), 12.5));
    }
    let sg = p.layout_job(sub);
    p.galley(pos2(x, rect.min.y + 8.0 + gh + 4.0), sg, Color32::PLACEHOLDER);
    if left {
        p.vline(rect.max.x - 0.5, rect.y_range(), Stroke::new(1.0, c32(ink::LINE_B)));
    }
}

/// One bar per run of a game, oldest on the left, in its mode's colour; the newest at full strength.
fn run_bars(ui: &mut egui::Ui, newest_first: &[BenchRun]) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 78.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.hline(rect.x_range(), rect.min.y + 62.5, Stroke::new(1.0, c32(ink::LINE_B)));
    let runs: Vec<&BenchRun> = newest_first.iter().take(7).rev().collect();
    let n = runs.len();
    if n == 0 {
        return;
    }
    let hi = runs.iter().fold(0.0f64, |m, r| m.max(r.avg_fps)) * 1.12;
    let slot = w / n.max(5) as f32;
    let bw = 34f32.min(slot - 14.0);
    for (i, r) in runs.iter().enumerate() {
        let h = if hi > 0.0 && r.avg_fps > 0.0 { ((r.avg_fps / hi * 50.0).min(50.0)) as f32 } else { 0.0 };
        let x = rect.min.x + i as f32 * slot + (slot - bw) / 2.0;
        let col = c32(theme::mode_color(r.mode_index)).gamma_multiply(if i == n - 1 { 1.0 } else { 0.6 });
        p.rect_filled(Rect::from_min_size(pos2(x, rect.min.y + 62.0 - h), vec2(bw, h)), 3.0, col);
        p.text(pos2((x + bw / 2.0).round(), (rect.min.y + 62.0 - h - 5.0).round()), egui::Align2::CENTER_BOTTOM, ink::f0(r.avg_fps), FontId::new(10.0, FontFamily::Monospace), Color32::from_rgb(0xC9, 0xC4, 0xC0));
        p.text(pos2((x + bw / 2.0).round(), rect.min.y + 65.0), egui::Align2::CENTER_TOP, r.day(), FontId::new(9.0, FontFamily::Monospace), c32(theme::FOOT));
    }
}

impl BenchPage {
    pub(crate) fn runs_view(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>) {
        let acc = self.accent;
        let w = ui.available_width();
        let all = self.runs().clone();
        let mut games: Vec<String> = Vec::new();
        for r in &all {
            if !games.contains(&r.game) {
                games.push(r.game.clone());
            }
        }
        if self.runs_game.as_ref().map_or(true, |g| !games.contains(g)) {
            self.runs_game = games.first().cloned();
        }
        // ---- header: back, title, totals ----
        ui.horizontal(|ui| {
            if chevron_button(ui, -1, "Back") {
                self.show_runs = false;
            }
            ui.label(RichText::new("Runs").font(FontId::new(15.0, sans_semibold())).color(c32(theme::TEXT)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let t = format!("{} {} \u{b7} {} {}", all.len(), if all.len() == 1 { "run" } else { "runs" }, games.len(), if games.len() == 1 { "game" } else { "games" });
                ui.label(RichText::new(t).font(FontId::new(11.0, FontFamily::Monospace)).color(c32(theme::STATUS)));
            });
        });
        ui.add_space(18.0);
        // ---- one link per game ----
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(18.0, 6.0);
            for g in &games {
                let sel = self.runs_game.as_ref() == Some(g);
                let col = if sel { theme::TEXT_HI } else { theme::DESC };
                let shown = if g.chars().count() > 24 { format!("{}\u{2026}", g.chars().take(23).collect::<String>()) } else { g.clone() };
                let r = ui.add(egui::Label::new(RichText::new(shown).font(FontId::new(13.0, FontFamily::Proportional)).color(c32(col))).sense(Sense::click()));
                if sel {
                    ui.painter().hline(r.rect.x_range(), r.rect.max.y + 2.0, Stroke::new(1.0, c32(acc)));
                }
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.runs_game = Some(g.clone());
                }
            }
        });
        ui.add_space(14.0);
        let mine: Vec<BenchRun> = all.iter().filter(|r| Some(&r.game) == self.runs_game.as_ref()).cloned().collect();
        let y = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c32(ink::LINE_B)));
        if !mine.is_empty() {
            let best = mine.iter().fold(&mine[0], |b, r| if r.avg_fps > b.avg_fps { r } else { b });
            let last = &mine[0];
            let prev = model::previous(last, &all);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                big_tile(ui, w / 2.0, true, best, "Best", &format!(" \u{b7} {}", best.day()), None);
                big_tile(ui, w / 2.0, false, last, "Last", "", prev.map(|p| last.avg_fps - p.avg_fps));
            });
            run_bars(ui, &mine);
            let y = ui.cursor().min.y;
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c32(ink::LINE_B)));
        }
        // ---- the rows scroll ----
        let list_h = (ui.available_height() - 50.0).max(60.0);
        let mut open: Option<BenchRun> = None;
        let mut delete: Option<BenchRun> = None;
        egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
            for r in &mine {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                let hov = resp.hovered();
                let p = ui.painter_at(rect);
                if hov {
                    p.rect_filled(rect, 0.0, Color32::from_rgb(0x1B, 0x18, 0x15));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                } else if self.del_armed.as_ref().map_or(false, |(id, _)| *id == r.id) {
                    self.del_armed = None; // the ask lapses when the pointer leaves
                }
                p.hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0, c32(ink::LINE_B)));
                let mut nums = LayoutJob::default();
                nums.append(&ink::f0(r.avg_fps), 0.0, TextFormat { font_id: FontId::new(20.0, sans_semibold()), color: c32(theme::TEXT), ..Default::default() });
                nums.append(&format!(" / {}", if r.low1.is_nan() { "\u{2014}".to_string() } else { ink::f0(r.low1) }), 0.0, TextFormat { font_id: FontId::new(12.5, FontFamily::Proportional), color: c32(theme::STATUS), ..Default::default() });
                let ng = p.layout_job(nums);
                p.galley(pos2(rect.min.x, rect.center().y - ng.size().y / 2.0), ng, Color32::PLACEHOLDER);
                let mx = rect.min.x + 96.0;
                let mut l1 = LayoutJob::default();
                let pf = |c: Rgb, s: f32| TextFormat { font_id: FontId::new(s, FontFamily::Proportional), color: c32(c), ..Default::default() };
                l1.append("\u{25cf} ", 0.0, pf(theme::mode_color(r.mode_index), 10.0));
                l1.append(&r.mode, 0.0, pf(theme::TEXT, 13.0));
                l1.append(&format!(" \u{b7} {}", r.day()), 0.0, pf(theme::FOOT, 13.0));
                let g1 = p.layout_job(l1);
                p.galley(pos2(mx, rect.min.y + 8.0), g1, Color32::PLACEHOLDER);
                let mut l2 = LayoutJob::default();
                let mf = |c: Rgb| TextFormat { font_id: FontId::new(10.5, FontFamily::Monospace), color: c32(c), ..Default::default() };
                l2.append(&format!("{}{}", ink::clock(r.measured_sec), if r.res().is_empty() { String::new() } else { format!(" \u{b7} {}", r.res()) }), 0.0, mf(theme::FOOT));
                let flag = r.flag();
                if !flag.is_empty() {
                    l2.append(&format!(" \u{b7} {}", flag), 0.0, mf(ink::WARN_TEXT));
                }
                let g2 = p.layout_job(l2);
                p.galley(pos2(mx, rect.min.y + 27.0), g2, Color32::PLACEHOLDER);
                // the change against the run before, or the bin on hover
                let bin_rect = Rect::from_min_max(pos2(rect.max.x - 60.0, rect.min.y), rect.max);
                let armed = self.del_armed.as_ref().map_or(false, |(id, _)| *id == r.id);
                if hov {
                    let icon = Icon::parse(ICO_TRASH);
                    if armed {
                        p.text(pos2(rect.max.x, rect.center().y), egui::Align2::RIGHT_CENTER, "delete", FontId::new(11.0, FontFamily::Monospace), c32(ink::WARN_TEXT));
                    } else {
                        crate::ui::controls_paint::icon_stroke(&p, &icon, pos2(rect.max.x - 14.0, rect.center().y - 7.0), 14.0 / 24.0, Stroke::new(1.6, c32(theme::FOOT)));
                    }
                    let bin = ui.interact(bin_rect, resp.id.with("bin"), Sense::click());
                    if bin.on_hover_text(if armed { "Click again to delete" } else { "Delete this run" }).clicked() {
                        match &self.del_armed {
                            Some((id, at)) if *id == r.id => {
                                if at.elapsed() >= Duration::from_millis(500) {
                                    delete = Some(r.clone());
                                }
                            }
                            _ => self.del_armed = Some((r.id.clone(), Instant::now())),
                        }
                    } else if resp.clicked() && !bin_rect.contains(resp.interact_pointer_pos().unwrap_or(pos2(-1.0, -1.0))) {
                        open = Some(r.clone());
                    }
                } else if let Some(prev) = model::previous(r, &all) {
                    let dv = r.avg_fps - prev.avg_fps;
                    p.text(pos2(rect.max.x, rect.center().y), egui::Align2::RIGHT_CENTER, ink::delta(dv), FontId::new(11.0, FontFamily::Monospace), c32(ink::delta_color(dv)));
                }
                resp.on_hover_text(row_tip(r));
            }
        });
        ui.add_space(18.0);
        let y = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c32(ink::LINE_B)));
        ui.add_space(12.0);
        let mut export = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("fps avg / 1% low").font(FontId::new(11.0, FontFamily::Monospace)).color(c32(theme::FOOT)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = ui.add(egui::Label::new(RichText::new("Export CSV").font(FontId::new(11.0, FontFamily::Monospace)).color(c32(acc))).sense(Sense::click()));
                if r.on_hover_text("Every run as a spreadsheet, in Documents\\NoOmen").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    export = true;
                }
            });
        });
        if let Some(r) = open {
            self.commit_settings(Some(engine));
            self.shown = Some(r);
            self.show_runs = false;
            self.gi = 0;
            self.gi_for = "Result".into();
        }
        if let Some(r) = delete {
            if RunStore::delete(&r) {
                if self.shown.as_ref().map_or(false, |s| s.id == r.id) {
                    self.shown = None;
                }
                if self.last_run.as_ref().map_or(false, |s| s.id == r.id) {
                    self.last_run = None;
                }
                self.runs = None;
                self.del_armed = None;
                engine.fire_toast("Run deleted", false);
            } else {
                engine.fire_toast("Could not delete this run", true);
            }
        }
        if export {
            self.export_csv(engine);
        }
        self.shape = format!("runs{}", mine.len());
    }

    fn export_csv(&mut self, engine: &Arc<Engine>) {
        let all = self.runs().clone();
        let res: Result<std::path::PathBuf, String> = (|| {
            let home = std::env::var("USERPROFILE").map_err(|_| "Windows did not say where that folder is".to_string())?;
            let dir = std::path::Path::new(&home).join("Documents").join("NoOmen");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let c = Civil::local(now_unix());
            let mut path = dir.join(format!("runs {:04}-{:02}-{:02} {:02}{:02}.csv", c.year, c.month, c.day, c.hour, c.minute));
            let mut n = 2;
            while path.exists() {
                path = dir.join(format!("runs {:04}-{:02}-{:02} {:02}{:02} ({}).csv", c.year, c.month, c.day, c.hour, c.minute, n));
                n += 1;
            }
            let mut data = vec![0xEF, 0xBB, 0xBF];
            data.extend_from_slice(RunStore::csv(&all, false).as_bytes());
            std::fs::write(&path, data).map_err(|e| e.to_string())?;
            Ok(path)
        })();
        match res {
            Ok(path) => {
                let _ = std::process::Command::new("explorer.exe").arg(format!("/select,\"{}\"", path.display())).spawn();
                engine.fire_toast(&format!("{} runs saved to Documents\\NoOmen", all.len()), false);
            }
            Err(e) => engine.fire_toast(&format!("Export failed: {}", e), true),
        }
    }
}
