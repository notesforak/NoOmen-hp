// SPDX-License-Identifier: GPL-3.0-or-later
// BenchPage part 2 (include!d at the end of bench_page.rs): the board (hero, graph tile or wait tile, four sensor tiles) and the bottom
// (two buttons, or a footer line with links). BenchUi.cs BuildChart / BuildHero / BuildWait / RunBoard / LiveBoard / Render* / RenderBottom.
//
// PORT-NOTE: the C# rebuilt its link row only when the set changed, to keep hover and click alive under WPF; immediate mode has no such
// problem, so the links are simply drawn every frame.
// PORT-NOTE: the wait tile's gamepad glyph and the pencil are the C# path strings drawn through icons.rs.

#[derive(Clone, Copy, PartialEq)]
enum LinkAct {
    Cancel,
    Skip,
    Stop,
}

fn chevron_button(ui: &mut egui::Ui, dir: i32, tip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let bg = if resp.hovered() { Color32::from_rgb(0x28, 0x23, 0x1F) } else { c32(theme::PILL) };
    let p = ui.painter();
    p.rect_filled(rect, 7.0, bg);
    let c = rect.center();
    let (a, b, d) = if dir < 0 { (pos2(c.x + 2.5, c.y - 5.0), pos2(c.x - 2.5, c.y), pos2(c.x + 2.5, c.y + 5.0)) } else { (pos2(c.x - 2.5, c.y - 5.0), pos2(c.x + 2.5, c.y), pos2(c.x - 2.5, c.y + 5.0)) };
    let st = Stroke::new(2.0, c32(theme::SEG_TEXT));
    p.line_segment([a, b], st);
    p.line_segment([b, d], st);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tip.to_string()).clicked()
}

fn mono_job(parts: &[(String, Rgb)], size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (t, c) in parts {
        job.append(t, 0.0, TextFormat { font_id: FontId::new(size, FontFamily::Monospace), color: c32(*c), ..Default::default() });
    }
    job
}

impl BenchPage {
    fn board(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, bench: &Arc<Bench>, v: &BenchView, data: Option<&BenchRun>, waiting: bool) {
        let g0 = self.cur() as usize;
        let acc = self.accent;
        let (rpl, ceil) = {
            let st = engine.lock();
            (st.p.rpm_per_level, st.p.curve.ceiling)
        };
        self.runs();
        let all = self.runs.take().unwrap_or_default();
        let measuring = matches!(v.phase, BenchPhase::Measuring | BenchPhase::Finishing);
        let warming = matches!(v.phase, BenchPhase::Warming | BenchPhase::Countdown);
        let so = if measuring { self.so_far(bench) } else {
            self.so_far = None;
            self.so_far_at = None;
            None
        };
        // ---- what to show ----
        let (graph, hero_v, tv): (GraphView, model::HeroVals, [TileVals; 4]);
        if let Some(r) = data {
            graph = model::run_board_graph(r, g0);
            let d = |x: f64| if x.is_nan() { "--".to_string() } else { ink::f0(x) };
            hero_v = model::hero(ink::f0(r.avg_fps), d(r.low1), d(r.low01), Some(r), None, f64::NAN, theme::mode_color(r.mode_index), "", &all);
            tv = model::run_tiles(r);
        } else {
            let ctx = LiveCtx { latest: self.latest.as_ref(), ring: &self.ring, fan_ring: &self.fan_ring, fans: self.fans, rpl, ceil, so_far: so.as_ref(), accent: acc };
            graph = model::live_board_graph(v, g0, &ctx);
            let setup = model::live_setup(v);
            if measuring {
                let avg = so.as_ref().map_or(v.live_fps, |s| s.avg_fps);
                let d = |x: Option<f64>| match x { Some(x) if !x.is_nan() => ink::f0(x), _ => "--".to_string() };
                hero_v = model::hero(ink::f0(avg), d(so.as_ref().map(|s| s.low1)), d(so.as_ref().map(|s| s.low01)), None, setup.as_ref(), if so.is_none() { f64::NAN } else { avg }, acc, if so.is_none() { "counting frames" } else { "so far" }, &all);
            } else {
                let note = if warming { "warming up, not counted" } else if v.phase == BenchPhase::Waiting { "waiting for a game" } else { "your runs show up here" };
                hero_v = model::hero(if warming && v.live_fps > 0.0 { ink::f0(v.live_fps) } else { "--".into() }, "--".into(), "--".into(), None, setup.as_ref(), f64::NAN, acc, note, &all);
            }
            let (f1, f2) = self.fans.map_or((-1.0, -1.0), |f| (f[0] as f64, f[1] as f64));
            let n = f64::NAN;
            tv = match self.latest.as_ref() {
                None => model::tiles(&TileIn { ct: n, cmax: n, cw: n, cmhz: n, gt: n, gmax: n, gw: n, gmhz: n, fpw: n, fan1: f1, fan2: f2, run: false, rpl, ceil }),
                Some(s) => model::tiles(&TileIn { ct: s.cpu_temp, cmax: n, cw: s.cpu_watts, cmhz: s.cpu_mhz, gt: s.gpu_temp, gmax: n, gw: s.gpu_watts, gmhz: s.gpu_mhz, fpw: n, fan1: f1, fan2: f2, run: false, rpl, ceil }),
            };
        }
        self.runs = Some(all);
        let fps_col = if data.is_some() || (measuring && so.is_some()) { theme::TEXT } else { theme::SUB };
        let mode_col = data.map_or(acc, |r| theme::mode_color(r.mode_index));

        // ---- the hero ----
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let mut job = LayoutJob::default();
                job.append(&hero_v.fps, 0.0, TextFormat { font_id: FontId::new(56.0, sans_semibold()), color: c32(fps_col), ..Default::default() });
                job.append(" fps", 0.0, TextFormat { font_id: FontId::new(15.0, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
                ui.label(job);
                ui.add_space(6.0);
                ui.label(mono_job(&[(hero_v.low1.clone(), mode_col), (" 1% low \u{b7} ".into(), theme::FOOT), (hero_v.low01.clone(), theme::TEXT), (" 0.1%".into(), theme::FOOT)], 11.0));
            });
            ui.with_layout(Layout::right_to_left(Align::Max), |ui| {
                ui.vertical(|ui| {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        recent_bars(ui, &hero_v.bars, hero_v.last_is_now, hero_v.bars_mode);
                        ui.add_space(6.0);
                        let dc = if hero_v.delta_own { hero_v.delta_color } else { theme::FOOT };
                        ui.label(mono_job(&[(hero_v.delta_text.clone(), dc), (hero_v.delta_rest.clone(), theme::FOOT)], 10.5));
                    });
                });
            });
        });
        ui.add_space(12.0);
        let line_y = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line_y, Stroke::new(1.0, c32(ink::LINE_B)));

        // ---- the graph, or the wait tile ----
        if waiting {
            self.wait_tile(ui);
        } else {
            ui.add_space(10.0);
            self.chart_tile(ui, &graph, mode_col, g0);
            ui.add_space(12.0);
            let y = ui.cursor().min.y;
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c32(ink::LINE_B)));
        }

        // ---- the four sensors in one strip ----
        let w = ui.available_width();
        for (t, vals) in self.tiles.iter_mut().zip(tv.iter()) {
            t.set(&vals.value, &vals.unit, vals.f1, vals.k1, vals.f2, vals.k2, &vals.caption);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for t in self.tiles.iter() {
                t.show(ui, w / 4.0);
            }
        });
    }

    fn wait_tile(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 98.0), Sense::hover());
        let p = ui.painter();
        let icon = Icon::parse(ICO_PAD);
        crate::ui::controls_paint::icon_stroke(p, &icon, pos2(rect.min.x, rect.center().y - 15.0), 30.0 / 24.0, Stroke::new(1.5, c32(self.accent)));
        let x = rect.min.x + 44.0;
        p.text(pos2(x, rect.center().y - 9.0), egui::Align2::LEFT_CENTER, "Switch to your game", FontId::new(14.0, FontFamily::Proportional), c32(theme::TEXT));
        p.text(pos2(x, rect.center().y + 11.0), egui::Align2::LEFT_CENTER, "It starts once a game in front is drawing", FontId::new(12.5, FontFamily::Proportional), c32(theme::SUB));
        p.hline(rect.x_range(), rect.max.y, Stroke::new(1.0, c32(ink::LINE_B)));
    }

    fn chart_tile(&mut self, ui: &mut egui::Ui, g: &GraphView, mode_col: Rgb, g0: usize) {
        let acc = self.accent;
        let cur = self.cur();
        let mut flip = 0;
        ui.horizontal(|ui| {
            ui.set_height(26.0);
            ui.label(RichText::new(GRAPH_NAMES[g0.min(7)]).font(FontId::new(14.0, FontFamily::Proportional)).color(c32(theme::TEXT)));
            ui.add_space(8.0);
            let mut job = LayoutJob::default();
            job.append(&g.big, 0.0, TextFormat { font_id: FontId::new(14.0, sans_semibold()), color: c32(theme::TEXT), ..Default::default() });
            job.append(&g.unit, 0.0, TextFormat { font_id: FontId::new(12.0, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
            ui.label(job);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chevron_button(ui, 1, "Next graph (Right arrow)") {
                    flip = 1;
                }
                if chevron_button(ui, -1, "Previous graph (Left arrow)") {
                    flip = -1;
                }
                ui.add_space(4.0);
                for i in (0..GRAPH_NAMES.len() as i32).rev() {
                    let (r, _) = ui.allocate_exact_size(vec2(11.0, 5.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 2.5, if i == cur { c32(acc) } else { c32(ink::DOT) });
                }
            });
        });
        ui.add_space(8.0);
        let mut chart = SeriesChart::new(g.color);
        chart.values = g.values.clone();
        chart.slots = g.slots;
        chart.ref_line = g.ref_line;
        chart.min_span = g.min_span;
        chart.show(ui);
        ui.add_space(9.0);
        let sub_col = match g.sub_tone {
            SubTone::Text => theme::TEXT,
            SubTone::Mode => mode_col,
            SubTone::Accent => acc,
        };
        let mut parts: Vec<(String, Rgb)> = Vec::new();
        if !g.tag.is_empty() {
            parts.push((format!("{}  ", g.tag), acc));
        }
        if g0 == 0 && !g.ft_a.is_empty() {
            parts.push(("frame time ".into(), theme::FOOT));
            parts.push((g.ft_a.clone(), theme::TEXT));
            parts.push((g.ft_b.clone(), theme::FOOT));
        } else {
            if !g.sub_av.is_empty() {
                parts.push((format!("{} ", g.sub_av), sub_col));
            }
            if !g.sub_at.is_empty() {
                parts.push((g.sub_at.clone(), theme::FOOT));
            }
            if !g.note.is_empty() {
                parts.push((format!("{}{}", if g.sub_av.len() + g.sub_at.len() > 0 { " \u{b7} " } else { "" }, g.note), theme::FOOT));
            }
        }
        ui.label(mono_job(&parts, 10.5));
        if flip != 0 {
            self.flip(flip);
        }
    }

    // ---------- the bottom ----------
    fn bottom(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, bench: &Arc<Bench>, state: &str, v: &BenchView, w: f32) {
        let acc = self.accent;
        let buttons = matches!(state, "First" | "Ready" | "Result" | "Fetching");
        if !buttons {
            // running: a line and links
            let y = ui.cursor().min.y;
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, c32(ink::LINE_B)));
            ui.add_space(12.0);
            let hk = self.stop_key.clone();
            let (text, links): (String, Vec<(&str, LinkAct)>) = match v.phase {
                BenchPhase::Waiting => (if hk.is_empty() { "NoOmen stays in the tray meanwhile".into() } else { format!("{} in the game stops it", hk) }, vec![("Cancel", LinkAct::Cancel)]),
                BenchPhase::Warming => (if v.warm_choice == 0 { "until temperatures settle \u{b7} cap 5:00".into() } else { "counts only while the game is in front".into() }, vec![("Skip", LinkAct::Skip), ("Stop", LinkAct::Stop)]),
                BenchPhase::Countdown => ("hands on the game".into(), vec![("Stop", LinkAct::Stop)]),
                _ => {
                    let t = if v.paused { format!("{} of {} \u{b7} resumes in the game", ink::clock(v.measured_sec), ink::clock(v.measure_target as f64)) } else { format!("{} frames so far", group(v.frames)) };
                    (t, if v.phase == BenchPhase::Measuring { vec![("Stop", LinkAct::Stop)] } else { vec![] })
                }
            };
            ui.horizontal(|ui| {
                ui.label(mono_job(&[(text, theme::FOOT)], 11.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (name, act) in links.iter().rev() {
                        let r = ui.add(egui::Label::new(RichText::new(*name).font(FontId::new(11.0, FontFamily::Monospace)).color(c32(acc))).sense(Sense::click()));
                        ui.add_space(18.0);
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            match act {
                                LinkAct::Cancel | LinkAct::Stop => bench.stop(),
                                LinkAct::Skip => bench.skip_warm(),
                            }
                        }
                    }
                });
            });
            return;
        }
        let err = if v.error.chars().count() > 34 { format!("{}\u{2026}", v.error.chars().take(34).collect::<String>()) } else { v.error.clone() };
        let hk = self.stop_key.clone();
        let (mut main_act, mut side_act): (Option<MainAct>, Option<SideAct>) = (None, None);
        if state == "First" || state == "Fetching" {
            let busy = v.phase == BenchPhase::Fetching;
            let hint = format!("{:.1} MB \u{b7} Intel, signed", crate::bench::PresentMon::SIZE as f64 / 1e6);
            let spec = ActionSpec {
                text: if busy { "Downloading PresentMon\u{2026}" } else { "Get PresentMon" },
                hint: if !busy && !err.is_empty() { &err } else { &hint },
                glyph: Some(ICO_DOWN),
                filled: false,
                glyph_color: acc,
                primary: false,
                accent: acc,
                enabled: !busy,
                centered: false,
                warn_hint: !busy && !err.is_empty(),
            };
            if action_button(ui, w, &spec) {
                main_act = Some(MainAct::Fetch);
            }
        } else {
            let n = self.runs().len();
            let latest = self.shown.clone().map_or(false, |r| self.is_latest(&r));
            let (mt, mh, mg, mfilled, mprimary) = if state == "Ready" { ("Start", hk.as_str(), Some(ICO_PLAY), true, false) } else { ("Share card", "pick a layout", None, false, true) };
            let mspec = ActionSpec {
                text: mt,
                hint: if state == "Ready" && !err.is_empty() { &err } else { mh },
                glyph: mg,
                filled: mfilled,
                glyph_color: acc,
                primary: if state == "Ready" { true } else { mprimary },
                accent: acc,
                enabled: true,
                centered: false,
                warn_hint: state == "Ready" && !err.is_empty(),
            };
            let count = n.to_string();
            let sspec = if state == "Ready" {
                ActionSpec { text: &count, hint: "", glyph: Some(ICO_LIST), filled: false, glyph_color: theme::SEG_TEXT, primary: false, accent: acc, enabled: n > 0, centered: true, warn_hint: false }
            } else {
                ActionSpec { text: if latest { "Run again" } else { "Back" }, hint: "", glyph: None, filled: false, glyph_color: acc, primary: false, accent: acc, enabled: true, centered: true, warn_hint: false }
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if action_button(ui, w - 118.0, &mspec) {
                    main_act = Some(if state == "Ready" { MainAct::Start } else { MainAct::Share });
                }
                if action_button(ui, 110.0, &sspec) {
                    side_act = Some(if state == "Ready" { SideAct::Runs } else if latest { SideAct::Again } else { SideAct::Back });
                }
            });
        }
        // ---- the clicks (OnMain / OnSide) ----
        if main_act.is_some() || side_act.is_some() {
            self.commit_settings(Some(engine));
            if bench.snapshot().phase != BenchPhase::Idle && main_act != Some(MainAct::Fetch) {
                return;
            }
        }
        match main_act {
            Some(MainAct::Fetch) => bench.fetch(),
            Some(MainAct::Share) => {
                self.share_open = true;
                self.share_graph = self.cur() as usize;
            }
            Some(MainAct::Start) => self.want_start = true,
            None => {}
        }
        match side_act {
            Some(SideAct::Again) => self.want_start = true,
            Some(SideAct::Back) => {
                self.shown = None;
                self.show_runs = true;
            }
            Some(SideAct::Runs) => {
                self.show_runs = true;
                self.runs_game = None;
            }
            None => {}
        }
    }
}

/// 12345 -> "12,345" (C# "N0", invariant).
fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
