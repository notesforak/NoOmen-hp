// SPDX-License-Identifier: GPL-3.0-or-later
// The window of Ui.cs (item 7c, first cut): the eframe app, the rail, the page host with the window morph, the Home page, the toast, the
// drag strip and the close button. Only built with `--features gui`. Texts come from ui/home.rs, drawing from widgets / controls_paint /
// rail. eframe 0.37 checked on docs.rs: `App::ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)` is the one required method.
//
// PORT-NOTE (deviations, same behaviour as far as egui allows):
//  * the window morph resizes the window with ViewportCommand::InnerSize from `Morph` (ui/morph.rs); it does not move the window back
//    inside the work area (egui gives no work area), so the left/top edges stay where they are.
//  * the page cross-fade (CrossFade, 110/170 ms) is not ported: pages switch at once.
//  * hiding to the tray: the close button / Esc hides the window to the tray (ui/tray.rs); without a tray icon it minimises.
//  * the footer tooltip says "N s ago" instead of the clock time (no time-of-day source without a new dependency).
//  * the power slider applies 250 ms after the last change (Ui.cs powerDebounce, checked).

use crate::engine::settings::FanMode;
use crate::engine::{Engine, MODE_NAMES};
use crate::lighting::Rgb;
use crate::platforms;
use crate::sensors::{SensorSnapshot, Sensors};
use crate::ui::bench_ctl::{BenchCtl, Ev};
use crate::ui::bench_page::BenchPage;
use crate::ui::controls::{LinkSeg, Seg, SegKind};
use crate::ui::controls_paint::{link_seg, seg};
use crate::ui::fans_page::FansPage;
use crate::ui::keyboard_page::KeyboardPage;
use crate::ui::keyboard::KeyboardModel;
use crate::ui::keyboard_paint;
use crate::ui::settings_page::SettingsPage;
use crate::ui::home::{self, Dot, TempLevel};
use crate::ui::morph::{self, Edges, Morph};
use crate::ui::rail::{Page, Rail, RailEvent, RailOpts};
use crate::ui::skin::{self, c32, c32a, sans_semibold};
use crate::ui::theme;
use crate::ui::tray::{self, Tray};
use crate::ui::widgets;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontFamily, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, UiBuilder};
use eframe::egui::text::{LayoutJob, TextFormat};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MODE_SUBS: [&str; 3] = [
    "Windows efficiency mode · GPU base power",
    "Default thermal policy · GPU boost",
    "Performance thermal policy · GPU max",
];
const TOAST_SECS: f32 = 1.9; // Ui.cs ShowToast: 1900 ms, errors 4200 ms
const TOAST_ERR_SECS: f32 = 4.2;
const POWER_DEBOUNCE_MS: u128 = 250;
const READ_EVERY: Duration = Duration::from_secs(2);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What other threads hand the window.
struct Shared {
    snap: Mutex<SensorSnapshot>,
    fans: Mutex<Option<[i32; 2]>>,
    ambient: AtomicI32,
    toast: Mutex<Option<(String, bool, Instant)>>,
    dirty: AtomicBool, // the engine's state changed: sync the controls from the settings (C# Refresh)
    reading: AtomicBool,
}

pub struct OhmanApp {
    engine: Arc<Engine>,
    shared: Arc<Shared>,
    rail: Rail,
    page: Page,
    mode_seg: Seg,
    fan_links: LinkSeg,
    fans_page: FansPage,
    keyboard_page: KeyboardPage,
    bench_page: BenchPage,
    bench: Arc<BenchCtl>,
    mini: KeyboardModel,
    settings_page: SettingsPage,
    accent: Rgb,
    morph: Morph,
    last_goal: Option<Edges>,
    last_read: Instant,
    power: f64,
    power_changed: Option<Instant>,
    sensors_seen: bool,
    title: String,
    tray: Option<Tray>,
    shot: Option<Shot>,
}

/// `--screenshot f.png`: the window renders itself to a PNG and the app exits (Program.cs `shot`; preview aid).
struct Shot {
    path: String,
    started: Instant,
    requested: bool,
    slot: Arc<Mutex<Option<Arc<egui::ColorImage>>>>,
}

/// How the window starts (Program.cs `--hidden`, `--page`, `--keyboard`). `Default` = a normal start on Home.
#[derive(Clone, Default)]
pub struct StartOpts {
    /// Start in the tray, window not shown (autostart task, Settings.start_hidden). Needs the tray: without one the window is shown anyway.
    pub hidden: bool,
    /// Open this page first (`--page`, `--keyboard`).
    pub page: Option<Page>,
    /// `--flash`: show the key OSD at start (preview aid).
    pub flash: bool,
    /// `--bench-state first|ready|waiting|warming|measuring|paused|result|runs`: put the benchmark in that state with made-up numbers
    /// (simulated hardware only; preview aid).
    pub bench_pose: Option<String>,
    /// `--bench-selftest`: simulated hardware only: one 30 s run with simulated frames, then exit.
    pub bench_selftest: bool,
    /// `--screenshot f.png`: save the window as a PNG about 1.5 s after the start, then exit (simulated hardware, nothing persisted).
    pub screenshot: Option<String>,
}

pub fn run(engine: Arc<Engine>, sensors: Arc<Sensors>, title: &str, instance: Option<crate::instance::Instance>) -> eframe::Result {
    run_with(engine, sensors, title, instance, StartOpts::default())
}

pub fn run_with(engine: Arc<Engine>, sensors: Arc<Sensors>, title: &str, instance: Option<crate::instance::Instance>, opts: StartOpts) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([(morph::RAIL_W + morph::PAGE_W) as f32, 600.0])
            .with_decorations(false)
            .with_resizable(false)
            // winit calls OleInitialize for drag and drop, which fails (RPC_E_CHANGED_MODE) because the WMI wrapper already put the
            // main thread into COM multithreaded mode. Ohman has no use for dropped files, so it is switched off.
            .with_drag_and_drop(false)
            .with_visible(!opts.hidden)
            .with_title(title),
        ..Default::default()
    };
    let title_s = title.to_string();
    eframe::run_native(title, options, Box::new(move |cc| Ok(Box::new(OhmanApp::new(cc, engine, sensors, title_s, instance, opts)))))
}

impl OhmanApp {
    pub fn new(cc: &eframe::CreationContext<'_>, engine: Arc<Engine>, sensors: Arc<Sensors>, title: String, instance: Option<crate::instance::Instance>, opts: StartOpts) -> OhmanApp {
        let ctx = cc.egui_ctx.clone();
        let mi = engine.mode_index();
        let accent = theme::mode_color(mi);
        skin::load_fonts(&ctx);
        skin::apply_visuals(&ctx, accent);
        let shared = Arc::new(Shared {
            snap: Mutex::new(SensorSnapshot::default()),
            fans: Mutex::new(None),
            ambient: AtomicI32::new(-1),
            toast: Mutex::new(None),
            dirty: AtomicBool::new(true),
            reading: AtomicBool::new(false),
        });
        // Ui.cs BuildBench: the benchmark and everything around it that must work while the window is hidden (ui/bench_ctl.rs)
        let bench = {
            let c = ctx.clone();
            BenchCtl::new(engine.clone(), sensors.clone(), &title, move || c.request_repaint())
        };
        // Ui.cs OnSensors: the engine is fed from here (CpuTemp, GpuTemp; a sleeping GPU makes no heat, #95)
        {
            let sh = shared.clone();
            let eng = engine.clone();
            let c = ctx.clone();
            let bn = bench.clone();
            sensors.set_updated(move |s: &SensorSnapshot| {
                {
                    let mut lv = eng.lv();
                    lv.cpu_temp = s.cpu_temp;
                    lv.cpu_temp_now = s.cpu_temp_now;
                    lv.gpu_temp = if s.gpu_asleep { f64::NAN } else { s.gpu_temp };
                }
                eng.gpu_asleep.store(s.gpu_asleep, Ordering::Relaxed);
                bn.on_sensors(s);
                *lk(&sh.snap) = s.clone();
                c.request_repaint();
            });
        }
        {
            let sh = shared.clone();
            let c = ctx.clone();
            let eng_t = engine.clone();
            engine.on_toast(move |m, err| {
                // Ui.cs ShowToast: while the thermal guard is active only errors are shown
                if eng_t.guard_active.load(Ordering::SeqCst) && !err {
                    return;
                }
                *lk(&sh.toast) = Some((m.to_string(), err, Instant::now()));
                c.request_repaint();
            });
            let sh = shared.clone();
            let c = ctx.clone();
            engine.on_state_changed(move || {
                sh.dirty.store(true, Ordering::SeqCst);
                c.request_repaint();
            });
        }
        // Ui.cs ctor: a failure that happened during Init, before the toast handler above existed, is shown at once
        {
            let (bios_ok, last_error) = {
                let st = engine.lock();
                (st.bios_ok, st.last_error.clone())
            };
            if !bios_ok && !engine.hw.is_demo() {
                *lk(&shared.toast) = Some((format!("BIOS interface unavailable: {last_error}"), true, Instant::now()));
            } else if !last_error.is_empty() {
                *lk(&shared.toast) = Some((last_error, true, Instant::now()));
            }
        }
        let mode_tips: Vec<Option<&str>> = MODE_SUBS.iter().map(|s| Some(*s)).collect();
        let mode_seg = Seg::new(&MODE_NAMES, &mode_tips, SegKind::Page);
        let fan_links = LinkSeg::new(
            &["Auto", "Max", "Manual"],
            18.0,
            13.0,
            3.0,
            &[Some("This model's own curve"), Some("Both fans at full speed"), Some("Your own levels or curve, on the Fans page")],
        );
        let settings_page = SettingsPage::new(&engine);
        let keyboard_page = KeyboardPage::new(&engine);
        let tray = match Tray::new(&engine, &ctx, &title) {
            Ok(t) => Some(t),
            Err(e) => {
                crate::log::write(&format!("tray: {e}")); // no tray: the close button minimises instead
                None
            }
        };
        // `--hidden` with no tray icon would leave nothing to click: show the window after all
        if opts.hidden && tray.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        // Ui.cs OnSourceInit / Hook: the global hotkeys and the OMEN key (with the OSD flash), alive while the panel is hidden too
        crate::ui::keys::install(&engine, &title);
        // Program.cs --bench-state / --flash / --bench-selftest: preview and test aids, simulated hardware only for the benchmark ones
        if engine.hw.is_demo() {
            if let Some(state) = &opts.bench_pose {
                bench.bench.pose(state);
            }
            if opts.bench_selftest {
                // one 30 s run: skip the warm-up (2), measure 0:30 (0), this run only (nothing saved to the settings), then exit
                bench.bench.set_choices_persist(2, 0, false);
                let (c, e, t) = (bench.clone(), engine.clone(), title.clone());
                let _ = std::thread::Builder::new().name("bench-selftest".to_string()).spawn(move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    c.start();
                    std::thread::sleep(Duration::from_millis(1000));
                    let t0 = Instant::now();
                    while c.bench.running() && t0.elapsed() < Duration::from_secs(120) {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    std::thread::sleep(Duration::from_millis(1500));
                    crate::log::write("bench-selftest: done");
                    tray::exit_app(&e, &t);
                });
            }
        }
        if opts.flash {
            crate::ui::flash::flash_for("Performance", "Preview", 2, theme::mode_color(2));
        }
        // Ui.cs StartShowListener: a second start shows this panel, `--exit` quits
        if let Some(inst) = instance {
            let (c1, t1) = (ctx.clone(), title.clone());
            let (e2, c2, t2) = (engine.clone(), ctx.clone(), title.clone());
            inst.listen(
                Arc::new(AtomicBool::new(false)),
                move || {
                    tray::show_window(&t1);
                    c1.request_repaint();
                },
                move || {
                    tray::exit_app(&e2, &t2);
                    c2.request_repaint();
                },
            );
        }
        OhmanApp {
            engine,
            shared,
            rail: Rail::new(opts.page.unwrap_or(Page::Home)),
            page: opts.page.unwrap_or(Page::Home),
            mode_seg,
            fan_links,
            fans_page: FansPage::new(),
            keyboard_page,
            bench_page: BenchPage::new(),
            bench,
            mini: KeyboardModel::new(false, 1.5, 9.5),
            settings_page,
            accent,
            morph: Morph::default(),
            last_goal: None,
            last_read: Instant::now() - READ_EVERY,
            power: 0.0,
            power_changed: None,
            sensors_seen: false,
            title,
            tray,
            shot: opts.screenshot.clone().map(|path| Shot { path, started: Instant::now(), requested: false, slot: Arc::new(Mutex::new(None)) }),
        }
    }

    /// Program.cs `--screenshot`: once the page has settled, ask egui for the frame, write it as a PNG and quit through the normal exit path.
    fn shot_step(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.shot.as_mut() else { return };
        if !shot.requested {
            if shot.started.elapsed() >= Duration::from_millis(1500) {
                shot.requested = true;
                let slot = shot.slot.clone();
                let c = ctx.clone();
                // egui 0.37: the frame comes back through a one-shot callback (no Event::Screenshot any more)
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    *lk(&slot) = Some(img);
                    c.request_repaint();
                })));
            }
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let image = lk(&shot.slot).take();
        let Some(image) = image else {
            // no frame yet; give up after 10 s so a broken renderer cannot leave the process hanging
            if shot.started.elapsed() > Duration::from_secs(10) {
                crate::log::write("--screenshot: no frame came back");
                tray::exit_app(&self.engine, &self.title);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        let [w, h] = image.size;
        let saved = tiny_skia::Pixmap::new(w as u32, h as u32).ok_or_else(|| "empty image".to_string()).and_then(|mut pm| {
            for (dst, px) in pm.data_mut().chunks_exact_mut(4).zip(image.pixels.iter()) {
                dst.copy_from_slice(&px.to_array()); // egui pixels are premultiplied, like tiny-skia's
            }
            let png = pm.encode_png().map_err(|e| e.to_string())?;
            std::fs::write(&shot.path, png).map_err(|e| e.to_string())
        });
        match saved {
            Ok(()) => crate::log::write(&format!("--screenshot: wrote {} ({w}x{h})", shot.path)),
            Err(e) => crate::log::write(&format!("--screenshot: could not write {}: {e}", shot.path)),
        }
        self.shot = None;
        tray::exit_app(&self.engine, &self.title);
    }

    // ------------------------------------------------------------ housekeeping
    /// Ui.cs Refresh (the controls that exist so far): the segments and the slider follow the settings.
    fn sync(&mut self) {
        let mi = self.engine.mode_index() as usize;
        let was = self.mode_seg.selected();
        if was != Some(mi) {
            self.mode_seg.select(mi, was.is_some());
        }
        let (fan, off) = {
            let s = self.engine.sg();
            (s.cur().fan, s.cur().tdp_offset)
        };
        self.fan_links.set_text(2, if fan == FanMode::Custom { "Curve" } else { "Manual" });
        let sel = if fan == FanMode::Auto { 0 } else if fan == FanMode::Max { 1 } else { 2 };
        let was = self.fan_links.selected();
        if was != Some(sel) {
            self.fan_links.select(sel, was.is_some());
        }
        if self.power_changed.is_none() {
            self.power = off as f64;
        }
    }

    /// ReadHardwareAsync: the fan levels and the ambient sensor, off the UI thread, every 2 s while the window is open.
    fn poll(&mut self, ctx: &egui::Context) {
        let ok = self.engine.lock().bios_ok || self.engine.hw.is_demo();
        if ok && self.last_read.elapsed() >= READ_EVERY && !self.shared.reading.swap(true, Ordering::SeqCst) {
            self.last_read = Instant::now();
            let eng = self.engine.clone();
            let sh = self.shared.clone();
            let c = ctx.clone();
            let bn = self.bench.clone();
            let _ = std::thread::Builder::new().name("ui-read".into()).spawn(move || {
                if let Ok(f) = eng.hw.get_fan_levels() {
                    eng.note_fan_levels(f);
                    bn.on_fans(f);
                    *lk(&sh.fans) = Some(f);
                }
                if let Ok(t) = eng.hw.get_temperature() {
                    if t >= 0 {
                        sh.ambient.store(t, Ordering::Relaxed);
                    }
                }
                sh.reading.store(false, Ordering::SeqCst);
                c.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// SetAccent: the accent glides to the mode's colour (about 320 ms).
    fn step_accent(&mut self, ctx: &egui::Context) -> Rgb {
        let target = theme::mode_color(self.engine.mode_index());
        if self.accent != target {
            let dt = ctx.input(|i| i.stable_dt) as f64;
            let k = 1.0 - (-dt / 0.08).exp();
            let next = theme::mix(self.accent, target, k);
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 2;
            self.accent = if close(next.r, target.r) && close(next.g, target.g) && close(next.b, target.b) { target } else { next };
            skin::apply_visuals(ctx, self.accent);
            ctx.request_repaint();
        }
        self.accent
    }

    fn go(&mut self, p: Page) {
        self.page = p;
        self.rail.cur = p;
    }

    // ------------------------------------------------------------ Home
    fn level_text(&self, level: i32, rpm_per_level: i32) -> String {
        if level < 0 {
            "--".to_string()
        } else if rpm_per_level > 0 {
            (level * rpm_per_level).to_string()
        } else {
            self.engine.percent(level).trim_end_matches('%').to_string()
        }
    }

    fn on_fan_link(&mut self, i: usize) {
        let (fan, f1, f2) = {
            let s = self.engine.sg();
            (s.cur().fan, s.cur().fan1, s.cur().fan2)
        };
        let e = self.engine.clone();
        match i {
            0 => self.engine.post(move || e.set_fan(FanMode::Auto, f1, f2, false)),
            1 => self.engine.post(move || e.set_fan(FanMode::Max, f1, f2, false)),
            _ => {
                if fan == FanMode::Auto || fan == FanMode::Max {
                    self.engine.sg().cur_mut().fan = FanMode::Manual;
                    self.engine.post(move || e.set_fan(FanMode::Manual, f1, f2, false));
                }
                self.go(Page::Fans);
            }
        }
    }

    fn home_page(&mut self, ui: &mut egui::Ui, accent: Rgb) {
        let snap = lk(&self.shared.snap).clone();
        let fans = *lk(&self.shared.fans);
        let amb = self.shared.ambient.load(Ordering::Relaxed);
        let demo = self.engine.hw.is_demo();
        let mi = self.engine.mode_index();
        let gpu = self.engine.effective_gpu();
        let tdp = self.engine.current_tdp();
        let read_only = self.engine.read_only();
        let guard_active = self.engine.guard_active.load(Ordering::SeqCst);
        let guard_chassis = self.engine.lv().guard_chassis;
        let (guard_cpu_set, hb_sec) = {
            let s = self.engine.sg();
            (s.guard_cpu, s.heartbeat_sec)
        };
        let st = self.engine.lock();
        let has_gpu = st.p.has_gpu_power;
        let has_gain = st.p.has_power_gain && !st.power_refused;
        let gain_max = st.p.tdp_gain_max.max(0);
        let use_chassis = st.p.curve.use_chassis;
        let warn_at = st.p.guard.warn_at;
        let cpu_hot = if guard_cpu_set > 0 { guard_cpu_set } else { st.p.guard.cpu_hot };
        let rpm_per = st.p.rpm_per_level;
        let bios_ok = st.bios_ok;
        let board = st.board.clone();
        let last_error = st.last_error.clone();
        let desktop = st.desktop;
        let generic = st.generic;
        let fan_count = st.fan_count;
        let hb_age = st.last_heartbeat.map(|t| t.elapsed().as_secs_f64());
        let short_model = {
            let n = st.p.name.clone();
            let n = match n.find('(') {
                Some(p) if p > 0 => n[..p].to_string(),
                _ => n,
            };
            let n = n.replace("HP ", "").replace("OMEN ", "");
            let n = n.trim().to_string();
            if n.is_empty() { "OMEN".to_string() } else { n }
        };
        drop(st);

        // header: mode name (and the DEMO badge) left, the status right
        let chassis = if home::show_chassis(amb, use_chassis) { Some(amb) } else { None };
        let status = home::home_status(has_gpu, gpu, has_gain || self.engine.lock().p.has_power_gain, tdp, chassis);
        ui.horizontal(|ui| {
            widgets::title(ui, MODE_NAMES[mi as usize]);
            if demo {
                ui.add_space(8.0);
                let badge = Frame::new().fill(c32a(theme::WARN, 0x33)).corner_radius(4.0).inner_margin(Margin::symmetric(5, 1)).show(ui, |ui| {
                    ui.label(RichText::new("DEMO").font(FontId::new(9.0, sans_semibold())).color(c32(theme::WARN)));
                });
                badge.response.on_hover_text("Not running as administrator: hardware is simulated");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::mono(ui, &status);
            });
        });

        if let Some(msg) = home::error_banner(bios_ok, read_only, demo, desktop, &board, &last_error) {
            ui.add_space(20.0);
            banner(ui, c32a(theme::DANGER, 0x26), Rgb { r: 0xFF, g: 0x9A, b: 0x9A }, &msg);
        }

        // Ui.cs Refresh `firstHere`: the first-on-this-board note, closable for good
        let first_here = generic && !demo && !self.engine.sg().info_dismissed && !platforms::reported(&board);
        if first_here {
            ui.add_space(20.0);
            let o = nudge_banner(ui, "You're the first to try this on your laptop. If it works, tell us on Discord or Reddit and we'll mark it verified.", None, None, accent);
            if o.close {
                let mut s = self.engine.sg();
                s.info_dismissed = true;
                s.save();
            }
        }

        // The driver nudge: only on boards whose mailbox refuses something the EC can do, only while the driver is missing.
        if let Some(nudge) = self.engine.driver_nudge() {
            let restart = self.engine.sg().driver_restart_pending;
            let blind = self.engine.cpu_blind.load(Ordering::Relaxed);
            let sub = if restart {
                "The driver is installed and waits for a restart".to_string()
            } else if blind {
                "Windows gives one fixed number for this CPU, so the fans hold a safe speed. The driver reads the real one.".to_string()
            } else {
                format!("Your firmware refuses fan levels through BIOS commands. {} can set them through a driver.", crate::meta::APP_NAME)
            };
            ui.add_space(20.0);
            let o = nudge_banner(ui, &nudge, Some(&sub), Some(if restart { "Restart now" } else { "Install driver" }), accent);
            if o.link {
                // Ui.cs InstallDriver: no confirmation, pressing Install is the consent
                if demo {
                    self.engine.fire_toast("Simulated hardware: nothing to install", true);
                } else if !self.engine.driver_busy.load(Ordering::SeqCst) {
                    let e = self.engine.clone();
                    let _ = std::thread::Builder::new().name("driver-install".into()).spawn(move || e.install_driver());
                }
            }
            if o.close {
                self.engine.dismiss_driver_nudge();
            }
        }

        // the four readouts
        ui.add_space(24.0);
        let (head, watts, tail) = home::cpu_caption(&snap);
        let throttled = !tail.is_empty();
        let cpu_level = home::temp_level(snap.cpu_temp, cpu_hot, warn_at);
        let gpu_level = home::temp_level(snap.gpu_temp, cpu_hot, warn_at);
        let gpu_cap = home::gpu_caption(&snap);
        let (f1, f2) = match fans {
            Some(f) => (f[0], f[1]),
            None => (-1, -1),
        };
        let (t1, t2) = (self.level_text(f1, rpm_per), self.level_text(f2, rpm_per));
        ui.columns(2, |cols| {
            cols[0].vertical(|ui| {
                big(ui, &home::big_temp(snap.cpu_temp), "°C", 18.0, temp_color(cpu_level));
                ui.add_space(6.0);
                cap_job(ui, &format!("{head}{watts}{tail}"), if throttled { theme::WARN } else { theme::SUB });
                ui.add_space(18.0);
            });
            cols[1].horizontal(|ui| {
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    big(ui, &home::big_temp(snap.gpu_temp), "°C", 18.0, temp_color(gpu_level));
                    ui.add_space(6.0);
                    cap_job(ui, &gpu_cap, theme::SUB);
                    ui.add_space(18.0);
                });
            });
        });
        widgets::divider(ui);
        ui.add_space(18.0);
        ui.columns(2, |cols| {
            cols[0].vertical(|ui| {
                big(ui, &t1, " rpm", 15.0, theme::TEXT);
                ui.add_space(6.0);
                widgets::cap(ui, "CPU fan");
            });
            cols[1].horizontal(|ui| {
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    big(ui, &t2, " rpm", 15.0, theme::TEXT);
                    ui.add_space(6.0);
                    widgets::cap(ui, "GPU fan");
                });
            });
        });

        // the mode
        ui.add_space(24.0);
        if let Some(i) = seg(ui, &mut self.mode_seg, accent) {
            let e = self.engine.clone();
            self.engine.post(move || e.set_mode(i as i32, false));
        }

        // fans
        ui.add_space(24.0);
        let mut picked = None;
        ui.horizontal(|ui| {
            widgets::row(ui, "Fans");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                picked = link_seg(ui, &mut self.fan_links, accent);
            });
        });
        if let Some(i) = picked {
            self.on_fan_link(i);
        }

        // power gain
        if has_gain {
            ui.add_space(20.0);
            let mut on = false;
            ui.horizontal(|ui| {
                widgets::row(ui, "Power gain").on_hover_text("What OMEN Gaming Hub calls Smart Performance Gain: a bigger shared CPU + GPU power budget");
                ui.add_space(18.0);
                let w = (ui.available_width() - 18.0 - 46.0).max(30.0);
                let mut v = self.power;
                if widgets::slider(ui, &mut v, 0.0, gain_max as f64, 5.0, Some(w), true, accent) {
                    on = true;
                    self.power = v;
                }
                ui.add_space(18.0);
                widgets::mono_val(ui, &format!("+{} W", self.power as i32));
            });
            if on {
                self.power_changed = Some(Instant::now());
            }
        }

        // Lighting row: only where there is a keyboard to drive (E.Light == null collapses it)
        let light = self.engine.lock().light.clone();
        if let Some(light) = light {
            ui.add_space(20.0);
            let (fx, mode) = {
                let s = self.engine.sg();
                (s.light_effect, s.light)
            };
            let fx_name = ["Static", "Breathe", "Cycle", "Wave"][fx.clamp(0, 3) as usize];
            let sub = if self.engine.light_untouched() {
                "Keyboard's own lighting".to_string()
            } else if mode == 2 {
                "Windows Dynamic Lighting".to_string()
            } else if mode == 0 {
                "Off".to_string()
            } else {
                format!("{fx_name} \u{b7} {}", light.describe())
            };
            let colors = self.engine.light_colors();
            // the mini keyboard (C# kbdMini): the same drawing as the Keyboard page, not interactive
            if self.mini.keys.is_empty() {
                self.mini.set_layout(light.drawing());
            }
            let lvl = self.engine.sg().light_level;
            let m = if light.inert() {
                if mode == 2 { 2 } else { 0 }
            } else if self.engine.light_untouched() {
                -1
            } else {
                mode
            };
            let effect = m == 1 && fx != 0;
            self.mini.off = m <= 0;
            self.mini.windows_owned = m == 2;
            self.mini.smooth = effect;
            self.mini.level = lvl as f64 / 100.0;
            if effect {
                let frame = self.keyboard_page.frames.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(f) = frame {
                    self.mini.set_colors(&f, true);
                } else if self.mini.shown().is_empty() {
                    self.mini.set_colors(&colors, false);
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            } else if self.mini.shown() != colors.as_slice() {
                self.mini.set_colors(&colors, false);
            }
            let mini_h = self.mini.height().max(1.0) as f32;
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), mini_h.max(36.0)), Sense::hover());
            let mut left = ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)));
            widgets::row(&mut left, "Lighting");
            left.add_space(3.0);
            widgets::cap(&mut left, &sub);
            let arrow_w = 27.0; // 12 px gap + the arrow
            let mini_rect = Rect::from_min_size(pos2(rect.max.x - arrow_w - 145.0, rect.center().y - mini_h / 2.0), vec2(145.0, mini_h));
            let mut mui = ui.new_child(UiBuilder::new().max_rect(mini_rect));
            keyboard_paint::show(&mut mui, &mut self.mini, Some(145.0));
            ui.painter().text(pos2(rect.max.x - 6.0, rect.center().y), Align2::RIGHT_CENTER, "\u{2192}", FontId::new(15.0, FontFamily::Proportional), c32(accent));
            let hit = ui.interact(rect, ui.make_persistent_id("light_row"), Sense::click());
            if hit.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.go(Page::Keyboard);
            }
        }

        // footer
        ui.add_space(24.0);
        widgets::divider(ui);
        ui.add_space(14.0);
        let heartbeat_clock = hb_age.map(|a| format!("{} s ago", a as i64)).unwrap_or_default();
        let f = home::footer(&home::FooterInput {
            demo,
            bios_ok,
            guard_active,
            guard_chassis,
            heartbeat_age: hb_age,
            heartbeat_clock: &heartbeat_clock,
            heartbeat_sec: hb_sec,
            short_model: &short_model,
            fan_count,
        });
        let right = home::footer_right(snap.battery_percent, snap.on_battery);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
            let dc = match f.dot {
                Dot::Ok => theme::OK,
                Dot::Warn => theme::WARN,
                Dot::Danger => theme::DANGER,
            };
            ui.painter().circle_filled(r.center(), 3.0, c32(dc));
            ui.add_space(8.0);
            let col = if f.text_danger { theme::DANGER } else { theme::FOOT };
            let l = ui.label(RichText::new(&f.text).font(FontId::new(11.0, FontFamily::Monospace)).color(c32(col)));
            if let Some(t) = &f.tooltip {
                l.on_hover_text(t.clone());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| widgets::mono_foot(ui, &right));
        });
        self.sensors_seen |= !snap.cpu_temp.is_nan();
    }

    /// What the Benchmark page needs from the window each frame (Ui.cs OnBenchChanged / the page's events): what the run reported while the
    /// window was hidden, the Start button, the arrow keys, the key that stops a run.
    fn bench_frame(&mut self, ctx: &egui::Context) {
        let d = self.bench.drain();
        for s in d.sens {
            self.bench_page.on_sensors(s);
        }
        for f in d.fans {
            self.bench_page.on_fans(f);
        }
        for ev in d.evs {
            match ev {
                Ev::Started => self.bench_page.run_started(),
                Ev::Finished(r) => self.bench_page.finished(r),
                Ev::Ended(why) => self.bench_page.ended_early(&why),
            }
        }
        if self.bench.take_nav() {
            self.go(Page::Bench);
        }
        let on = matches!(self.page, Page::Bench);
        self.bench.set_on_page(on);
        if on {
            self.bench_page.stop_key = self.bench.stop_key();
            if ctx.memory(|m| m.focused().is_none()) {
                let (l, r) = ctx.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
                if l {
                    self.bench_page.flip(-1);
                } else if r {
                    self.bench_page.flip(1);
                }
            }
        }
        if self.bench_page.take_start() {
            self.bench.start();
        }
    }
}

// ---------------------------------------------------------------- small drawing helpers
fn temp_color(l: TempLevel) -> Rgb {
    match l {
        TempLevel::Normal => theme::TEXT_HI,
        TempLevel::Warn => theme::WARN,
        TempLevel::Danger => theme::DANGER,
    }
}

/// The Big style: 42 semibold, then the unit smaller and grey (a Run in the C#).
fn big(ui: &mut egui::Ui, value: &str, unit: &str, unit_size: f32, color: Rgb) {
    let mut job = LayoutJob::default();
    job.append(value, 0.0, TextFormat { font_id: FontId::new(42.0, sans_semibold()), color: c32(color), ..Default::default() });
    job.append(unit, 0.0, TextFormat { font_id: FontId::new(unit_size, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
    ui.label(job);
}

fn cap_job(ui: &mut egui::Ui, text: &str, color: Rgb) {
    ui.label(RichText::new(text).font(FontId::new(12.5, FontFamily::Proportional)).color(c32(color)));
}

struct NudgeOut {
    link: bool,
    close: bool,
}

/// The blue note of Ui.xaml (InfoBanner / DriverBanner): text (and a smaller sub line) on the left, an optional link and the x on the right.
fn nudge_banner(ui: &mut egui::Ui, title: &str, sub: Option<&str>, link: Option<&str>, accent: Rgb) -> NudgeOut {
    let mut out = NudgeOut { link: false, close: false };
    Frame::new().fill(c32a(Rgb { r: 0x3F, g: 0x8C, b: 0xFF }, 0x1F)).corner_radius(8.0).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let right_w = if link.is_some() { 112.0 } else { 26.0 };
            let text_w = (ui.available_width() - right_w).max(60.0);
            ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(text_w);
                ui.label(RichText::new(title).font(FontId::new(12.5, FontFamily::Proportional)).color(Color32::from_rgb(0xB9, 0xCD, 0xF7)));
                if let Some(s) = sub {
                    ui.add_space(2.0);
                    ui.label(RichText::new(s).font(FontId::new(11.5, FontFamily::Proportional)).color(Color32::from_rgb(0x7F, 0x9A, 0xC8)));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                let x = ui.add(egui::Label::new(RichText::new("\u{d7}").font(FontId::new(15.0, FontFamily::Proportional)).color(Color32::from_rgb(0x7F, 0x9A, 0xC8))).sense(Sense::click()));
                if x.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Not now").clicked() {
                    out.close = true;
                }
                if let Some(l) = link {
                    ui.add_space(8.0);
                    let r = ui.add(egui::Label::new(RichText::new(l).font(FontId::new(12.5, FontFamily::Proportional)).color(c32(accent))).sense(Sense::click()));
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        out.link = true;
                    }
                }
            });
        });
    });
    out
}

fn banner(ui: &mut egui::Ui, fill: Color32, text: Rgb, msg: &str) {
    Frame::new().fill(fill).corner_radius(8.0).inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(msg).font(FontId::new(12.5, FontFamily::Proportional)).color(c32(text)));
    });
}

// ---------------------------------------------------------------- the window
impl eframe::App for OhmanApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let was_dirty = self.shared.dirty.swap(false, Ordering::SeqCst);
        if was_dirty {
            self.sync();
        }
        if let Some(t) = self.tray.as_mut() {
            let cpu = lk(&self.shared.snap).cpu_temp;
            t.refresh(&self.engine, cpu, was_dirty);
        }
        // the power slider's debounced write
        if let Some(t) = self.power_changed {
            if t.elapsed().as_millis() >= POWER_DEBOUNCE_MS && !ctx.input(|i| i.pointer.any_down()) {
                self.power_changed = None;
                let e = self.engine.clone();
                let v = self.power as i32;
                self.engine.post(move || e.set_tdp_offset(v, false));
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        self.poll(&ctx);
        self.bench_frame(&ctx);
        self.shot_step(&ctx);
        let accent = self.step_accent(&ctx);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, c32(theme::CARD));

        // the rail
        let rail_rect = Rect::from_min_size(full.min, vec2(morph::RAIL_W as f32, full.height()));
        let mut rail_ui = ui.new_child(UiBuilder::new().max_rect(rail_rect));
        let has_light = self.engine.lock().light.is_some();
        if let Some(ev) = self.rail.show(&mut rail_ui, accent, RailOpts { show_keyboard: has_light, show_update: false }) {
            match ev {
                RailEvent::Go(p) => self.go(p),
                RailEvent::Update => {}
            }
        }

        // the page: 24 px in from the left, right and top
        let px = full.min.x + morph::RAIL_W as f32;
        let page_w = if matches!(self.page, Page::Keyboard) { morph::KBD_PAGE_W } else { morph::PAGE_W };
        let area = Rect::from_min_max(pos2(px + 24.0, full.min.y + 24.0), pos2(px + page_w as f32 - 24.0, full.max.y + 4000.0));
        let mut page_ui = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::top_down(Align::Min)));
        page_ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        match self.page {
            Page::Home => self.home_page(&mut page_ui, accent),
            Page::Fans => {
                let fans = *lk(&self.shared.fans);
                let amb = self.shared.ambient.load(Ordering::Relaxed);
                self.fans_page.show(&mut page_ui, &self.engine, fans, amb, accent);
            }
            Page::Keyboard => self.keyboard_page.show(&mut page_ui, &self.engine, accent),
            Page::Settings => self.settings_page.show(&mut page_ui, &self.engine, accent),
            Page::Bench => self.bench_page.show(&mut page_ui, &self.engine, &self.bench.bench, accent),
        }
        let natural = 24.0 + page_ui.min_rect().height() as f64 + 20.0;

        // the strip along the top edge moves the window; the close button shows while the pointer is over the window
        let strip = Rect::from_min_size(pos2(px, full.min.y), vec2(page_w as f32, 24.0));
        let sr = ui.interact(strip, ui.make_persistent_id("drag_strip"), Sense::click_and_drag());
        if sr.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let close_id = ui.make_persistent_id("close_btn");
        let over = ui.rect_contains_pointer(full);
        let a = ctx.animate_bool_with_time(close_id, over, if over { 0.14 } else { 0.2 });
        let cr = Rect::from_min_size(pos2(full.max.x - 6.0 - 20.0, full.min.y + 6.0), vec2(20.0, 20.0));
        let cresp = ui.interact(cr, close_id.with("hit"), Sense::click()).on_hover_text("Hide (keeps running in the tray) \u{b7} Esc");
        if a > 0.01 {
            let hot = cresp.hovered();
            if hot {
                ui.painter().rect_filled(cr, 6.0, c32(theme::PILL).gamma_multiply(a));
            }
            let col = c32(if hot { theme::TEXT } else { theme::STATUS }).gamma_multiply(a);
            let c = cr.center();
            let s = Stroke::new(1.2, col);
            ui.painter().line_segment([pos2(c.x - 3.5, c.y - 3.5), pos2(c.x + 3.5, c.y + 3.5)], s);
            ui.painter().line_segment([pos2(c.x - 3.5, c.y + 3.5), pos2(c.x + 3.5, c.y - 3.5)], s);
        }
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if cresp.clicked() || esc {
            if self.tray.is_some() {
                // HideToTray: save, then the window goes away and the process keeps running
                self.engine.sg().save();
                tray::hide_window(&self.title);
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
        }

        // the morph: the window follows the page's natural height
        let goal = Edges::new(0.0, 0.0, (morph::RAIL_W + page_w) as f64, natural.ceil().max(360.0));
        if self.last_goal != Some(goal) {
            self.last_goal = Some(goal);
            let now = Edges::new(0.0, 0.0, full.width() as f64, full.height() as f64);
            self.morph.retarget(now, goal);
        }
        if self.morph.active {
            let dt = (ctx.input(|i| i.stable_dt) as f64).min(0.05);
            let e = self.morph.step(dt);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(e.width() as f32, e.height() as f32)));
            ctx.request_repaint();
        }

        // the toast, over the bottom of the page
        let toast = lk(&self.shared.toast).clone();
        if let Some((msg, err, at)) = toast {
            if at.elapsed().as_secs_f32() < if err { TOAST_ERR_SECS } else { TOAST_SECS } {
                egui::Area::new(ui.make_persistent_id("toast"))
                    .order(egui::Order::Foreground)
                    .anchor(Align2::CENTER_BOTTOM, vec2(morph::RAIL_W as f32 / 2.0, -14.0))
                    .interactable(false)
                    .show(&ctx, |ui| {
                        Frame::new()
                            .fill(c32a(Rgb { r: 0x10, g: 0x0D, b: 0x0B }, 0xD4))
                            .stroke(Stroke::new(1.0, c32(theme::LINE)))
                            .corner_radius(8.0)
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                let c = if err { theme::DANGER } else { theme::TEXT };
                                ui.label(RichText::new(msg).font(FontId::new(12.5, FontFamily::Proportional)).color(c32(c)));
                            });
                    });
                ctx.request_repaint_after(Duration::from_millis(200));
            } else {
                *lk(&self.shared.toast) = None;
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = theme::CARD;
        [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0]
    }
}
