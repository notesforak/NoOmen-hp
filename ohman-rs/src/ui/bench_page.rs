// SPDX-License-Identifier: GPL-3.0-or-later
// The Benchmark page (BenchUi.cs BenchPage, item 8b), part 1: the dashboard in every state (first, ready, waiting, warming, measuring,
// result): header with status, step strip, result meta (game settings line), the board (hero, graph, four tiles), the bottom (two buttons
// or a footer line with links). The data half is ui/bench_model.rs; the pieces are ui/bench_paint.rs. Only built with `--features gui`.
//
// PORT-NOTE: the C# kept WPF elements and a 1 s DispatcherTimer; here `show` runs every frame (the app repaints each second while the
// page is open) and works out the same strings from `bench.snapshot()`.
// PORT-NOTE: `StartClicked` is the flag `want_start`: the app takes it (`take_start`) and starts the run the way the hotkey does.
// PORT-NOTE: the Runs view is ui/bench_runs.rs and the Share view ui/bench_share.rs; both are include!d at the end of this file.

use crate::bench::store::{now_unix, Civil};
use crate::bench::{Bench, BenchPhase, BenchRun, BenchView, FrameStats, RunStore, MEASURE_NAMES, WARM_NAMES};
use crate::engine::{Engine, MODE_NAMES};
use crate::lighting::Rgb;
use crate::sensors::SensorSnapshot;
use crate::ui::bench_ink as ink;
use crate::ui::bench_model::{self as model, GraphView, LiveCtx, SubTone, TileIn, TileVals, GRAPH_NAMES};
use crate::ui::bench_paint::{action_button, recent_bars, step_seg, ActionSpec, MiniTile, SeriesChart, StepSegSpec};
use crate::ui::icons::Icon;
use crate::ui::skin::{c32, sans_semibold};
use crate::ui::theme;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, pos2, vec2, Align, Color32, FontFamily, FontId, Layout, Rect, RichText, Sense, Stroke};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ICO_PLAY: &str = "M7 4.5 L19.5 12 L7 19.5 Z";
const ICO_DOWN: &str = "M12 4 V15 M7.5 10.5 L12 15 L16.5 10.5 M5 19.5 H19";
const ICO_LIST: &str = "M4 6 H20 M4 12 H20 M4 18 H14";
const ICO_PAD: &str = "M6.5 8.5 H17.5 A4 4 0 0 1 21.5 12.5 V14.5 A3 3 0 0 1 16.4 16.6 L15 15.2 H9 L7.6 16.6 A3 3 0 0 1 2.5 14.5 V12.5 A4 4 0 0 1 6.5 8.5 Z M7.5 11 V14 M6 12.5 H9 M15.5 12 H15.6 M17.5 13.5 H17.6";
const ICO_PENCIL: &str = "M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04a1 1 0 0 0 0-1.41l-2.34-2.34a1 1 0 0 0-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z";

#[derive(Clone, Copy, PartialEq)]
enum MainAct {
    Fetch,
    Start,
    Share,
}
#[derive(Clone, Copy, PartialEq)]
enum SideAct {
    Again,
    Back,
    Runs,
}

pub struct BenchPage {
    /// The graph on show; -1 = the state's own default.
    gi: i32,
    gi_for: String,
    /// A finished run on screen (the one just done, or one picked from Runs).
    pub shown: Option<BenchRun>,
    /// The newest stored run, dimmed behind Start.
    last_run: Option<BenchRun>,
    /// Every stored run, newest first; None = not read yet.
    runs: Option<Vec<BenchRun>>,
    /// Why the last run ended without a result, until the next one.
    note: String,
    ring: Vec<SensorSnapshot>,
    fan_ring: Vec<[i32; 2]>,
    fans: Option<[i32; 2]>,
    latest: Option<SensorSnapshot>,
    pub show_runs: bool,
    pub runs_game: Option<String>,
    /// Runs view: the run whose Delete button asks "sure?" (id, when armed).
    del_armed: Option<(String, Instant)>,
    pub share_open: bool,
    pub share_graph: usize,
    /// Share view: what the preview shows now (run|layout|graph|settings), its texture, the card's pixels (for Copy/Save), the layout picker.
    share_key: String,
    share_tex: Option<egui::TextureHandle>,
    share_cv: Option<crate::ui::card_canvas::Canvas>,
    share_lay: Option<crate::ui::controls::LinkSeg>,
    settings_edit: Option<String>,
    so_far: Option<FrameStats>,
    so_far_at: Option<Instant>,
    tiles: [MiniTile; 4],
    /// The run-stopping key for the hints ("" when Windows did not grant one); set by the app.
    pub stop_key: String,
    want_start: bool,
    /// The page's shape (state name) so the window can follow it; the app reads `shape()`.
    shape: String,
    pub accent: Rgb,
}

impl BenchPage {
    pub fn new() -> BenchPage {
        BenchPage {
            gi: -1,
            gi_for: String::new(),
            shown: None,
            last_run: None,
            runs: None,
            note: String::new(),
            ring: Vec::new(),
            fan_ring: Vec::new(),
            fans: None,
            latest: None,
            show_runs: false,
            runs_game: None,
            del_armed: None,
            share_open: false,
            share_graph: 0,
            share_key: String::new(),
            share_tex: None,
            share_cv: None,
            share_lay: None,
            settings_edit: None,
            so_far: None,
            so_far_at: None,
            tiles: [MiniTile::new("CPU"), MiniTile::new("GPU"), MiniTile::new("POWER"), MiniTile::new("FANS")],
            stop_key: String::new(),
            want_start: false,
            shape: String::new(),
            accent: theme::BAL,
        }
    }

    // ---------- inputs from the window ----------
    pub fn on_sensors(&mut self, s: SensorSnapshot) {
        self.latest = Some(s.clone());
        self.ring.push(s);
        if self.ring.len() > 100 {
            self.ring.remove(0);
        }
    }
    pub fn on_fans(&mut self, f: [i32; 2]) {
        self.fans = Some(f);
        self.fan_ring.push(f);
        if self.fan_ring.len() > 100 {
            self.fan_ring.remove(0);
        }
    }
    /// Left / Right arrow: another graph.
    pub fn flip(&mut self, d: i32) {
        if self.show_runs {
            return;
        }
        let n = GRAPH_NAMES.len() as i32;
        if self.share_open {
            self.share_graph = ((self.share_graph as i32 + d).rem_euclid(n)) as usize;
            return;
        }
        self.commit_settings(None);
        self.gi = (self.cur() + d).rem_euclid(n);
    }
    pub fn finished(&mut self, r: BenchRun) {
        self.shown = Some(r.clone());
        self.last_run = Some(r);
        self.runs = None;
        self.note.clear();
        self.gi = -1;
        self.show_runs = false;
        self.share_open = false;
    }
    /// A run has started (page, Run again or the hotkey): whatever was open belongs to before.
    pub fn run_started(&mut self) {
        self.commit_settings(None);
        self.shown = None;
        self.show_runs = false;
        self.share_open = false;
        self.note.clear();
    }
    pub fn ended_early(&mut self, why: &str) {
        self.note = if why == "stopped" { String::new() } else { why.to_string() };
    }
    /// The app starts the run when this is true (the page's Start / Run again button).
    pub fn take_start(&mut self) -> bool {
        std::mem::take(&mut self.want_start)
    }
    pub fn shape(&self) -> &str {
        &self.shape
    }

    // ---------- data ----------
    fn runs(&mut self) -> &Vec<BenchRun> {
        if self.runs.is_none() {
            self.runs = Some(RunStore::list());
        }
        self.runs.as_ref().unwrap()
    }
    fn last_run(&mut self) -> Option<BenchRun> {
        if self.last_run.is_none() {
            self.last_run = self.runs().first().cloned();
        }
        self.last_run.clone()
    }
    fn cur(&self) -> i32 {
        if self.gi < 0 { 0 } else { self.gi }
    }
    fn is_latest(&mut self, r: &BenchRun) -> bool {
        self.last_run().map_or(false, |l| l.id == r.id)
    }

    /// The run's numbers so far, at most once every 0.8 s.
    fn so_far(&mut self, bench: &Bench) -> Option<FrameStats> {
        let fresh = self.so_far_at.map_or(false, |t| t.elapsed() < Duration::from_millis(800));
        if !fresh {
            self.so_far_at = Some(Instant::now());
            let ft = bench.frame_times();
            self.so_far = if ft.len() >= 30 { Some(FrameStats::of(&ft)) } else { None };
        }
        self.so_far.clone()
    }

    // ---------- the game settings line (result only) ----------
    fn commit_settings(&mut self, engine: Option<&Arc<Engine>>) {
        let Some(text) = self.settings_edit.take() else { return };
        let Some(shown) = self.shown.as_mut() else { return };
        let t = text.replace(['\r', '\n'], " ").trim().to_string();
        if t == shown.settings {
            return;
        }
        shown.settings = t.clone();
        let mut full = RunStore::full(shown);
        full.settings = t.clone();
        if full.has_samples {
            if let Err(e) = RunStore::save(&mut full) {
                crate::log::write(&format!("run settings: {}", e));
            }
        } else {
            crate::log::write(&format!("run settings: {} could not be read in full; the file is left as it was", shown.id));
        }
        if let Some(e) = engine {
            let mut sg = e.sg();
            sg.set_game_line(&shown.exe, &t);
            sg.save();
        }
        self.runs = None;
    }

    // ---------- the page ----------
    pub fn show(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, bench: &Arc<Bench>, accent: Rgb) {
        self.accent = accent;
        let v = bench.snapshot();
        let idle = matches!(v.phase, BenchPhase::Idle | BenchPhase::Fetching);
        if !idle {
            self.commit_settings(Some(engine));
            self.show_runs = false;
            self.shown = None;
            self.note.clear();
        }
        if self.shown.is_none() || self.show_runs {
            self.share_open = false;
        }
        if self.show_runs {
            self.runs_view(ui, engine);
            return;
        }
        if self.share_open {
            self.share_view(ui, engine, accent);
            return;
        }
        let state = if !idle {
            format!("{:?}", v.phase)
        } else if self.shown.is_some() {
            "Result".to_string()
        } else if !bench.tool_ready() {
            "First".to_string()
        } else {
            "Ready".to_string()
        };
        if state != self.gi_for {
            self.gi_for = state.clone();
            let default0 = matches!(state.as_str(), "Result" | "Measuring" | "Finishing") || (state == "Ready" && self.last_run().is_some());
            self.gi = if default0 { 0 } else { 1 };
        }
        let waiting = v.phase == BenchPhase::Waiting;
        let w = ui.available_width();

        self.header(ui, &state, &v, idle);
        ui.add_space(16.0);
        self.step_strip(ui, bench, &state, &v, idle, w);
        if state == "Result" {
            ui.add_space(12.0);
            self.meta(ui, engine);
        }
        ui.add_space(12.0);
        let dim = state == "Ready" && self.last_run().is_some();
        let data: Option<BenchRun> = if state == "Result" {
            let full = RunStore::full(self.shown.as_ref().unwrap());
            self.shown = Some(full.clone());
            Some(full)
        } else if dim {
            let full = RunStore::full(&self.last_run().unwrap());
            self.last_run = Some(full.clone());
            Some(full)
        } else {
            None
        };
        // the board scrolls, the buttons stay: leave 60 px for the bottom
        let board_h = (ui.available_height() - 60.0).max(120.0);
        egui::ScrollArea::vertical().max_height(board_h).auto_shrink([false, true]).show(ui, |ui| {
            if dim {
                ui.multiply_opacity(0.55);
            }
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().min.y, Stroke::new(1.0, c32(ink::LINE_B)));
            self.board(ui, engine, bench, &v, data.as_ref(), waiting);
        });
        ui.add_space(18.0);
        self.bottom(ui, engine, bench, &state, &v, w);
        self.shape = format!("{}{}", state, if waiting { "+wait" } else { "" }) + if state == "Result" { "+meta" } else { "" };
    }

    fn header(&mut self, ui: &mut egui::Ui, state: &str, v: &BenchView, idle: bool) {
        let lr = self.last_run();
        let (title, status, dot): (String, String, Option<Rgb>) = if state == "Result" {
            let r = self.shown.as_ref().unwrap();
            let res = if r.res().is_empty() { String::new() } else { format!(" \u{b7} {}{}", r.res(), if r.hz > 0 { format!(" {} Hz", r.hz) } else { String::new() }) };
            (r.game.clone(), format!("{}{}", MODE_NAMES[r.mode_index.clamp(0, 2) as usize], res), Some(theme::mode_color(r.mode_index)))
        } else if v.phase == BenchPhase::Waiting {
            ("Benchmark".into(), "waiting for a game".into(), Some(self.accent))
        } else if !idle {
            let s = if v.paused {
                ("paused".to_string(), Some(ink::WARN))
            } else if v.phase == BenchPhase::Warming {
                (format!("warming up {}", ink::clock(v.warm_sec)), Some(self.accent))
            } else if v.phase == BenchPhase::Countdown {
                (format!("measuring in {}", v.count_left.ceil().max(1.0) as i64), Some(self.accent))
            } else {
                (format!("measuring \u{b7} {} left", ink::clock(v.measure_target as f64 - v.measured_sec)), Some(self.accent))
            };
            (v.game.clone(), s.0, s.1)
        } else if !self.note.is_empty() {
            ("Benchmark".into(), format!("ended \u{b7} {}", self.note), Some(ink::WARN))
        } else {
            ("Benchmark".into(), lr.as_ref().map_or("no runs yet".to_string(), |r| format!("last \u{b7} {}", r.game)), None)
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).font(FontId::new(15.0, sans_semibold())).color(c32(theme::TEXT)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let warn = dot == Some(ink::WARN);
                let tc = if warn { c32(ink::WARN_TEXT) } else { c32(theme::STATUS) };
                ui.label(RichText::new(status).font(FontId::new(11.0, FontFamily::Monospace)).color(tc));
                if let Some(d) = dot {
                    let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.0, c32(d));
                }
            });
        });
    }

    fn step_strip(&mut self, ui: &mut egui::Ui, bench: &Bench, state: &str, v: &BenchView, idle: bool, w: f32) {
        let acc = self.accent;
        let wv = WARM_NAMES[v.warm_choice.clamp(0, 2) as usize];
        let mv = MEASURE_NAMES[v.measure_choice.clamp(0, 2) as usize];
        let cd = v.phase == BenchPhase::Countdown;
        let left = format!("in {}", v.count_left.ceil().max(1.0) as i64);
        // (label, value, pct, tone, click) for the three segments
        let mut seg: Vec<(String, String, f64, &str, bool)> = Vec::new();
        if idle && state != "Result" {
            seg.push(("warm up".into(), wv.into(), 0.0, "", true));
            seg.push(("measure".into(), mv.into(), 0.0, "", true));
            seg.push(("card".into(), String::new(), 0.0, "dim", false));
        } else if state == "Result" {
            let r = self.shown.as_ref().unwrap();
            seg.push(("warmed".into(), ink::clock(r.warm_sec), 1.0, "dim", false));
            seg.push(("measured".into(), ink::clock(r.measured_sec), 1.0, "dim", false));
            seg.push(("card".into(), "ready".into(), 1.0, "on", false));
        } else if v.phase == BenchPhase::Waiting {
            seg.push(("warm up".into(), "waiting".into(), 0.0, "on", false));
            seg.push(("measure".into(), mv.into(), 0.0, "", false));
            seg.push(("card".into(), String::new(), 0.0, "dim", false));
        } else if v.phase == BenchPhase::Warming || cd {
            let cap = if v.warm_choice == 1 { 120.0 } else { 300.0 };
            let l0 = if cd { "warmed" } else if v.paused { "paused" } else { "warm up" };
            let tone = if v.paused && !cd { "warn" } else if cd { "dim" } else { "on" };
            seg.push((l0.into(), ink::clock(v.warm_sec), if cd { 1.0 } else { v.warm_sec / cap }, tone, false));
            seg.push(("measure".into(), if cd { left } else { mv.into() }, 0.0, if cd && v.paused { "warn" } else { "" }, false));
            seg.push(("card".into(), String::new(), 0.0, "dim", false));
        } else {
            seg.push(("warmed".into(), ink::clock(v.warm_sec), 1.0, "dim", false));
            seg.push((if v.paused { "paused" } else { "measuring" }.into(), ink::clock(v.measured_sec), v.measured_sec / (v.measure_target.max(1) as f64), if v.paused { "warn" } else { "on" }, false));
            seg.push(("card".into(), if v.phase == BenchPhase::Finishing { "making" } else { "" }.into(), 0.0, "dim", false));
        }
        let sw = (w - 8.0) / 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (i, s) in seg.iter().enumerate() {
                let spec = StepSegSpec { label: &s.0, value: &s.1, pct: s.2, tone: s.3, click: s.4, accent: acc };
                if step_seg(ui, sw, &spec) {
                    if i == 0 {
                        bench.set_choices((v.warm_choice + 1) % 3, v.measure_choice);
                    } else if i == 1 {
                        bench.set_choices(v.warm_choice, (v.measure_choice + 1) % 3);
                    }
                }
            }
        });
    }

    fn meta(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>) {
        if let Some(text) = self.settings_edit.as_mut() {
            let r = ui.add(egui::TextEdit::singleline(text).char_limit(80).desired_width(f32::INFINITY).font(FontId::new(12.5, FontFamily::Proportional)));
            r.request_focus();
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if esc {
                self.settings_edit = None;
            } else if enter || r.lost_focus() {
                self.commit_settings(Some(engine));
            }
            return;
        }
        let s = self.shown.as_ref().map(|r| r.settings.clone()).unwrap_or_default();
        let (txt, col) = if s.is_empty() { ("Add the game's settings".to_string(), theme::FOOT) } else { (s.clone(), theme::SEG_TEXT) };
        let resp = ui
            .horizontal(|ui| {
                let l = ui.add(egui::Label::new(RichText::new(txt).font(FontId::new(12.5, FontFamily::Proportional)).color(c32(col))).sense(Sense::click()));
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(11.0, 11.0), Sense::hover());
                let icon = Icon::parse(ICO_PENCIL);
                crate::ui::controls_paint::icon_fill(ui.painter(), &icon, r.min, 11.0 / 24.0, c32(theme::FOOT));
                l
            })
            .inner;
        if resp.on_hover_text("The game's own settings for this run: click to edit").clicked() {
            self.settings_edit = Some(s);
        }
    }
}

include!("bench_page2.rs");
include!("bench_runs.rs");
include!("bench_share.rs");
