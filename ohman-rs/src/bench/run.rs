// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs "the run": BenchPhase, Bench and BenchView. What a run is made into (Build, Cap, Summarise) is build.rs; the frame sources
// are capture.rs; the game / machine / cues are games.rs; the stored run is store.rs.
//
// One benchmark at a time. Its own thread ticks four times a second and moves it on; frames arrive on the source's thread. Everything
// the UI reads is set under the state lock and copied out by `snapshot`. Only the bench thread starts or stops the frame source, except
// `dispose`, which first stops the bench thread.
//
// PORT-NOTE (threading): C# guarded some fields with `sync` and left the rest to the bench thread. Here all of them live in one `State`
// under one Mutex, locked by `tick` for one step at a time. Nothing that can block for long runs under it: the source is opened and
// closed through its own Mutex outside the state lock (stopping PresentMon can take seconds and its reader thread needs the state
// lock to finish), the fan reading is made before the step (`refresh_fans`), and the callbacks (`Changed`, `Finished`, `EndedEarly`) are
// only called with the lock released.
// PORT-NOTE: C# `Tick` returned from a dozen places having called End/Lock/Finish under no lock; the step here returns an `Act` that
// `tick` carries out after releasing the lock.
// PORT-NOTE: `Pose` (screenshot aid, simulated build only) draws its made-up numbers from a small xorshift, not System.Random(11):
// the same kind of numbers, not the same ones.

use super::build::{self, BuildInput};
use super::capture::{self, FrameSource, PresentMon, PresentMonSource, SimSource, Sink};
use super::games::{Cues, Games, Handle, Hwnd, Machine};
use super::model::FrameRow;
use super::store::{BenchRun, BenchSample, RunStore};
use crate::engine::{Engine, MODE_NAMES};
use crate::log;
use crate::sensors::SensorSnapshot;
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchPhase {
    Idle,
    Fetching,
    Waiting,
    Warming,
    Countdown,
    Measuring,
    Finishing,
}

pub const WARM_NAMES: [&str; 3] = ["auto", "2:00", "skip"];
pub const MEASURE_NAMES: [&str; 3] = ["0:30", "1:00", "3:00"];
pub const MEASURE_SECS: [i32; 3] = [30, 60, 180];
const WARM_CAP: f64 = 300.0;
const WARM_FIXED: f64 = 120.0;
const WARM_MIN: f64 = 60.0;
const COUNTDOWN_SEC: f64 = 4.0;
const LOCK_SEC: i32 = 3; // the pill leaves 2 s before the count ends
const MIN_ROWS: i32 = 10; // frames a second the game in front must draw, three seconds running, to be locked on
const SETTLED_SLOPE: f64 = 1.0; // degrees a minute, either way
const WAIT_LIMIT_SEC: f64 = 600.0;
const PAUSED_LIMIT_SEC: f64 = 300.0;
const FINISH_TAIL: f64 = 2.5; // PresentMon prints a row once the frame is on screen; late rows arrive up to ~2 s after
const RESUME_SETTLE: f64 = 1.0; // seconds after coming back to the game before frames count again

fn own_pid() -> i32 {
    std::process::id() as i32
}

/// The power line now, read directly: a run can start before the first sensor snapshot exists.
fn on_ac() -> bool {
    !crate::power::on_battery()
}

fn signed1(v: f64) -> String {
    if v < 0.0 { format!("-{:.1}", v.abs()) } else { format!("+{:.1}", v) }
}

/// Copy of the visible state, taken under the lock.
#[derive(Clone, Debug)]
pub struct BenchView {
    pub phase: BenchPhase,
    pub error: String,
    pub game: String,
    pub exe: String,
    pub paused: bool,
    pub guard_fired: bool,
    pub window: Hwnd,
    pub warm_sec: f64,
    pub measured_sec: f64,
    pub count_left: f64,
    pub warm_slope: f64,
    pub live_fps: f64,
    pub warm_choice: i32,
    pub measure_choice: i32,
    pub measure_target: i32,
    pub frames: usize,
    /// The setup the run will be saved with (SameSetup), as far as it is known.
    pub mode: i32,
    pub res_w: i32,
    pub res_h: i32,
    pub on_ac: bool,
    pub warm_temps: Vec<f64>,
    pub live: Vec<BenchSample>,
}

struct State {
    // ---- read by the UI ----
    phase: BenchPhase,
    error: String,
    paused: bool,
    game: String,
    exe: String,
    pid: i32,
    window: Hwnd,
    warm_sec: f64,
    measured_sec: f64,
    count_left: f64,
    warm_slope: f64,
    live_fps: f64,
    warm_choice: i32,
    measure_choice: i32,
    warm_temps: Vec<f64>,
    live: Vec<BenchSample>,
    guard_fired: bool,
    // ---- input ----
    sensors: Option<SensorSnapshot>,
    // ---- run state ----
    proc: Handle,
    start_mode: i32,
    started_utc: i64,
    start_on_ac: bool,
    phase_since: f64,
    last_tick: f64, // seconds on the monotonic clock (capture::mono), never the wall clock
    rows_by_pid: HashMap<i32, i32>, // waiting: rows each process drew this second
    stems: HashMap<i32, String>,    // pid -> exe name, for one wait only (pids are reused)
    candidate: i32,
    streak: i32,
    second_start: f64,
    frames: Vec<FrameRow>, // the game's rows from the countdown on
    frames_this_second: i32,
    spans: Vec<[i64; 2]>, // measured spans, QPC [start, end)
    open_at: i64,         // start of the span in progress, 0 = none
    resume_at: i64,       // the game came back; counting starts here
    closed_sec: f64,      // seconds in closed spans
    paused_since: f64,    // -1 = not paused
    finish_at: f64,
    fan1: i32,
    fan2: i32,
    fan_read: f64,
    sample_from: i64, // QPC where the next sample's window starts
    sample_t: f64,
    keep_reason: Option<String>,
    wait_log: String,
    wait_log_at: f64,
    res_w: i32, // what the game draws at, the last good reading while it was in front
    res_h: i32,
    hz: i32,
    pose_no_tool: bool,
}

impl State {
    fn new(warm: i32, measure: i32) -> State {
        State {
            phase: BenchPhase::Idle,
            error: String::new(),
            paused: false,
            game: String::new(),
            exe: String::new(),
            pid: 0,
            window: 0,
            warm_sec: 0.0,
            measured_sec: 0.0,
            count_left: 0.0,
            warm_slope: f64::NAN,
            live_fps: f64::NAN,
            warm_choice: warm.clamp(0, 2),
            measure_choice: measure.clamp(0, 2),
            warm_temps: Vec::new(),
            live: Vec::new(),
            guard_fired: false,
            sensors: None,
            proc: 0,
            start_mode: 0,
            started_utc: 0,
            start_on_ac: true,
            phase_since: 0.0,
            last_tick: 0.0,
            rows_by_pid: HashMap::new(),
            stems: HashMap::new(),
            candidate: 0,
            streak: 0,
            second_start: 0.0,
            frames: Vec::new(),
            frames_this_second: 0,
            spans: Vec::new(),
            open_at: 0,
            resume_at: 0,
            closed_sec: 0.0,
            paused_since: -1.0,
            finish_at: 0.0,
            fan1: -1,
            fan2: -1,
            fan_read: -10.0,
            sample_from: 0,
            sample_t: 0.0,
            keep_reason: None,
            wait_log: String::new(),
            wait_log_at: 0.0,
            res_w: 0,
            res_h: 0,
            hz: 0,
            pose_no_tool: false,
        }
    }

    fn target(&self) -> i32 {
        MEASURE_SECS[self.measure_choice.clamp(0, 2) as usize]
    }

    fn reset(&mut self) {
        self.pid = 0;
        self.game.clear();
        self.exe.clear();
        self.window = 0;
        self.paused = false;
        self.warm_sec = 0.0;
        self.measured_sec = 0.0;
        self.count_left = 0.0;
        self.warm_slope = f64::NAN;
        self.live_fps = f64::NAN;
        self.warm_temps.clear();
        self.live.clear();
        self.frames.clear();
        self.spans.clear();
        self.rows_by_pid.clear();
        self.stems.clear();
        self.open_at = 0;
        self.resume_at = 0;
        self.closed_sec = 0.0;
        self.candidate = 0;
        self.streak = 0;
        self.frames_this_second = 0;
        self.guard_fired = false;
        self.paused_since = -1.0;
        self.sample_t = 0.0;
        self.keep_reason = None;
        self.res_w = 0;
        self.res_h = 0;
        self.hz = 0;
        self.sample_from = 0;
        let n = capture::mono();
        self.second_start = n;
        self.last_tick = n;
    }

    /// CPU temperature trend over the last minute of warm-up, degrees a minute, by least squares. NaN until there is a minute of it,
    /// or without a temperature to read.
    fn slope(&self) -> f64 {
        if self.warm_temps.len() < 60 {
            return f64::NAN;
        }
        let y = &self.warm_temps[self.warm_temps.len() - 60..];
        let (mut sx, mut sy, mut sxx, mut sxy, mut n) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0usize);
        for (i, v) in y.iter().enumerate() {
            if v.is_nan() {
                continue;
            }
            let x = i as f64;
            sx += x;
            sy += *v;
            sxx += x * x;
            sxy += x * *v;
            n += 1;
        }
        if n < 30 {
            return f64::NAN;
        }
        let nf = n as f64;
        let den = nf * sxx - sx * sx;
        if den <= 0.0 { f64::NAN } else { (nf * sxy - sx * sy) / den * 60.0 }
    }

    /// The game's size and its screen's refresh rate, while it is in front: read later, the window may be gone or minimised, and an
    /// exclusive-fullscreen game's own mode with it.
    fn read_display(&mut self) {
        let w = self.window;
        if w == 0 {
            return;
        }
        let (cw, ch) = Games::client_size(w);
        if cw > 0 && ch > 0 {
            self.res_w = cw;
            self.res_h = ch;
        }
        if let Some((_, r)) = Games::monitor(w) {
            if r > 0 {
                self.hz = r;
            }
        }
    }

    /// One sample for the QPC window [q0, q1): the sensors as they are now, the fans as last read (`refresh_fans`), and a live FPS from
    /// rows that arrived meanwhile (build replaces it with the frames drawn inside the window).
    fn sample(&mut self, snap: &Option<SensorSnapshot>, q0: i64, q1: i64) {
        let span = (q1 - q0) as f64 / capture::qpc_freq() as f64;
        let mut b = BenchSample::new();
        b.q0 = q0;
        b.q1 = q1;
        self.sample_from = q1;
        b.t = self.sample_t;
        b.fps = self.frames_this_second as f64 / span;
        self.frames_this_second = 0;
        self.live_fps = b.fps;
        self.sample_t += span;
        if let Some(sn) = snap {
            b.cpu_t = sn.cpu_temp;
            b.gpu_t = sn.gpu_temp;
            b.cpu_w = sn.cpu_watts;
            b.gpu_w = sn.gpu_watts;
            b.cpu_mhz = sn.cpu_mhz;
            b.gpu_load = sn.gpu_load;
            b.gpu_mhz = sn.gpu_mhz;
            b.limits_known = sn.gpu_limits != u64::MAX;
            b.power_limited = b.limits_known && (sn.gpu_limits & 0x84) != 0; // SwPowerCap | HwPowerBrakeSlowdown
        }
        b.fan1 = self.fan1;
        b.fan2 = self.fan2;
        self.live.push(b);
    }
}

/// What a step decided to do once the state lock is released.
enum Act {
    None,
    End(String, bool),
    Lock(i32, Hwnd),
    Finish(Option<String>),
}

struct Out {
    raise: bool,
    act: Act,
}

type Job = Box<dyn FnOnce(&Core) + Send>;
type ChangedFn = Arc<dyn Fn() + Send + Sync>;
type FinishedFn = Arc<dyn Fn(BenchRun) + Send + Sync>;
type EndedFn = Arc<dyn Fn(&str) + Send + Sync>;

struct Core {
    e: Arc<Engine>,
    sim: bool,
    me: Weak<Core>,
    st: Mutex<State>,
    /// The frame source: touched only by the bench thread (and `dispose` after it has stopped), never under `st`.
    source: Mutex<Option<Box<dyn FrameSource>>>,
    posted: Mutex<VecDeque<Job>>,
    wake: (Mutex<bool>, Condvar),
    disposed: AtomicBool,
    quiet: AtomicBool, // finishing at exit: no sound
    worker: Mutex<Option<thread::JoinHandle<()>>>,
    on_changed: Mutex<Option<ChangedFn>>,
    on_finished: Mutex<Option<FinishedFn>>,
    on_ended_early: Mutex<Option<EndedFn>>,
}

/// One benchmark at a time (see the header).
pub struct Bench {
    core: Arc<Core>,
}

impl Bench {
    pub fn new(e: Arc<Engine>, simulated: bool) -> Bench {
        let (warm, measure) = {
            let s = e.sg();
            (s.bench_warm, s.bench_measure)
        };
        let core = Arc::new_cyclic(|me| Core {
            e,
            sim: simulated,
            me: me.clone(),
            st: Mutex::new(State::new(warm, measure)),
            source: Mutex::new(None),
            posted: Mutex::new(VecDeque::new()),
            wake: (Mutex::new(false), Condvar::new()),
            disposed: AtomicBool::new(false),
            quiet: AtomicBool::new(false),
            worker: Mutex::new(None),
            on_changed: Mutex::new(None),
            on_finished: Mutex::new(None),
            on_ended_early: Mutex::new(None),
        });
        // A session left behind by a crash keeps tracing every present on the machine until a reboot. Ours has a name of its own, so
        // ending it at start is safe and costs one call.
        if !simulated {
            let _ = thread::Builder::new().name("etw-cleanup".to_string()).spawn(|| {
                capture::etw_stop(PresentMon::SESSION, true);
            });
        }
        Bench { core }
    }

    /// Something visible moved; called on the bench thread.
    pub fn on_changed(&self, f: impl Fn() + Send + Sync + 'static) {
        *lock_opt(&self.core.on_changed) = Some(Arc::new(f));
    }
    /// A run was kept; called on the bench thread.
    pub fn on_finished(&self, f: impl Fn(BenchRun) + Send + Sync + 'static) {
        *lock_opt(&self.core.on_finished) = Some(Arc::new(f));
    }
    /// A run ended without a result, and why; called on the bench thread.
    pub fn on_ended_early(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *lock_opt(&self.core.on_ended_early) = Some(Arc::new(f));
    }

    /// The latest sensor snapshot, set by the UI from `Sensors.Updated`.
    pub fn feed(&self, s: SensorSnapshot) {
        self.core.lock().sensors = Some(s);
    }

    /// A run is under way. Not a download: the hotkey and the sensor rate only care about runs.
    pub fn running(&self) -> bool {
        let p = self.core.lock().phase;
        p != BenchPhase::Idle && p != BenchPhase::Fetching
    }
    /// Reading the sensors: warming up (CPU temperature) to the end of measuring. Waiting reads nothing.
    pub fn sampling(&self) -> bool {
        matches!(self.core.lock().phase, BenchPhase::Warming | BenchPhase::Countdown | BenchPhase::Measuring | BenchPhase::Finishing)
    }
    pub fn tool_ready(&self) -> bool {
        let no_tool = self.core.lock().pose_no_tool;
        (self.core.sim && !no_tool) || PresentMon::downloaded()
    }
    pub fn measure_target(&self) -> i32 {
        self.core.lock().target()
    }

    /// Screenshot aid for the simulated build (--page bench --bench-state x): put the run in one state with made-up numbers, without
    /// waiting for it. Never on real hardware.
    pub fn pose(&self, state: &str) {
        if !self.core.sim {
            return;
        }
        let mut rng = Rng::new(11);
        let mut s = self.core.lock();
        s.reset();
        s.pose_no_tool = state == "first";
        if state == "first" || state == "ready" || state.starts_with("result") || state == "runs" || state.starts_with("share") {
            return;
        }
        s.game = "Cyberpunk 2077".to_string();
        s.exe = "Cyberpunk2077".to_string();
        s.pid = own_pid();
        s.measure_choice = 2;
        if state == "waiting" {
            s.phase = BenchPhase::Waiting;
            s.game.clear();
            return;
        }
        for i in 0..138 {
            let t = 48.0 + 36.0 * (1.0 - (-(i as f64) / 40.0).exp()) + (rng.next() - 0.5) * 1.4;
            s.warm_temps.push(t);
        }
        s.warm_sec = 138.0;
        s.live_fps = 87.0;
        if state == "warming" {
            s.phase = BenchPhase::Warming;
            s.warm_slope = 0.6;
            return;
        }
        s.warm_sec = 220.0;
        s.phase = BenchPhase::Measuring;
        s.paused = state == "paused";
        let q = capture::qpc();
        s.spans.push([q - 1, q + 1]);
        for i in 0..72 {
            let b = BenchSample {
                t: i as f64,
                fps: 87.0 + (rng.next() - 0.5) * 11.0 - if rng.next() < 0.04 { 20.0 } else { 0.0 },
                cpu_t: 84.0 + (rng.next() - 0.5) * 5.0,
                gpu_t: 76.0 + rng.next() * 2.0,
                cpu_w: 38.0 + (rng.next() - 0.5) * 6.0,
                gpu_w: 105.0 + (rng.next() - 0.5) * 6.0,
                cpu_mhz: 4200.0 + (rng.next() - 0.5) * 200.0,
                gpu_load: 96.0 + (rng.next() - 0.5) * 6.0,
                gpu_mhz: 2100.0,
                fan1: 49,
                fan2: 51,
                ..BenchSample::new()
            };
            s.live.push(b);
            for _ in 0..87 {
                let ms = 11.5 + (rng.next() + rng.next() + rng.next() - 1.5) * 1.6 + if rng.next() < 0.004 { 30.0 } else { 0.0 };
                s.frames.push(FrameRow { pid: own_pid(), qpc: q, ms, displayed: true, display_ms: 11.5, swap: 1, mode: 2 });
            }
        }
        s.measured_sec = 72.0;
    }

    pub fn set_choices(&self, warm: i32, measure: i32) {
        self.set_choices_persist(warm, measure, true);
    }
    /// persist false: this run only (the self-test), the owner's saved choices untouched.
    pub fn set_choices_persist(&self, warm: i32, measure: i32, persist: bool) {
        {
            let mut s = self.core.lock();
            s.warm_choice = warm;
            s.measure_choice = measure;
        }
        if persist {
            let mut set = self.core.e.sg();
            set.bench_warm = warm;
            set.bench_measure = measure;
            set.save();
        }
        self.core.raise();
    }

    /// Download PresentMon on a thread of its own. The UI shows Fetching, then Idle with Error on failure.
    pub fn fetch(&self) {
        {
            let mut s = self.core.lock();
            if s.phase != BenchPhase::Idle {
                return;
            }
            s.phase = BenchPhase::Fetching;
            s.error.clear();
        }
        self.core.raise();
        let core = self.core.clone();
        let _ = thread::Builder::new().name("presentmon-fetch".to_string()).spawn(move || {
            let mut err = String::new();
            if let Err(e) = PresentMon::fetch() {
                log::write(&format!("PresentMon download failed: {e}"));
                err = e;
            }
            {
                let mut s = core.lock();
                if s.phase == BenchPhase::Fetching {
                    s.phase = BenchPhase::Idle;
                    s.error = if err.is_empty() { String::new() } else { format!("Download failed: {err}") };
                }
            }
            core.raise();
        });
    }

    /// Start waiting for a game. False (and `error` set in the view) when it cannot.
    pub fn start(&self) -> bool {
        {
            let mut s = self.core.lock();
            if s.phase != BenchPhase::Idle || self.core.disposed.load(Ordering::SeqCst) {
                return false;
            }
            s.error.clear();
            if !self.core.sim && !PresentMon::downloaded() {
                s.error = "PresentMon is not downloaded".to_string();
                return false;
            }
            s.reset();
            s.phase = BenchPhase::Waiting;
            s.phase_since = capture::mono();
        }
        // The source is started on the bench thread like every later change to it, so no two threads ever hold it at once.
        self.core.post(|c| match c.open_source(0) {
            Err(err) => {
                {
                    let mut s = c.lock();
                    if s.phase == BenchPhase::Waiting {
                        s.phase = BenchPhase::Idle;
                        s.error = err;
                    }
                }
                c.fire_ended("capture failed");
                c.raise();
            }
            Ok(()) => {
                let (w, m) = {
                    let s = c.lock();
                    (s.warm_choice.clamp(0, 2) as usize, s.measure_choice.clamp(0, 2) as usize)
                };
                log::write(&format!("benchmark: waiting for a game (warm up {}, measure {})", WARM_NAMES[w], MEASURE_NAMES[m]));
            }
        });
        let _ = thread::Builder::new().name("machine-info".to_string()).spawn(Machine::read);
        self.core.raise();
        true
    }

    /// The Stop button and the hotkey: a run past half its measuring time is kept, anything earlier is dropped.
    pub fn stop(&self) {
        self.core.post(|c| c.end("stopped", true));
    }

    /// Warm-up is long enough: go to the countdown now.
    pub fn skip_warm(&self) {
        self.core.post(|c| {
            {
                let mut s = c.lock();
                if s.phase == BenchPhase::Warming {
                    s.phase = BenchPhase::Countdown;
                    s.count_left = COUNTDOWN_SEC;
                    s.phase_since = capture::mono();
                }
            }
            c.raise();
        });
    }

    /// The frame times measured so far, inside the measured spans, for the live view.
    pub fn frame_times(&self) -> Vec<f64> {
        let s = self.core.lock();
        let mut ft = Vec::new();
        for r in &s.frames {
            let inside = (s.open_at != 0 && r.qpc >= s.open_at) || s.spans.iter().any(|sp| r.qpc >= sp[0] && r.qpc < sp[1]);
            if inside {
                ft.push(r.ms);
            }
        }
        ft
    }

    /// Copy of the visible state, taken under the lock.
    pub fn snapshot(&self) -> BenchView {
        let s = self.core.lock();
        BenchView {
            phase: s.phase,
            error: s.error.clone(),
            game: s.game.clone(),
            exe: s.exe.clone(),
            paused: s.paused,
            guard_fired: s.guard_fired,
            window: s.window,
            warm_sec: s.warm_sec,
            measured_sec: s.measured_sec,
            count_left: s.count_left,
            warm_slope: s.warm_slope,
            live_fps: s.live_fps,
            warm_choice: s.warm_choice,
            measure_choice: s.measure_choice,
            measure_target: s.target(),
            frames: s.frames.len(),
            mode: s.start_mode,
            res_w: s.res_w,
            res_h: s.res_h,
            on_ac: s.start_on_ac,
            warm_temps: s.warm_temps.clone(),
            live: s.live.clone(),
        }
    }

    /// Stop the bench thread first, so nothing starts a capture behind this, then stop what it had.
    pub fn dispose(&self) {
        self.core.dispose();
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.core.dispose();
    }
}

fn lock_opt<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A tiny xorshift64 for `pose`.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(0x9E37_79B9_7F4A_7C15 ^ seed)
    }
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock_opt(&self.st)
    }

    fn raise(&self) {
        let h = lock_opt(&self.on_changed).clone();
        if let Some(h) = h {
            if catch_unwind(AssertUnwindSafe(|| h())).is_err() {
                log::write("bench changed: the handler panicked");
            }
        }
    }
    fn fire_ended(&self, reason: &str) {
        let h = lock_opt(&self.on_ended_early).clone();
        if let Some(h) = h {
            let _ = catch_unwind(AssertUnwindSafe(|| h(reason)));
        }
    }
    fn fire_finished(&self, run: BenchRun) {
        let h = lock_opt(&self.on_finished).clone();
        if let Some(h) = h {
            let _ = catch_unwind(AssertUnwindSafe(|| h(run)));
        }
    }

    // ---------- the worker ----------
    fn post(&self, job: impl FnOnce(&Core) + Send + 'static) {
        lock_opt(&self.posted).push_back(Box::new(job));
        self.ensure_worker();
        self.wake_set();
    }

    fn ensure_worker(&self) {
        let mut w = lock_opt(&self.worker);
        if w.is_some() || self.disposed.load(Ordering::SeqCst) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        *w = thread::Builder::new().name("bench".to_string()).spawn(move || me.run_loop()).ok();
    }

    fn wake_set(&self) {
        *lock_opt(&self.wake.0) = true;
        self.wake.1.notify_all();
    }
    fn wake_reset(&self) {
        *lock_opt(&self.wake.0) = false;
    }
    /// None = until set.
    fn wake_wait(&self, ms: Option<u64>) {
        let g = lock_opt(&self.wake.0);
        match ms {
            Some(ms) => {
                let _ = self.wake.1.wait_timeout_while(g, Duration::from_millis(ms), |set| !*set);
            }
            None => {
                drop(self.wake.1.wait_while(g, |set| !*set));
            }
        }
    }

    fn run_loop(&self) {
        while !self.disposed.load(Ordering::SeqCst) {
            self.wake_reset();
            loop {
                let job = lock_opt(&self.posted).pop_front();
                let Some(job) = job else { break };
                if self.disposed.load(Ordering::SeqCst) {
                    break;
                }
                if catch_unwind(AssertUnwindSafe(|| job(self))).is_err() {
                    log::write("bench: a posted job panicked");
                }
            }
            if self.disposed.load(Ordering::SeqCst) {
                break;
            }
            if catch_unwind(AssertUnwindSafe(|| self.tick())).is_err() {
                log::write("bench tick: panicked");
                self.end("error: internal error", false);
            }
            let ph = self.lock().phase;
            // Idle: nothing to tick, so no wakeups at all until Start, Stop or Dispose posts or sets the event
            self.wake_wait(if ph == BenchPhase::Idle || ph == BenchPhase::Fetching { None } else { Some(250) });
        }
        // Measuring was complete and only its tail was running out: that run is whole, so keep it
        let (finishing, keep) = {
            let s = self.lock();
            (s.phase == BenchPhase::Finishing, s.keep_reason.clone())
        };
        if finishing {
            self.quiet.store(true, Ordering::SeqCst);
            self.finish(keep);
        }
    }

    // ---------- the source ----------
    fn open_source(&self, pid: i32) -> Result<(), String> {
        self.close_source();
        if self.disposed.load(Ordering::SeqCst) {
            return Err(String::new());
        }
        let me = self.me.clone();
        let sink: Sink = Arc::new(move |r: FrameRow| {
            if let Some(c) = me.upgrade() {
                c.on_row(r);
            }
        });
        let src: Box<dyn FrameSource> = if self.sim { Box::new(SimSource::new(own_pid(), sink)) } else { Box::new(PresentMonSource::start(pid, sink)?) };
        *lock_opt(&self.source) = Some(src);
        Ok(())
    }

    fn close_source(&self) {
        let taken = lock_opt(&self.source).take();
        if let Some(mut s) = taken {
            s.detach();
            s.stop();
        }
    }

    fn close_proc(&self) {
        let h = std::mem::take(&mut self.lock().proc);
        Games::close_handle(h);
    }

    /// A row from the frame source's thread.
    fn on_row(&self, r: FrameRow) {
        let mut s = self.lock();
        if s.phase == BenchPhase::Waiting {
            *s.rows_by_pid.entry(r.pid).or_insert(0) += 1;
            return;
        }
        if s.pid == 0 || r.pid != s.pid {
            return;
        }
        if matches!(s.phase, BenchPhase::Warming | BenchPhase::Countdown | BenchPhase::Measuring | BenchPhase::Finishing) {
            s.frames_this_second += 1;
            // Only what can fall in a measured span: an open one, or the one just closed (rows arrive late). Paused minutes of a game
            // still rendering behind the desktop would otherwise pile up unused.
            let in_span = s.open_at != 0 || (s.resume_at != 0 && r.qpc >= s.resume_at) || s.spans.last().is_some_and(|sp| r.qpc < sp[1]);
            if s.phase != BenchPhase::Warming && s.phase != BenchPhase::Countdown && in_span {
                s.frames.push(r);
            }
        }
    }

    /// The fan levels for the samples. Read here, outside the state lock: every BIOS call runs firmware code (see the #72 note in
    /// the engine) and it would run inside the measured time, so it is the engine's recent reading when there is one, and a read of our
    /// own only when nothing recent is there, at most every 10 s.
    fn refresh_fans(&self) {
        let (measuring, fan_read) = {
            let s = self.lock();
            (s.phase == BenchPhase::Measuring, s.fan_read)
        };
        if !measuring {
            return;
        }
        if let Some(l) = self.e.recent_fan_levels(12.0) {
            let mut s = self.lock();
            s.fan1 = l[0];
            s.fan2 = l[1];
            return;
        }
        if capture::mono() - fan_read >= 10.0 {
            self.lock().fan_read = capture::mono();
            if let Ok(lv) = self.e.hw.get_fan_levels() {
                {
                    let mut s = self.lock();
                    s.fan1 = lv[0];
                    s.fan2 = lv[1];
                }
                self.e.note_fan_levels(lv);
            }
        }
    }

    // ---------- the tick ----------
    fn tick(&self) {
        self.refresh_fans();
        let src = lock_opt(&self.source).as_ref().map(|s| (s.ended(), s.why()));
        let out = {
            let mut s = self.lock();
            self.step(&mut s, src)
        };
        match out.act {
            Act::None => {}
            Act::End(reason, keep) => self.end(&reason, keep),
            Act::Lock(pid, root) => self.lock_game(pid, root),
            Act::Finish(k) => self.finish(k),
        }
        if out.raise {
            self.raise();
        }
    }

    fn step(&self, s: &mut State, src: Option<(bool, String)>) -> Out {
        let mut out = Out { raise: false, act: Act::None };
        let ph = s.phase;
        if ph == BenchPhase::Idle || ph == BenchPhase::Fetching {
            return out;
        }
        let now = capture::mono();
        let mut second = now - s.second_start >= 1.0;
        let dt = (now - s.last_tick).clamp(0.0, 2.0);
        s.last_tick = now;

        if ph == BenchPhase::Waiting {
            let Some((ended, why)) = src else { return out }; // the start is still on its way through the queue
            // A capture that died says why now, instead of ten minutes of "waiting for a game".
            if ended {
                out.act = Act::End(format!("capture failed: {why}"), false);
                return out;
            }
            if now - s.phase_since > WAIT_LIMIT_SEC {
                out.act = Act::End("no game found".to_string(), false);
                return out;
            }
            if !second {
                return out;
            }
            s.second_start = now;
            let counts: HashMap<i32, i32> = std::mem::take(&mut s.rows_by_pid);
            let (fg, root) = if self.sim { (own_pid(), 0) } else { Games::foreground() };
            let drawing = fg > 0 && counts.get(&fg).is_some_and(|r| *r >= MIN_ROWS);
            let eligible = self.sim || (fg > 0 && fg != own_pid() && !Games::denied(&Games::stem(fg, &mut s.stems)));
            if drawing && eligible {
                s.streak = if fg == s.candidate { s.streak + 1 } else { 1 };
                s.candidate = fg;
            } else {
                s.streak = 0;
                s.candidate = 0;
            }
            // What the wait sees, when it changes: the window in front and whatever is drawing. Without this, "it never started"
            // leaves nothing to go on.
            if now - s.wait_log_at >= 5.0 {
                let mut top: Vec<(i32, i32)> = counts.iter().map(|(k, v)| (*k, *v)).collect();
                top.sort_by(|a, b| b.1.cmp(&a.1));
                let mut sb = String::new();
                for (i, (pid, n)) in top.iter().take(4).enumerate() {
                    if i > 0 {
                        sb.push_str(", ");
                    }
                    let name = if self.sim { "sim".to_string() } else { Games::stem(*pid, &mut s.stems) };
                    sb.push_str(&format!("{name} {n}"));
                }
                let fr = counts.get(&fg).copied().unwrap_or(0);
                let front = if fg > 0 {
                    let name = if self.sim { "sim".to_string() } else { Games::stem(fg, &mut s.stems) };
                    format!("{name} {fr}/s{}", if eligible { "" } else { " (not a game)" })
                } else {
                    "none".to_string()
                };
                let line = format!("front {front}; drawing: {}", if sb.is_empty() { "nothing" } else { sb.as_str() });
                if line != s.wait_log {
                    log::write(&format!("benchmark waiting: {line}"));
                    s.wait_log = line;
                }
                s.wait_log_at = now;
            }
            if s.streak >= LOCK_SEC {
                out.act = Act::Lock(fg, root);
            }
            return out;
        }

        // ---- a game is locked from here on ----
        if ph == BenchPhase::Finishing {
            if now >= s.finish_at {
                out.act = Act::Finish(s.keep_reason.clone());
            }
            return out;
        }
        if !self.sim && s.proc != 0 && Games::wait_for(s.proc, 0) == 0 {
            out.act = Act::End("game closed".to_string(), true);
            return out;
        }
        if matches!(&src, Some((true, _))) {
            out.act = Act::End("capture stopped".to_string(), true);
            return out;
        }
        if self.e.mode_index() != s.start_mode {
            out.act = Act::End("mode changed".to_string(), false);
            return out;
        }
        let snap = s.sensors.clone();
        if on_ac() != s.start_on_ac {
            let why = if s.start_on_ac { "charger unplugged" } else { "charger plugged in" };
            out.act = Act::End(why.to_string(), false);
            return out;
        }

        let (fg_now, _) = if self.sim { (s.pid, 0) } else { Games::foreground() };
        let front = fg_now == s.pid;
        let q = capture::qpc();
        let f = capture::qpc_freq();
        let ff = f as f64;
        let target = s.target() as f64;
        if front && second && !self.sim {
            s.read_display();
        }

        // pause and resume
        if !front {
            if s.paused_since < 0.0 {
                s.paused_since = now;
                if ph == BenchPhase::Measuring && s.open_at != 0 {
                    // never past the target: a pause that lands on the last tick does not add frames beyond it
                    let end = q.min(s.open_at + ((target - s.closed_sec) * ff) as i64);
                    let from = s.sample_from;
                    if (end - from) as f64 >= 0.5 * ff {
                        s.sample(&snap, from, end);
                    }
                    let open = s.open_at;
                    s.spans.push([open, end]);
                    s.closed_sec += (end - open) as f64 / ff;
                    s.open_at = 0;
                }
                s.resume_at = 0;
                s.paused = true;
                out.raise = true;
            } else if now - s.paused_since > PAUSED_LIMIT_SEC {
                out.act = Act::End("paused too long".to_string(), true);
                return out;
            }
        } else if s.paused_since >= 0.0 {
            s.paused_since = -1.0;
            s.resume_at = q + (RESUME_SETTLE * ff) as i64;
            // Coming back into the countdown gets the same settle as coming back into the measuring: the switch back (and an
            // exclusive-fullscreen mode change) must not be the first thing measured.
            if ph == BenchPhase::Countdown {
                s.count_left = s.count_left.max(RESUME_SETTLE);
            }
            s.paused = false;
            out.raise = true;
        }

        if ph == BenchPhase::Warming {
            if front {
                s.warm_sec += dt;
            }
            if second {
                s.second_start = now;
                let fps = s.frames_this_second as f64;
                s.frames_this_second = 0;
                s.live_fps = fps;
                if front {
                    if let Some(sn) = &snap {
                        s.warm_temps.push(sn.cpu_temp);
                        if s.warm_temps.len() > 600 {
                            s.warm_temps.remove(0);
                        }
                    }
                }
                s.warm_slope = s.slope();
                out.raise = true;
            }
            // Settled means still, either way: a CPU cooling fast after a loading screen is not settled either.
            let slope = s.warm_slope;
            let done = s.warm_choice == 2
                || (s.warm_choice == 1 && s.warm_sec >= WARM_FIXED)
                || (s.warm_choice == 0
                    && (s.warm_sec >= WARM_CAP
                        || (s.warm_sec >= WARM_MIN && !slope.is_nan() && slope.abs() < SETTLED_SLOPE)
                        || (s.warm_sec >= 2.0 * WARM_MIN && slope.is_nan())));
            if done {
                s.phase = BenchPhase::Countdown;
                s.count_left = COUNTDOWN_SEC;
                let trend = if slope.is_nan() { String::new() } else { format!(", CPU {} deg/min", signed1(slope)) };
                log::write(&format!("benchmark: warmed up after {:.0} s{trend}", s.warm_sec));
                out.raise = true;
            }
            return out;
        }

        if ph == BenchPhase::Countdown {
            if front {
                s.count_left -= dt;
            }
            if second {
                s.second_start = now;
                s.live_fps = s.frames_this_second as f64;
                s.frames_this_second = 0;
                out.raise = true;
            }
            if s.count_left <= 0.0 && front {
                if !self.sim {
                    s.read_display();
                }
                s.phase = BenchPhase::Measuring;
                s.open_at = q;
                s.frames.clear();
                s.frames_this_second = 0;
                s.second_start = now;
                s.sample_t = 0.0;
                s.sample_from = q;
                Cues::start();
                let at = if s.res_w > 0 { format!(" at {}x{}", s.res_w, s.res_h) } else { String::new() };
                let hz = if s.hz > 0 { format!(" {} Hz", s.hz) } else { String::new() };
                log::write(&format!("benchmark: measuring {} of {}{at}{hz}", MEASURE_NAMES[s.measure_choice.clamp(0, 2) as usize], s.game));
                out.raise = true;
            }
            return out;
        }

        // ---- measuring ----
        if front && s.open_at == 0 && s.resume_at != 0 && q >= s.resume_at {
            s.open_at = s.resume_at;
            s.sample_from = s.resume_at;
            s.resume_at = 0;
            s.frames_this_second = 0;
            s.second_start = now;
            second = false;
        }
        if self.e.guard_active.load(Ordering::SeqCst) && s.open_at != 0 {
            s.guard_fired = true;
        }
        let measured = s.closed_sec + if s.open_at != 0 { (q - s.open_at) as f64 / ff } else { 0.0 };
        s.measured_sec = measured.min(target);
        if second {
            s.second_start = now;
            let until = if s.open_at != 0 { q.min(s.open_at + ((target - s.closed_sec) * ff) as i64) } else { 0 };
            let from = s.sample_from;
            if s.open_at != 0 && (until - from) as f64 >= 0.5 * ff {
                s.sample(&snap, from, until);
                out.raise = true;
            }
        }
        if measured >= target - 1e-6 {
            if s.open_at != 0 {
                let end = s.open_at + ((target - s.closed_sec) * ff) as i64;
                let from = s.sample_from;
                if (end - from) as f64 >= 0.5 * ff {
                    s.sample(&snap, from, end);
                }
                let open = s.open_at;
                s.spans.push([open, end]);
                s.open_at = 0;
            }
            s.closed_sec = target;
            s.measured_sec = target;
            s.phase = BenchPhase::Finishing;
            s.finish_at = now + FINISH_TAIL;
            s.keep_reason = None;
            out.raise = true;
        }
        out
    }

    // ---------- locking on, ending, finishing ----------
    fn lock_game(&self, pid: i32, root: Hwnd) {
        let h = if self.sim { 0 } else { Games::open(pid) };
        if !self.sim && h == 0 {
            log::write(&format!("benchmark: could not open pid {pid}; still waiting"));
            self.lock().streak = 0;
            return;
        }
        // The name comes from the handle just opened, not from the wait's cache: that is this process for certain.
        let path = if self.sim { None } else { Games::path_of(h) };
        let stem = if self.sim {
            "Cyberpunk2077".to_string()
        } else if let Some(p) = &path {
            std::path::Path::new(p).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
        } else {
            let mut s = self.lock();
            Games::stem(pid, &mut s.stems)
        };
        if !self.sim && Games::denied(&stem) {
            Games::close_handle(h);
            self.lock().streak = 0;
            return;
        }
        let name = if self.sim { "Cyberpunk 2077".to_string() } else { Games::name(&stem, path.as_deref(), root) };
        let (mode, ac) = (self.e.mode_index(), on_ac());
        {
            let mut s = self.lock();
            s.proc = h;
            s.pid = pid;
            s.exe = stem.clone();
            s.game = name.clone();
            s.window = root;
            s.phase = if s.warm_choice == 2 { BenchPhase::Countdown } else { BenchPhase::Warming };
            s.count_left = COUNTDOWN_SEC;
            s.phase_since = capture::mono();
            s.frames.clear();
            // The run is what happens from here: a mode or a charger changed while waiting is the setup it runs in.
            s.start_mode = mode;
            s.start_on_ac = ac;
            s.started_utc = super::store::now_unix();
        }
        log::write(&format!("benchmark: locked on {stem} (pid {pid}), \"{name}\""));
        // PresentMon again, filtered to this process in the kernel: cheaper, and it ends when the game does.
        if let Err(err) = self.open_source(pid) {
            self.end(&format!("capture failed: {err}"), false);
            return;
        }
        // The restart took a moment the warm-up and the countdown must not count.
        {
            let mut s = self.lock();
            let n = capture::mono();
            s.last_tick = n;
            s.second_start = n;
            if !self.sim {
                s.read_display();
            }
        }
        self.raise();
    }

    /// End the run. keep: a run that measured at least half its time is kept with the reason on it.
    fn end(&self, reason: &str, keep: bool) {
        let (ph, mut measured, target) = {
            let s = self.lock();
            (s.phase, s.measured_sec, s.target() as f64)
        };
        if ph == BenchPhase::Idle || ph == BenchPhase::Fetching {
            return;
        }
        if ph == BenchPhase::Finishing {
            return; // measuring is complete; its tail runs out on its own
        }
        if ph == BenchPhase::Measuring {
            let mut s = self.lock();
            if s.open_at != 0 {
                let ff = capture::qpc_freq() as f64;
                let q = capture::qpc();
                let end = q.min(s.open_at + ((target - s.closed_sec) * ff) as i64);
                let open = s.open_at;
                s.spans.push([open, end]);
                s.closed_sec += (end - open) as f64 / ff;
                s.measured_sec = s.closed_sec;
                measured = s.closed_sec;
                s.open_at = 0;
            }
        }
        log::write(&format!("benchmark: {reason} ({ph:?}, {measured:.0} s measured)"));
        if keep && ph == BenchPhase::Measuring && measured >= target / 2.0 {
            // the frames already on their way still count; PresentMon is stopped by finish
            {
                let mut s = self.lock();
                s.phase = BenchPhase::Finishing;
                s.finish_at = capture::mono() + if reason == "game closed" { 0.5 } else { FINISH_TAIL };
                // A run that already has its full time is a whole run, whatever ended it on the last tick.
                s.keep_reason = if measured >= target - 0.25 { None } else { Some(reason.to_string()) };
            }
            self.raise();
            return;
        }
        self.close_source();
        self.close_proc();
        {
            let mut s = self.lock();
            s.phase = BenchPhase::Idle;
            // a capture that failed keeps its reason for the page (the hash, the signature, the start); others need none
            s.error = reason.strip_prefix("capture failed: ").unwrap_or("").to_string();
            s.frames.clear();
            s.frames.shrink_to_fit();
        }
        let short = match reason.find(':') {
            Some(c) if c > 0 => &reason[..c],
            _ => reason,
        };
        self.fire_ended(short);
        self.raise();
    }

    fn finish(&self, ended_early: Option<String>) {
        self.close_source();
        self.close_proc();
        let run = match catch_unwind(AssertUnwindSafe(|| self.build(ended_early.as_deref().unwrap_or("")))) {
            Ok(r) => r,
            Err(_) => {
                log::write("benchmark result: panicked");
                None
            }
        };
        {
            let mut s = self.lock();
            s.phase = BenchPhase::Idle;
            // a long run's frames are megabytes; the result has what it needs
            s.frames.clear();
            s.frames.shrink_to_fit();
        }
        let Some(mut run) = run else {
            self.fire_ended("too few frames");
            self.raise();
            return;
        };
        if let Err(e) = RunStore::save(&mut run) {
            run.save_error = e.to_string();
            log::write(&format!("benchmark save: {e}"));
        }
        if !self.quiet.load(Ordering::SeqCst) {
            Cues::done();
        }
        self.fire_finished(run);
        self.raise();
    }

    fn build(&self, ended: &str) -> Option<BenchRun> {
        let (board, model, rpm_per_level, fan_ceiling) = {
            let st = self.e.lock();
            (st.board.clone(), st.model.clone(), st.p.rpm_per_level, st.p.curve.ceiling)
        };
        let input = {
            let s = self.lock();
            let mode_index = s.start_mode.clamp(0, 2);
            BuildInput {
                frames: s.frames.clone(),
                spans: s.spans.clone(),
                samples: s.live.clone(),
                exe: s.exe.clone(),
                game: s.game.clone(),
                started: s.started_utc,
                warm_sec: s.warm_sec,
                measured_sec: s.measured_sec,
                measure_target: s.target(),
                guard_fired: s.guard_fired,
                mode_index,
                mode_name: MODE_NAMES[mode_index as usize].to_string(),
                on_ac: s.start_on_ac,
                res_w: s.res_w,
                res_h: s.res_h,
                hz: s.hz,
                ended: ended.to_string(),
                board,
                model,
                rpm_per_level,
                fan_ceiling,
                machine: Machine::get(),
                game_line: self.e.sg().game_line(&s.exe),
                sim: self.sim,
            }
        };
        build::build(input)
    }

    /// Stop the bench thread first, so nothing starts a capture behind this, then stop what it had.
    fn dispose(&self) {
        if self.disposed.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut s = self.lock();
            if !matches!(s.phase, BenchPhase::Idle | BenchPhase::Fetching | BenchPhase::Finishing) {
                log::write("benchmark: NoOmen is closing; run dropped");
                s.phase = BenchPhase::Idle;
            }
        }
        self.disposed.store(true, Ordering::SeqCst);
        self.wake_set();
        let w = lock_opt(&self.worker).take();
        if let Some(h) = w {
            if h.thread().id() != thread::current().id() {
                let t = Instant::now();
                while !h.is_finished() && t.elapsed() < Duration::from_millis(4000) {
                    thread::sleep(Duration::from_millis(10));
                }
                if h.is_finished() {
                    let _ = h.join();
                }
            }
        }
        self.close_source();
        self.close_proc();
    }
}

// PORT-DONE: Bench.cs fully ported (model.rs, store.rs, capture.rs, games.rs, build.rs, run.rs). The UI half is BenchUi.cs (item 8b).
