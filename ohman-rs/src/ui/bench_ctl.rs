// SPDX-License-Identifier: GPL-3.0-or-later
// What Ui.cs does around the benchmark (BuildBench, StartBench, BenchKey, ToggleBench, OnBenchChanged, UpdatePill, OnBenchFinished,
// OnBenchEnded), item 8b. Only built with `--features gui`.
//
// PORT-NOTE: the C# ran all of this on the WPF dispatcher, which keeps running while the window is hidden in the tray. An egui window that is
// hidden draws no frames, so nothing here may wait for `ui()`: the run, the pill, the hotkey and the "done" notice all work from the
// callbacks' own threads. What the Benchmark PAGE needs (sensor samples, fan levels, "a run started / finished / ended") is queued here and
// handed to the page the next time the window draws (`drain`). The queues are capped, so a long run with the window hidden costs nothing.
// PORT-NOTE: the tray balloon (ShowBalloonTip) is not in ui/tray.rs; while the window is hidden the OSD flash says it instead ("Benchmark
// done" + the line, "Benchmark ended" + why). Clicking it does not open the page (a balloon click did), the tray icon does that.
// PORT-NOTE: PollRate's sampling interval rules are not ported yet (the sensors poll at their own rate); what a benchmark needs from it,
// the GPU read on every tick, is `Sensors::set_bench`, switched with the run's phase.
// PORT-NOTE: TrayTip (the benchmark line in the tray tooltip) is not ported; the tooltip keeps its normal text during a run.

use crate::bench::{Bench, BenchPhase, BenchRun, BenchView};
use crate::engine::Engine;
use crate::hotkeys::HotkeyAction;
use crate::lighting::Rgb;
use crate::sensors::{SensorSnapshot, Sensors};
use crate::ui::bench_ink as ink;
use crate::ui::bench_pill::{self, PillSpec};
use crate::ui::{flash, theme, tray};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// What the page is told, in order.
pub enum Ev {
    Started,
    Finished(BenchRun),
    Ended(String),
}

/// Everything queued for the page since it last drew.
#[derive(Default)]
pub struct Drained {
    pub sens: Vec<SensorSnapshot>,
    pub fans: Vec<[i32; 2]>,
    pub evs: Vec<Ev>,
}

#[derive(Default)]
struct Queue {
    sens: VecDeque<SensorSnapshot>,
    fans: VecDeque<[i32; 2]>,
    evs: Vec<Ev>,
}

pub struct BenchCtl {
    pub bench: Arc<Bench>,
    engine: Arc<Engine>,
    sensors: Arc<Sensors>,
    title: String,
    repaint: Arc<dyn Fn() + Send + Sync>,
    q: Mutex<Queue>,
    last_phase: Mutex<BenchPhase>,
    nav: AtomicBool,
    on_page: AtomicBool,
}

static CTL: OnceLock<Arc<BenchCtl>> = OnceLock::new();

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The hotkey's action (Ui.cs ToggleBench), from the hotkey thread.
pub fn toggle() {
    match CTL.get() {
        Some(c) => c.toggle_run(),
        None => crate::log::write("hotkey: benchmark pressed before the benchmark was built"),
    }
}

impl BenchCtl {
    /// Ui.cs BuildBench (the part that is not the page).
    pub fn new(engine: Arc<Engine>, sensors: Arc<Sensors>, title: &str, repaint: impl Fn() + Send + Sync + 'static) -> Arc<BenchCtl> {
        let bench = Arc::new(Bench::new(engine.clone(), engine.hw.is_demo()));
        let ctl = Arc::new(BenchCtl {
            bench,
            engine,
            sensors,
            title: title.to_string(),
            repaint: Arc::new(repaint),
            q: Mutex::new(Queue::default()),
            last_phase: Mutex::new(BenchPhase::Idle),
            nav: AtomicBool::new(false),
            on_page: AtomicBool::new(false),
        });
        {
            let c = ctl.clone();
            ctl.bench.on_changed(move || c.changed());
            let c = ctl.clone();
            ctl.bench.on_finished(move |r| c.finished(r));
            let c = ctl.clone();
            ctl.bench.on_ended_early(move |why| c.ended(why));
        }
        let _ = CTL.set(ctl.clone());
        ctl
    }

    fn repaint(&self) {
        (self.repaint)();
    }

    // ---------------------------------------------------------------- fed by the app

    /// Ui.cs OnSensors: the benchmark gets every sample, the page keeps the last hundred for its graphs.
    pub fn on_sensors(&self, s: &SensorSnapshot) {
        self.bench.feed(s.clone());
        let mut q = lk(&self.q);
        q.sens.push_back(s.clone());
        while q.sens.len() > 100 {
            q.sens.pop_front();
        }
    }

    pub fn on_fans(&self, f: [i32; 2]) {
        let mut q = lk(&self.q);
        q.fans.push_back(f);
        while q.fans.len() > 100 {
            q.fans.pop_front();
        }
    }

    /// The page draws now: what it missed while hidden.
    pub fn drain(&self) -> Drained {
        let mut q = lk(&self.q);
        Drained { sens: q.sens.drain(..).collect(), fans: q.fans.drain(..).collect(), evs: std::mem::take(&mut q.evs) }
    }

    /// True once after a start that could not begin: show the Benchmark page (Navigate(Page.Bench)).
    pub fn take_nav(&self) -> bool {
        self.nav.swap(false, Ordering::SeqCst)
    }

    /// The app says whether the Benchmark page is the one on screen (the "done" toast is not shown over the result itself).
    pub fn set_on_page(&self, on: bool) {
        self.on_page.store(on, Ordering::Relaxed);
    }

    // ---------------------------------------------------------------- start / stop

    fn visible(&self) -> bool {
        tray::window_visible(&self.title)
    }

    fn accent(&self) -> Rgb {
        theme::mode_color(self.engine.mode_index())
    }

    /// BenchKey: the key that stops a run from inside the game, or "" (shortcuts off, unset, or refused by Windows).
    pub fn stop_key(&self) -> String {
        let i = HotkeyAction::Benchmark as usize;
        if !self.engine.sg().hotkeys {
            return String::new();
        }
        let hk = crate::hotkey_host::table(&self.engine).get(i).cloned();
        let busy = crate::hotkey_host::global().map_or(false, |h| h.busy(i));
        match hk {
            Some(h) if !h.is_empty() && !busy => h.to_string(),
            _ => String::new(),
        }
    }

    /// Ui.cs StartBench: the page's Start / Run again, or the hotkey. Ohman steps out of the way and says once what to do.
    pub fn start(&self) {
        if !self.bench.tool_ready() || !self.bench.start() {
            if !self.visible() {
                tray::show_window(&self.title);
            }
            self.nav.store(true, Ordering::SeqCst);
            self.repaint();
            return;
        }
        self.poll_rate();
        bench_pill::off(); // the last run's result pill, if it is still up
        lk(&self.q).evs.push(Ev::Started);
        let key = self.stop_key();
        let sub = if key.is_empty() { "Switch to your game".to_string() } else { format!("Switch to your game \u{b7} {key} stops it") };
        flash::flash_for("Benchmark", &sub, -1, self.accent());
        if self.visible() {
            self.engine.sg().save(); // HideToTray
            tray::hide_window(&self.title);
        }
        self.repaint();
    }

    /// Ui.cs ToggleBench.
    pub fn toggle_run(&self) {
        if self.bench.running() {
            self.bench.stop();
        } else {
            self.start();
        }
    }

    /// The part of PollRate a benchmark needs.
    fn poll_rate(&self) {
        self.sensors.set_bench(self.bench.sampling());
    }

    // ---------------------------------------------------------------- what the run reports

    fn changed(&self) {
        let v = self.bench.snapshot();
        {
            let mut p = lk(&self.last_phase);
            if v.phase != *p {
                *p = v.phase;
                drop(p);
                self.poll_rate();
            }
        }
        self.update_pill(&v);
        self.repaint();
    }

    /// Ui.cs UpdatePill: the pill follows the run while the game is in front, and is gone two seconds before measuring starts so the game
    /// is back on its own when the frames count.
    fn update_pill(&self, v: &BenchView) {
        if !self.engine.sg().bench_pill {
            bench_pill::off(); // switched off in Settings
            return;
        }
        let acc = self.accent();
        let grey = Rgb { r: 0xA8, g: 0xA3, b: 0xA0 };
        if v.phase == BenchPhase::Warming && !v.paused {
            let cap = if v.warm_choice == 1 { 120.0 } else { 300.0 };
            bench_pill::display(PillSpec {
                game: v.window,
                dot: acc,
                phase: "warm".into(),
                phase_color: grey,
                value: ink::clock(v.warm_sec),
                extra: if v.warm_choice == 1 { "of 2:00".into() } else { "settling".into() },
                progress: v.warm_sec / cap,
                bar: ink::REF,
                seconds: 0,
            });
        } else if v.phase == BenchPhase::Countdown && !v.paused && v.count_left > 2.0 {
            bench_pill::display(PillSpec {
                game: v.window,
                dot: acc,
                phase: "measuring in".into(),
                phase_color: grey,
                value: format!("{}", v.count_left.ceil() as i64),
                extra: String::new(),
                progress: -1.0,
                bar: acc,
                seconds: 0,
            });
        } else if !bench_pill::timed() {
            bench_pill::off();
        }
    }

    /// Ui.cs OnBenchFinished.
    fn finished(&self, r: BenchRun) {
        lk(&self.q).evs.push(Ev::Finished(r.clone()));
        let v = self.bench.snapshot();
        if self.engine.sg().bench_pill {
            bench_pill::display(PillSpec {
                game: v.window,
                dot: theme::mode_color(r.mode_index),
                phase: ink::f0(r.avg_fps),
                phase_color: Rgb { r: 0xED, g: 0xEA, b: 0xE8 },
                value: String::new(),
                extra: format!("avg \u{b7} {} low", if r.low1.is_nan() { "\u{2014}".to_string() } else { ink::f0(r.low1) }),
                progress: -1.0,
                bar: ink::REF,
                seconds: 8,
            });
        }
        let line = format!("{} \u{b7} {} fps avg{}", r.game, ink::f0(r.avg_fps), if r.low1.is_nan() { String::new() } else { format!(" \u{b7} {} 1% low", ink::f0(r.low1)) });
        let visible = self.visible();
        if !r.save_error.is_empty() {
            // the result is on screen, but nowhere else: say so now rather than let it vanish at the next start
            if visible {
                self.engine.fire_toast(&format!("Benchmark done, but it could not be saved: {}", r.save_error), true);
            } else {
                flash::flash_for("Benchmark not saved", &r.save_error, -1, ink::WARN);
            }
        } else if visible {
            if !self.on_page.load(Ordering::Relaxed) {
                self.engine.fire_toast(&format!("Benchmark done: {line}"), false);
            }
        } else {
            flash::flash_for("Benchmark done", &line, r.mode_index, theme::mode_color(r.mode_index));
        }
        self.poll_rate();
        self.repaint();
    }

    /// Ui.cs OnBenchEnded.
    fn ended(&self, why: &str) {
        lk(&self.q).evs.push(Ev::Ended(why.to_string()));
        let v = self.bench.snapshot();
        let visible = self.visible();
        if why == "stopped" {
            bench_pill::off();
            if visible {
                self.engine.fire_toast("Benchmark stopped", false);
            }
        } else {
            if self.engine.sg().bench_pill {
                bench_pill::display(PillSpec {
                    game: v.window,
                    dot: ink::WARN,
                    phase: "ended".into(),
                    phase_color: ink::WARN_TEXT,
                    value: String::new(),
                    extra: why.to_string(),
                    progress: -1.0,
                    bar: ink::WARN,
                    seconds: 6,
                });
            }
            if visible {
                self.engine.fire_toast(&format!("Benchmark ended: {why}"), true);
            } else {
                flash::flash_for("Benchmark ended", why, -1, ink::WARN);
            }
        }
        self.poll_rate();
        self.repaint();
    }
}
