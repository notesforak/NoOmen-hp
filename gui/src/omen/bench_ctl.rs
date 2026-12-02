//! Omen Benchmark controller (stage S15), no UI in here.
//! After ohman-rs\src\ui\bench_ctl.rs (egui + tray), rebuilt for the combined app:
//!  * one `Bench` per armed engine (made by `install` from host.rs `build`, dropped by `uninstall` on kill switch / exit);
//!  * the sensor feed (`on_sensors`) and the fan levels (`on_fans`) come from the engine host's loop;
//!  * the in-game pill (ohman_rs::ui::bench_pill, a plain Win32 layered window) and the key OSD (flash) work with the dashboard in the
//!    background, like Ohman's did with the panel in the tray;
//!  * Start does NOT hide the dashboard (the owner switches to the game himself); a start that cannot begin (PresentMon missing, no
//!    game yet is NOT that: it waits) opens the Benchmark tab and says why;
//!  * the page picks up what it missed with `drain()` every time it draws.
//! Safety: a benchmark only measures (PresentMon + the sensors); it writes nothing to the laptop. The kill switch stops it first.

use ohman_rs::bench::{Bench, BenchPhase, BenchRun, BenchView};
use ohman_rs::engine::Engine;
use ohman_rs::hotkeys::HotkeyAction;
use ohman_rs::lighting::Rgb;
use ohman_rs::sensors::{SensorSnapshot, Sensors};
use ohman_rs::ui::bench_ink as ink;
use ohman_rs::ui::bench_pill::{self, PillSpec};
use ohman_rs::ui::{flash, theme};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// What the page is told, in order.
pub(super) enum Ev {
    Started,
    Finished(BenchRun),
    Ended(String),
}

/// Everything queued for the page since it last drew.
#[derive(Default)]
pub(super) struct Drained {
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

pub(super) struct Ctl {
    pub bench: Arc<Bench>,
    pub engine: Arc<Engine>,
    sensors: Arc<Sensors>,
    q: Mutex<Queue>,
    last_phase: Mutex<BenchPhase>,
}

static CTL: Mutex<Option<Arc<Ctl>>> = Mutex::new(None);
/// A start that could not begin: the page should come to the front on the Benchmark tab (read once by the page).
static NAV: AtomicBool = AtomicBool::new(false);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The running controller, if Omen is armed.
pub(super) fn get() -> Option<Arc<Ctl>> {
    lk(&CTL).clone()
}

/// True once after a start that could not begin.
pub(super) fn take_nav() -> bool {
    NAV.swap(false, Ordering::SeqCst)
}

/// The Benchmark hotkey (Ui.cs ToggleBench), from the hotkey thread.
pub(super) fn toggle() {
    match get() {
        Some(c) => c.toggle_run(),
        None => ohman_rs::log::write("hotkey: benchmark pressed while Omen is not in control"),
    }
}

/// Called by host.rs `build` for an engine with the apply path.
pub(super) fn install(engine: &Arc<Engine>, sensors: &Arc<Sensors>) {
    uninstall();
    let bench = Arc::new(Bench::new(engine.clone(), engine.hw.is_demo()));
    let ctl = Arc::new(Ctl {
        bench,
        engine: engine.clone(),
        sensors: sensors.clone(),
        q: Mutex::new(Queue::default()),
        last_phase: Mutex::new(BenchPhase::Idle),
    });
    {
        let c = ctl.clone();
        ctl.bench.on_changed(move || c.changed());
        let c = ctl.clone();
        ctl.bench.on_finished(move |r| c.finished(r));
        let c = ctl.clone();
        ctl.bench.on_ended_early(move |why| c.ended(why));
    }
    *lk(&CTL) = Some(ctl);
}

/// Kill switch / exit / a new engine: the run (if any) stops, the pill goes.
pub(super) fn uninstall() {
    let c = lk(&CTL).take();
    if let Some(c) = c {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if c.bench.running() {
                c.bench.stop();
            }
            c.bench.dispose();
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| c.sensors.set_bench(false)));
    }
    bench_pill::off();
}

/// Window closing: the pill window ends too.
pub(super) fn quit() {
    uninstall();
    bench_pill::stop();
}

impl Ctl {
    // ---------------------------------------------------------------- fed by the engine host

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

    /// The page draws now: what it missed since the last time.
    pub fn drain(&self) -> Drained {
        let mut q = lk(&self.q);
        Drained { sens: q.sens.drain(..).collect(), fans: q.fans.drain(..).collect(), evs: std::mem::take(&mut q.evs) }
    }

    // ---------------------------------------------------------------- start / stop

    fn accent(&self) -> Rgb {
        theme::mode_color(self.engine.mode_index())
    }

    /// BenchKey: the key that stops a run from inside the game, or "" (shortcuts off, unset, or refused by Windows).
    pub fn stop_key(&self) -> String {
        let i = HotkeyAction::Benchmark as usize;
        if !self.engine.sg().hotkeys {
            return String::new();
        }
        let hk = ohman_rs::hotkey_host::table(&self.engine).get(i).cloned();
        let busy = ohman_rs::hotkey_host::global().is_some_and(|h| h.busy(i));
        match hk {
            Some(h) if !h.is_empty() && !busy => h.to_string(),
            _ => String::new(),
        }
    }

    /// Ui.cs StartBench: the page's Start / Run again, or the hotkey.
    pub fn start(&self) {
        if !self.bench.tool_ready() || !self.bench.start() {
            // PresentMon is missing, or the run could not begin: the Benchmark tab says why
            super::page::SUB.store(4, Ordering::Relaxed);
            super::keys::request_show();
            NAV.store(true, Ordering::SeqCst);
            return;
        }
        self.poll_rate();
        bench_pill::off(); // the last run's result pill, if it is still up
        lk(&self.q).evs.push(Ev::Started);
        let key = self.stop_key();
        let sub = if key.is_empty() { "Switch to your game".to_string() } else { format!("Switch to your game \u{b7} {key} stops it") };
        flash::flash_for("Benchmark", &sub, -1, self.accent());
    }

    /// Ui.cs ToggleBench.
    pub fn toggle_run(&self) {
        if self.bench.running() {
            self.bench.stop();
        } else {
            self.start();
        }
    }

    /// The part of PollRate a benchmark needs: the GPU is read on every tick while sampling.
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
        if !r.save_error.is_empty() {
            // the result is on screen, but nowhere else: say so now rather than let it vanish at the next start
            self.engine.fire_toast(&format!("Benchmark done, but it could not be saved: {}", r.save_error), true);
            flash::flash_for("Benchmark not saved", &r.save_error, -1, ink::WARN);
        } else {
            self.engine.fire_toast(&format!("Benchmark done: {line}"), false);
            flash::flash_for("Benchmark done", &line, r.mode_index, theme::mode_color(r.mode_index));
        }
        self.poll_rate();
    }

    /// Ui.cs OnBenchEnded.
    fn ended(&self, why: &str) {
        lk(&self.q).evs.push(Ev::Ended(why.to_string()));
        let v = self.bench.snapshot();
        if why == "stopped" {
            bench_pill::off();
            self.engine.fire_toast("Benchmark stopped", false);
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
            self.engine.fire_toast(&format!("Benchmark ended: {why}"), true);
            flash::flash_for("Benchmark ended", why, -1, ink::WARN);
        }
        self.poll_rate();
    }
}
