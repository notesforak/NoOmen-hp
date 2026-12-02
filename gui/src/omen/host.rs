//! Omen engine host (stages S4 to S7).
//!
//! The Ohman engine runs on its OWN thread ("omen-engine"), never on the GPUI
//! thread (the engine's WMI code puts its thread in COM multithreaded mode).
//! The page only reads a copy of the latest state (`snapshot()`) and sends
//! commands (`kill_click`, `arm`, `set_mode`, `set_gain`, `turn_on`).
//!
//! Safety rules kept here:
//!  * Start = probe only: `init_apply(false)`, `no_persist` on. Nothing is
//!    written to the laptop until the owner presses "Take control".
//!  * "Take control" (`Cmd::Arm`) throws the probe engine away and starts a fresh
//!    engine with the normal apply path, exactly like the standalone Ohman start
//!    (heartbeat, thermal guard and fan tick timers run from then on).
//!  * Single writer: refuses to start while ohman.exe holds its mutex, and
//!    holds that mutex itself so ohman.exe cannot start beside it.
//!  * No simulated hardware: not elevated or no HP interface = clear message.
//!  * On exit: if the engine ever applied anything (`ARMED`) the fans are handed
//!    back with `Engine::park()`. Probe-only exit just disposes.
//!  * A panic on the thread is caught and the same teardown runs.
//!  * `omen.off` beside the exe = Omen stays off (written by the kill switch).

use ohman_rs::bios::Bios;
use ohman_rs::engine::settings::{FanMode, Settings};
use ohman_rs::engine::{Engine, HostExtra, HostStatus};
use ohman_rs::hardware::Hardware;
use ohman_rs::lighting::{LightKind, Rgb};
use ohman_rs::ui::keyboard::KeyDef;
use ohman_rs::sensors::{SensorSnapshot, Sensors};
use ohman_rs::{log, meta};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    NotStarted,
    Starting,
    /// Engine runs, probe only, nothing written to the laptop.
    ReadOnly,
    /// "Take control" pressed: the engine is being started with the apply path.
    Arming,
    /// Omen controls the laptop (modes, fans, lighting).
    Active,
    /// Kill switch pressed: resetting, then off.
    Resetting,
    /// Switched off (omen.off exists).
    Off,
    /// Cannot start, with the reason (ohman.exe running, not administrator).
    Blocked(String),
    /// Started but failed, with the reason.
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub state: State,
    pub status: Option<HostStatus>,
    /// Extra Home-page numbers (S12): guard limits, GPU power level, heartbeat, short model.
    pub extra: HostExtra,
    /// The Settings page's values (S13).
    pub set: SetView,
    pub sensors: Option<SensorSnapshot>,
    /// Fan levels x100 rpm, as the firmware reports them.
    pub fans: Option<[i32; 2]>,
    pub ambient: Option<i32>,
    pub mode_index: i32,
    pub mode_name: String,
    pub tdp: i32,
    /// Power gain in watts of the current mode.
    pub gain: i32,
    /// Fan choice of the current mode: 0 Auto, 1 Max, 2 Curve, 3 Manual.
    pub fan_choice: i32,
    /// Manual fan level (both fans).
    pub fan_manual: i32,
    pub fan_manual2: i32,
    /// Curve options of the current mode.
    pub curve_linked: bool,
    pub curve_floor: i32,
    pub curve_ramp: i32,
    pub gpu_curve: Vec<i32>,
    pub eco_cool: bool,
    pub max_back_cool: bool,
    pub max_stop_after: i32,
    pub max_minutes: i32,
    pub max_left: f64,
    /// The mode's own curve (7 levels at 30..90 C) and this model's curve at the same points.
    pub curve: Vec<i32>,
    pub vendor_curve: Vec<i32>,
    /// Keyboard lighting: a lighting object was found, what it is, and what the settings say.
    pub light_present: bool,
    pub light_untouched: bool,
    pub light_inert: bool,
    pub light_mcu: bool,
    pub light_zones: usize,
    /// True for a per-key keyboard (Key and Row selection make sense).
    pub light_per_key: bool,
    /// The drawing of the keyboard (Ohman's own key layout), built once.
    pub light_keys: Option<Arc<Vec<KeyDef>>>,
    pub light_desc: String,
    /// 0 off, 1 ours, 2 Windows.
    pub light_mode: i32,
    /// 0 static, 1 breathe, 2 cycle, 3 wave.
    pub light_effect: i32,
    pub light_level: i32,
    pub light_speed: i32,
    /// The colour each zone shows, as r, g, b.
    pub light_colors: Vec<[u8; 3]>,
    /// Last message from the engine (text, is_error, when).
    pub toast: Option<(String, bool, Instant)>,
    pub version: u64,
}

/// A copy of the values the Settings page shows (S13), filled every loop from the engine's settings.
#[derive(Clone, Debug, Default)]
pub struct SetView {
    pub key: i32,
    pub key_id: u32,
    pub key_command: String,
    pub suppress_ogh: bool,
    pub hotkeys: bool,
    pub hotkey_text: Vec<Option<String>>,
    pub eco_on_battery: bool,
    pub sync_win_power: bool,
    pub guard: bool,
    pub guard_cpu: i32,
    pub guard_chassis: i32,
    pub guard_level: i32,
    pub guard_hold: i32,
    pub gpu_level: i32,
    pub gpu_auto: bool,
    pub low_hz: bool,
    pub tray_temp: bool,
    pub bench_pill: bool,
    pub hide_light: bool,
    pub poll_ms: i32,
    pub learning: bool,
    pub key_seen: bool,
    pub hz_now: i32,
    pub hz_rates: Vec<i32>,
    pub gfx_modes: Vec<i32>,
}

type Job = Box<dyn FnOnce(&Arc<Engine>) + Send>;

enum Cmd {
    Stop,
    Kill,
    Arm,
    SetMode(i32),
    SetGain(i32),
    SetFan(i32),
    SetManual(i32),
    SetManual2(i32, i32),
    SetCurve(Vec<i32>),
    SetCurveGpu(Vec<i32>),
    SetFloor(i32),
    SetRamp(i32),
    SetLinked(bool),
    SetEco(bool),
    SetMaxCool(bool),
    SetMaxStop(i32),
    SeedCurve,
    SetLight(i32, i32),
    SetLightColor(Vec<usize>, [u8; 3]),
    SetLightLevel(i32),
    SetLightSpeed(i32),
    DismissInfo,
    /// A job for the engine thread, only while Omen is Active (every Settings write).
    Run(Job),
    /// A job for the engine thread in any running state (diagnostics, report).
    RunAny(Job),
}

/// Set when the kill switch ran: after the teardown the flag file is written and the state becomes Off.
static KILLED: AtomicBool = AtomicBool::new(false);
/// Set by the clean-slate reset (About page) when the owner also wants the PawnIO driver removed: the kill's engine thread removes it
/// right after the laptop is handed back (Ohman's order), and leaves the outcome in DRIVER_RESULT for the reset's worker thread.
static REMOVE_DRIVER: AtomicBool = AtomicBool::new(false);
static DRIVER_RESULT: Mutex<Option<Result<String, String>>> = Mutex::new(None);
/// The newest effect frame the engine wrote to the keyboard (one colour per zone), for the page's key map.
static FRAME: Mutex<Option<Vec<[u8; 3]>>> = Mutex::new(None);
/// When the kill button was first clicked (second click within 4 s confirms).
static KILL_ARMED: Mutex<Option<Instant>> = Mutex::new(None);

struct Host {
    snap: Mutex<Snap>,
    tx: Mutex<Option<Sender<Cmd>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    started: AtomicBool,
    last_try: Mutex<Option<Instant>>,
}

static HOST: OnceLock<Host> = OnceLock::new();

/// True once the engine has been started with the apply path (anything may have been written). Teardown then parks the fans.
pub static ARMED: AtomicBool = AtomicBool::new(false);

fn host() -> &'static Host {
    HOST.get_or_init(|| Host {
        snap: Mutex::new(Snap::default()),
        tx: Mutex::new(None),
        thread: Mutex::new(None),
        started: AtomicBool::new(false),
        last_try: Mutex::new(None),
    })
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn update(f: impl FnOnce(&mut Snap)) {
    let mut s = lk(&host().snap);
    f(&mut s);
    s.version += 1;
}

pub fn off_flag_path() -> PathBuf {
    meta::exe_dir().join("omen.off")
}

/// Latest copy of the state for the page.
pub fn snapshot() -> Snap {
    lk(&host().snap).clone()
}

/// The newest effect frame, once (None when there is none since the last call).
pub fn take_frame() -> Option<Vec<[u8; 3]>> {
    lk(&FRAME).take()
}

fn send(c: Cmd) {
    if let Some(tx) = lk(&host().tx).as_ref() {
        let _ = tx.send(c);
    }
}

/// Starts the engine thread once (idempotent). Called when the Omen tab is open.
pub fn ensure_started() {
    let h = host();
    if h.started.swap(true, Ordering::SeqCst) {
        // A blocked start (ohman.exe was running) is tried again every 5 s, so closing ohman.exe is enough.
        let blocked = matches!(lk(&h.snap).state, State::Blocked(_));
        let waited = lk(&h.last_try).is_some_and(|t| t.elapsed() >= Duration::from_secs(5));
        let done = lk(&h.thread).as_ref().is_none_or(|j| j.is_finished());
        if !(blocked && waited && done) {
            return;
        }
    }
    *lk(&h.last_try) = Some(Instant::now());
    if off_flag_path().exists() {
        update(|s| s.state = State::Off);
        return;
    }
    update(|s| s.state = State::Starting);
    let (tx, rx) = channel::<Cmd>();
    *lk(&h.tx) = Some(tx);
    match std::thread::Builder::new().name("omen-engine".into()).spawn(move || engine_thread(rx)) {
        Ok(j) => *lk(&h.thread) = Some(j),
        Err(e) => update(|s| s.state = State::Failed(format!("Could not start the engine thread: {e}"))),
    }
}

fn running() -> bool {
    matches!(snapshot().state, State::ReadOnly | State::Active)
}

/// True for 4 s after the first click on the kill button (the button then asks for a second click).
pub fn kill_armed() -> bool {
    lk(&KILL_ARMED).is_some_and(|t| t.elapsed() < Duration::from_secs(4))
}

/// One click on the kill button: the first arms it, the second (within 4 s) sends the kill to the engine thread.
pub fn kill_click() {
    if !kill_armed() {
        *lk(&KILL_ARMED) = Some(Instant::now());
        return;
    }
    *lk(&KILL_ARMED) = None;
    if running() {
        send(Cmd::Kill);
    }
}

/// "Take control": start the engine with the apply path (only from the read-only state).
pub fn arm() {
    if snapshot().state == State::ReadOnly {
        send(Cmd::Arm);
    }
}

/// Eco 0, Balanced 1, Performance 2 (only while active).
pub fn set_mode(index: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetMode(index.clamp(0, 2)));
    }
}

/// Power gain in watts for the current mode (only while active; the engine clamps to the board's range).
pub fn set_gain(watts: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetGain(watts.max(0)));
    }
}

/// A level that is safe to hand to the engine: 0 (off) or 18 and up. 1..17 is never written.
fn safe_level(l: i32) -> i32 {
    if l <= 0 { 0 } else { l.max(18) }
}

/// Fan choice of the current mode: 0 Auto, 1 Max, 2 Curve, 3 Manual (only while active).
pub fn set_fan_choice(choice: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetFan(choice.clamp(0, 3)));
    }
}

/// Manual level for both fans (only while active).
pub fn set_manual(level: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetManual(safe_level(level)));
    }
}

/// Manual levels for the two fans (only while active). Each is 18 or more; 1..17 is never sent.
pub fn set_manual2(a: i32, b: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetManual2(safe_level(a).max(18), safe_level(b).max(18)));
    }
}

/// The GPU fan's own curve (only used when the curves are not linked).
pub fn set_curve_gpu(levels: Vec<i32>) {
    if snapshot().state == State::Active && levels.len() == 7 {
        send(Cmd::SetCurveGpu(levels.into_iter().map(safe_level).collect()));
    }
}

/// Lowest level the curve may drive.
pub fn set_floor(level: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetFloor(level.max(0)));
    }
}

/// Ramp delay in seconds, 1 to 10.
pub fn set_ramp(seconds: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetRamp(seconds.clamp(1, 10)));
    }
}

/// One curve for both fans (true) or one per fan.
pub fn set_linked(on: bool) {
    if snapshot().state == State::Active {
        send(Cmd::SetLinked(on));
    }
}

/// Cooler fans in Eco.
pub fn set_eco_cool(on: bool) {
    if snapshot().state == State::Active {
        send(Cmd::SetEco(on));
    }
}

/// Max fan goes back to Auto by itself when the laptop is cool.
pub fn set_max_cool(on: bool) {
    if snapshot().state == State::Active {
        send(Cmd::SetMaxCool(on));
    }
}

/// Max fan stops by itself after this many minutes (0 = never).
pub fn set_max_stop(minutes: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetMaxStop(minutes.max(0)));
    }
}

/// The mode's own curve, 7 levels (only while active).
pub fn set_curve(levels: Vec<i32>) {
    if snapshot().state == State::Active && levels.len() == 7 {
        send(Cmd::SetCurve(levels.into_iter().map(safe_level).collect()));
    }
}

/// Start the curve again from this model's own points and switch to Curve (only while active).
pub fn seed_curve() {
    if snapshot().state == State::Active {
        send(Cmd::SeedCurve);
    }
}

/// Keyboard lighting mode (0 off, 1 ours, 2 Windows) and effect (0 static, 1 breathe, 2 cycle, 3 wave). Only while active.
pub fn set_light(mode: i32, effect: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetLight(mode.clamp(0, 2), effect.clamp(0, 3)));
    }
}

/// Colour for the given zones (empty = every zone). Only while active.
pub fn set_light_color(zones: Vec<usize>, color: [u8; 3]) {
    if snapshot().state == State::Active {
        send(Cmd::SetLightColor(zones, color));
    }
}

/// Keyboard brightness 5..100. Only while active.
pub fn set_light_level(level: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetLightLevel(level.clamp(5, 100)));
    }
}

/// Effect speed 1..5. Only while active.
pub fn set_light_speed(speed: i32) {
    if snapshot().state == State::Active {
        send(Cmd::SetLightSpeed(speed.clamp(1, 5)));
    }
}

/// "Got it" on the first-on-this-board note (only while active).
pub fn dismiss_info() {
    if snapshot().state == State::Active {
        send(Cmd::DismissInfo);
    }
}

/// Runs `f` on the engine thread, only while Omen is Active. Every Settings write goes through here, so it uses the engine's own
/// setters in the engine's own order (the engine thread is the only writer).
pub fn run(f: impl FnOnce(&Arc<Engine>) + Send + 'static) {
    if snapshot().state == State::Active {
        send(Cmd::Run(Box::new(f)));
    }
}

/// Runs `f` on the engine thread whenever the engine runs (read-only too): diagnostics and the support report.
pub fn run_any(f: impl FnOnce(&Arc<Engine>) + Send + 'static) {
    if running() {
        send(Cmd::RunAny(Box::new(f)));
    }
}

/// "Turn Omen on" after the kill switch: removes omen.off and starts a fresh read-only engine.
pub fn turn_on() {
    let h = host();
    let _ = std::fs::remove_file(off_flag_path());
    ARMED.store(false, Ordering::SeqCst);
    KILLED.store(false, Ordering::SeqCst);
    update(|s| *s = Snap::default());
    h.started.store(false, Ordering::SeqCst);
    ensure_started();
}

/// Clean slate (About page "Reset everything"): the kill switch's reset without the two clicks. Hands the laptop back (factory_reset,
/// fans to the firmware), waits until the engine thread has ended, then removes the omen.off flag the kill switch writes, because a
/// reset leaves Omen switched ON like a first install. Blocking (up to about 50 s): call it from a worker thread, never the UI thread.
pub fn reset_blocking(also_driver: bool) -> Result<String, String> {
    *lk(&DRIVER_RESULT) = None;
    REMOVE_DRIVER.store(also_driver, Ordering::SeqCst);
    // The driver can only be removed through a running engine. After an earlier kill switch Omen is Off, so for that case start it
    // again (read-only probe) first: the kill that follows hands the laptop back once more, which does no harm.
    if also_driver && (off_flag_path().exists() || snapshot().state == State::Off) {
        turn_on();
    } else {
        ensure_started(); // a probe start is enough: the reset works from read-only too
    }
    let t0 = Instant::now();
    loop {
        let state = snapshot().state;
        match state {
            State::ReadOnly | State::Active => break,
            State::Off => {
                // the kill switch already handed the laptop back earlier
                let _ = std::fs::remove_file(off_flag_path());
                return Ok("Omen was already switched off by the kill switch; the laptop was handed back then".into());
            }
            State::Blocked(m) | State::Failed(m) => {
                return Err(format!("Omen could not start, so the laptop side was not reset ({m})"));
            }
            _ => {}
        }
        if t0.elapsed() > Duration::from_secs(20) {
            return Err("Omen did not start in time, so the laptop side was not reset".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    send(Cmd::Kill);
    let t1 = Instant::now();
    loop {
        let state = snapshot().state;
        if state == State::Off {
            break;
        }
        if let State::Failed(m) = state {
            return Err(format!("the reset stopped with an error ({m}); see noomen.log"));
        }
        // removing the driver runs PawnIO's own uninstaller, which may take a few minutes
        let limit = if also_driver { 240 } else { 30 };
        if t1.elapsed() > Duration::from_secs(limit) {
            REMOVE_DRIVER.store(false, Ordering::SeqCst);
            return Err("the reset did not finish in time; see noomen.log".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = std::fs::remove_file(off_flag_path());
    Ok("fans, lighting, mode, refresh rate and OMEN Gaming Hub's tasks handed back".into())
}

/// The outcome of the driver removal asked for with `reset_blocking(true)`: None when none ran (Omen did not start, or it was not asked).
pub fn take_driver_result() -> Option<Result<String, String>> {
    lk(&DRIVER_RESULT).take()
}

/// Window closing: stop the engine thread and wait (at most ~6 s) for the teardown.
pub fn shutdown() {
    let h = host();
    if let Some(tx) = lk(&h.tx).take() {
        let _ = tx.send(Cmd::Stop);
    }
    let j = lk(&h.thread).take();
    if let Some(j) = j {
        let t0 = Instant::now();
        while !j.is_finished() && t0.elapsed() < Duration::from_secs(6) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if j.is_finished() {
            let _ = j.join();
        }
    }
    super::keys::quit();
    super::bench_ctl::quit();
}

// ---------------------------------------------------------------- Win32 (declared by hand, like the engine's instance.rs)

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attrs: *const u8, initial_owner: i32, name: *const u16) -> isize;
    fn CloseHandle(h: isize) -> i32;
    fn GetLastError() -> u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn IsUserAnAdmin() -> i32;
}

const ERROR_ALREADY_EXISTS: u32 = 183;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- the engine thread

#[derive(Default)]
struct Held {
    engine: Option<Arc<Engine>>,
    sensors: Option<Arc<Sensors>>,
    mutex: isize,
}

fn engine_thread(rx: Receiver<Cmd>) {
    let mut held = Held::default();
    let r = catch_unwind(AssertUnwindSafe(|| session(&rx, &mut held)));
    if r.is_err() {
        log::write("omen: the engine thread panicked; handing back and stopping");
        update(|s| s.state = State::Failed("Omen stopped unexpectedly. See noomen.log.".into()));
    }
    teardown(&mut held);
    if KILLED.swap(false, Ordering::SeqCst) {
        // (4)-(6) of the kill switch: the log line, the flag file, the state. The log file itself is never touched.
        let _ = std::fs::write(off_flag_path(), "Omen was switched off by the kill switch. Use Turn Omen on in the app, or delete this file.\r\n");
        log::write("omen: kill switch done, Omen is OFF (omen.off written)");
        update(|s| s.state = State::Off);
    }
}

/// The kill switch, on the engine thread. Order: reset the laptop (factory_reset deletes nothing), then the caller leaves the
/// loop and the teardown parks the fans and disposes (ARMED is set so the park runs).
fn kill_now(engine: &Arc<Engine>) {
    log::write("omen: KILL SWITCH pressed");
    KILLED.store(true, Ordering::SeqCst);
    ARMED.store(true, Ordering::SeqCst);
    super::keys::uninstall(); // no hotkey or OMEN key may act while the reset runs
    super::bench_ctl::uninstall(); // a running benchmark stops first
    update(|s| s.state = State::Resetting);
    match catch_unwind(AssertUnwindSafe(|| engine.factory_reset())) {
        Ok(text) => log::write(&format!("omen: kill switch reset done:\r\n{}", text.trim_end())),
        Err(_) => log::write("omen: factory_reset panicked; parking anyway"),
    }
    // The reset's driver step (Ohman's order: the laptop is handed back first, then the driver goes). Only a driver this app put there,
    // and only when the owner ticked the box; the fans are already back with the firmware, so nothing is re-applied (`false`).
    if REMOVE_DRIVER.swap(false, Ordering::SeqCst) {
        let ours = engine.sg().driver_installed_by_ohman;
        let result = if ohman_rs::driver::installed_version().is_none() {
            Ok("the driver was not installed any more".to_string())
        } else if !ours {
            Ok("left in place: NoOmen did not install the driver".to_string())
        } else {
            log::write("omen: reset: removing the PawnIO driver");
            match catch_unwind(AssertUnwindSafe(|| engine.remove_driver(false))) {
                Ok(true) => Ok("the PawnIO driver was removed".to_string()),
                Ok(false) => {
                    let why = engine.host_extra().driver_why;
                    Err(if why.is_empty() { "the driver could not be removed; see noomen.log".to_string() } else { format!("the driver could not be removed: {why}") })
                }
                Err(_) => Err("removing the driver stopped unexpectedly; see noomen.log".to_string()),
            }
        };
        *lk(&DRIVER_RESULT) = Some(result);
    }
}

fn teardown(h: &mut Held) {
    super::keys::uninstall();
    super::bench_ctl::uninstall();
    if let Some(e) = h.engine.take() {
        // Whatever the screen really shows when Omen lets go is what the next start puts back. Alt + + (and Windows itself) change the
        // rate without telling Omen, and every window / background-host switch is a stop and a start that re-applies Omen's saved rate.
        // Not after the kill switch or the reset (they put the top rate back on purpose) and not on battery (the low-Hz rule decides there).
        if ARMED.load(Ordering::SeqCst) && !KILLED.load(Ordering::SeqCst) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if !e.on_battery.load(Ordering::Relaxed) {
                    let hz = ohman_rs::display::current_hz();
                    if hz > 0 {
                        let mut s = e.sg();
                        if s.refresh_hz != hz {
                            log::write(&format!("omen: keeping the screen's {hz} Hz as Omen's refresh rate (was {})", s.refresh_hz));
                            s.refresh_hz = hz;
                            s.save();
                        }
                    }
                }
            }));
        }
        if ARMED.load(Ordering::SeqCst) {
            log::write("omen: stop, parking (fans handed to the firmware)");
            let _ = catch_unwind(AssertUnwindSafe(|| e.park()));
        } else {
            log::write("omen: stop (probe only, nothing was written)");
        }
        let _ = catch_unwind(AssertUnwindSafe(|| e.dispose()));
    }
    if let Some(s) = h.sensors.take() {
        let _ = catch_unwind(AssertUnwindSafe(|| s.dispose()));
    }
    if h.mutex != 0 {
        unsafe {
            CloseHandle(h.mutex);
        }
        h.mutex = 0;
    }
}

/// Makes an engine and its sensors and stores them in `held` (before init, so a panic in init still gets the teardown).
/// apply=false: probe only. apply=true: the normal start with timers (heartbeat, guard, fan tick).
fn build(hw: Arc<dyn Hardware>, settings: Settings, apply: bool, held: &mut Held) {
    let dead_zone = settings.dead_zone;
    let engine = Engine::new(hw, settings);
    if apply {
        engine.on_toast(|m, err| {
            let m = m.to_string();
            update(|s| s.toast = Some((m, err, Instant::now())));
        });
        // the effect frames for the page's key map (the engine keeps ONE handler; this is it)
        engine.on_frame_changed(|f: &[Rgb]| {
            *lk(&FRAME) = Some(f.iter().map(|c| [c.r, c.g, c.b]).collect());
        });
    }
    held.engine = Some(engine.clone());
    engine.init_apply(apply);
    if apply {
        // S14: the OMEN-key handler and the global hotkeys, only for an engine that is allowed to write
        super::keys::install(&engine);
    }

    let sensors = Arc::new(Sensors::new());
    sensors.set_dead_zone_hint(dead_zone);
    if apply {
        // S15: the benchmark (PresentMon + these sensors); it only measures
        super::bench_ctl::install(&engine, &sensors);
    }
    {
        // the same feed the standalone window gives the engine (CpuTemp, GpuTemp; a sleeping GPU makes no heat)
        let eng = engine.clone();
        sensors.set_updated(move |s: &SensorSnapshot| {
            {
                let mut lv = eng.lv();
                lv.cpu_temp = s.cpu_temp;
                lv.cpu_temp_now = s.cpu_temp_now;
                lv.gpu_temp = if s.gpu_asleep { f64::NAN } else { s.gpu_temp };
            }
            eng.gpu_asleep.store(s.gpu_asleep, Ordering::Relaxed);
            if let Some(c) = super::bench_ctl::get() {
                c.on_sensors(s);
            }
        });
    }
    sensors.start();
    held.sensors = Some(sensors);
}

/// "Take control": drop the probe engine, start a fresh one with the apply path on the same BIOS connection.
fn arm_now(hw: &Arc<dyn Hardware>, held: &mut Held) {
    log::write("omen: TAKE CONTROL pressed: starting the engine with the apply path");
    update(|s| s.state = State::Arming);
    if let Some(e) = held.engine.take() {
        let _ = catch_unwind(AssertUnwindSafe(|| e.dispose()));
    }
    if let Some(s) = held.sensors.take() {
        let _ = catch_unwind(AssertUnwindSafe(|| s.dispose()));
    }
    ARMED.store(true, Ordering::SeqCst); // from here on an exit must hand the fans back
    let settings = Settings::load(); // persistence on: Omen now keeps its own ohman.state beside the exe
    build(hw.clone(), settings, true, held);
    update(|s| s.state = State::Active);
    log::write("omen: control taken (Active)");
}

fn session(rx: &Receiver<Cmd>, held: &mut Held) {
    log::write("omen: start (probe only)");
    if unsafe { IsUserAnAdmin() } == 0 {
        log::write("omen: not elevated, not starting");
        update(|s| {
            s.state = State::Blocked(
                "Omen needs administrator rights. Close the dashboard and start it with right-click, Run as administrator.".into(),
            )
        });
        return;
    }
    // single writer: the same mutex name the standalone ohman.exe uses
    let m = unsafe { CreateMutexW(std::ptr::null(), 0, wide("Ohman_SingleInstance").as_ptr()) };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if m != 0 && existed {
        unsafe {
            CloseHandle(m);
        }
        log::write("omen: ohman.exe is running, not starting");
        update(|s| s.state = State::Blocked("ohman.exe is running. Close it first, then reopen this tab.".into()));
        return;
    }
    held.mutex = m;
    let bios = match Bios::open() {
        Ok(b) => b,
        Err(e) => {
            log::write(&format!("omen: no HP interface: {e:#}"));
            update(|s| s.state = State::Failed(format!("No HP OMEN/Victus interface: {e:#}")));
            return;
        }
    };
    let hw: Arc<dyn Hardware> = Arc::new(bios);
    let mut settings = Settings::load();
    settings.no_persist = true; // the probe must not write ohman.state
    build(hw.clone(), settings, false, held);
    update(|s| s.state = State::ReadOnly);

    let mut fans: Option<[i32; 2]> = None;
    let mut light_layout: Option<Arc<Vec<KeyDef>>> = None;
    let mut ambient: Option<i32> = None;
    let mut hz_now: i32 = 0;
    let mut hz_rates: Vec<i32> = Vec::new();
    let mut gfx_modes: Vec<i32> = Vec::new();
    let mut last_read = Instant::now() - Duration::from_secs(10);
    loop {
        let cmd = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Cmd::Stop),
        };
        let Some(engine) = held.engine.clone() else { break };
        if let Some(c) = cmd {
            match c {
                Cmd::Stop => break,
                Cmd::Kill => {
                    kill_now(&engine);
                    break;
                }
                Cmd::Arm => {
                    if !ARMED.load(Ordering::SeqCst) {
                        arm_now(&hw, held);
                    }
                    continue;
                }
                Cmd::SetMode(i) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_mode(i, true);
                    }
                }
                Cmd::SetGain(w) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_tdp_offset(w, true);
                    }
                }
                Cmd::SetFan(c) => {
                    if ARMED.load(Ordering::SeqCst) {
                        let (f1, f2) = {
                            let s = engine.sg();
                            (s.cur().fan1, s.cur().fan2)
                        };
                        let mode = match c {
                            1 => FanMode::Max,
                            2 => FanMode::Custom,
                            3 => FanMode::Manual,
                            _ => FanMode::Auto,
                        };
                        // Manual never starts from "off": a stored 0 would stop both fans
                        let (f1, f2) = if c == 3 { (f1.max(18), f2.max(18)) } else { (f1, f2) };
                        engine.set_fan(mode, f1, f2, true);
                    }
                }
                Cmd::SetManual(l) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_fan(FanMode::Manual, l, l, true);
                    }
                }
                Cmd::SetManual2(a, b) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_fan(FanMode::Manual, a, b, false);
                    }
                }
                Cmd::SetCurveGpu(v) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_curve(&v, true);
                    }
                }
                Cmd::SetFloor(l) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_curve_floor(l);
                    }
                }
                Cmd::SetRamp(s) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_curve_ramp(s);
                    }
                }
                Cmd::SetLinked(on) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_curve_linked(on);
                    }
                }
                Cmd::SetEco(on) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_eco_cool(on);
                    }
                }
                Cmd::SetMaxCool(on) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_max_back_when_cool(on);
                    }
                }
                Cmd::SetMaxStop(m) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_max_stop_after(m);
                    }
                }
                Cmd::SetCurve(v) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_curve(&v, false);
                    }
                }
                Cmd::SeedCurve => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.seed_curve_from_vendor();
                    }
                }
                Cmd::SetLight(m, fx) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_light(m, fx, false);
                    }
                }
                Cmd::SetLightColor(zs, c) => {
                    if ARMED.load(Ordering::SeqCst) {
                        let color = Rgb::new(c[0], c[1], c[2]);
                        if zs.is_empty() {
                            engine.set_light_color(None, color);
                        } else {
                            engine.set_light_color(Some(&zs[..]), color);
                        }
                    }
                }
                Cmd::SetLightLevel(l) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_light_level(l);
                    }
                }
                Cmd::SetLightSpeed(v) => {
                    if ARMED.load(Ordering::SeqCst) {
                        engine.set_light_speed(v);
                    }
                }
                Cmd::DismissInfo => {
                    if ARMED.load(Ordering::SeqCst) {
                        let mut s = engine.sg();
                        s.info_dismissed = true;
                        s.save();
                    }
                }
                Cmd::Run(f) => {
                    if ARMED.load(Ordering::SeqCst) {
                        if catch_unwind(AssertUnwindSafe(|| f(&engine))).is_err() {
                            log::write("omen: a settings job panicked");
                        }
                    }
                }
                Cmd::RunAny(f) => {
                    if catch_unwind(AssertUnwindSafe(|| f(&engine))).is_err() {
                        log::write("omen: a job panicked");
                    }
                }
            }
        }
        let status = engine.host_status();
        let extra = engine.host_extra();
        let mut sv = {
            let s = engine.sg();
            let auto = s.cur().gpu_auto;
            SetView {
                key: s.key as i32,
                key_id: s.key_id,
                key_command: s.key_command.clone(),
                suppress_ogh: s.suppress_ogh,
                hotkeys: s.hotkeys,
                hotkey_text: s.hotkey_text.clone(),
                eco_on_battery: s.eco_on_battery,
                sync_win_power: s.sync_win_power,
                guard: s.guard,
                low_hz: s.low_hz_on_battery,
                tray_temp: s.tray_temp,
                bench_pill: s.bench_pill,
                hide_light: s.hide_light,
                poll_ms: s.poll_ms,
                gpu_auto: auto,
                ..SetView::default()
            }
        };
        sv.gpu_level = engine.effective_gpu() as i32;
        sv.guard_cpu = engine.guard_cpu_hot();
        sv.guard_chassis = engine.guard_chassis_hot();
        sv.guard_level = engine.guard_level();
        sv.guard_hold = engine.guard_hold_seconds();
        sv.learning = engine.learning.load(Ordering::SeqCst);
        sv.key_seen = engine.last_event_id.load(Ordering::Relaxed) != 0;
        sv.hz_now = hz_now;
        sv.hz_rates = hz_rates.clone();
        sv.gfx_modes = gfx_modes.clone();
        if status.bios_ok && last_read.elapsed() >= Duration::from_secs(2) {
            last_read = Instant::now();
            hz_now = ohman_rs::display::current_hz();
            hz_rates = ohman_rs::display::choices();
            gfx_modes = [0, 1, 3].into_iter().filter(|m| engine.gpu_mode_offered(*m)).collect();
            if let Ok(f) = engine.hw.get_fan_levels() {
                fans = Some(f);
                if let Some(c) = super::bench_ctl::get() {
                    c.on_fans(f);
                }
                if ARMED.load(Ordering::SeqCst) {
                    engine.note_fan_levels(f); // the engine learns the fan ceiling and checks that Max works from these
                }
            }
            if let Ok(t) = engine.hw.get_temperature() {
                if t >= 0 {
                    ambient = Some(t);
                }
            }
        }
        let sens = held.sensors.as_ref().map(|s| s.latest());
        let (mi, mn, tdp) = (engine.mode_index(), engine.mode_name().to_string(), engine.current_tdp());
        let gain = engine.sg().cur().tdp_offset;
        let (fan_choice, fan_manual, fan_manual2, curve, curve_linked, curve_floor, curve_ramp, gpu_curve, eco_cool, max_back_cool, max_stop_after) = {
            let s = engine.sg();
            let c = s.cur();
            (
                ohman_rs::engine::choice_of(c.fan) as i32,
                c.fan1,
                c.fan2,
                c.curve_levels.clone().unwrap_or_default(),
                c.curve_linked,
                c.curve_floor,
                c.curve_ramp,
                c.gpu_curve_levels.clone().unwrap_or_default(),
                s.eco_cool,
                s.max_back_when_cool,
                s.max_stop_after_min,
            )
        };
        let (max_minutes, max_left) = if ARMED.load(Ordering::SeqCst) { (engine.max_minutes(), engine.max_left_seconds()) } else { (0, 0.0) };
        let vendor_curve = if ARMED.load(Ordering::SeqCst) { engine.vendor_curve(false) } else { Vec::new() };
        let light_info = engine.light().map(|l| {
            if light_layout.is_none() {
                light_layout = Some(Arc::new(l.drawing()));
            }
            (l.zones(), l.describe(), l.inert(), l.is_mcu(), l.kind() == LightKind::PerKey && l.zones() > 4)
        });
        let (light_present, light_zones, light_desc, light_inert, light_mcu, light_per_key) = match light_info {
            Some((z, d, i, m, p)) => (true, z, d, i, m, p),
            None => (false, 0, String::new(), false, false, false),
        };
        let layout_now = light_layout.clone();
        let light_untouched = engine.light_untouched();
        let (light_mode, light_effect, light_level, light_speed) = {
            let s = engine.sg();
            (s.light, s.light_effect, s.light_level, s.light_speed)
        };
        let light_colors: Vec<[u8; 3]> = engine.light_colors().iter().map(|c| [c.r, c.g, c.b]).collect();
        update(|s| {
            s.light_present = light_present;
            s.light_untouched = light_untouched;
            s.light_inert = light_inert;
            s.light_mcu = light_mcu;
            s.light_zones = light_zones;
            s.light_per_key = light_per_key;
            s.light_keys = layout_now;
            s.light_desc = light_desc;
            s.light_mode = light_mode;
            s.light_effect = light_effect;
            s.light_level = light_level;
            s.light_speed = light_speed;
            s.light_colors = light_colors;
            s.fan_choice = fan_choice;
            s.fan_manual = fan_manual;
            s.fan_manual2 = fan_manual2;
            s.curve_linked = curve_linked;
            s.curve_floor = curve_floor;
            s.curve_ramp = curve_ramp;
            s.gpu_curve = gpu_curve;
            s.eco_cool = eco_cool;
            s.max_back_cool = max_back_cool;
            s.max_stop_after = max_stop_after;
            s.max_minutes = max_minutes;
            s.max_left = max_left;
            s.curve = curve;
            s.vendor_curve = vendor_curve;
            s.status = Some(status);
            s.extra = extra;
            s.set = sv;
            s.sensors = sens;
            s.fans = fans;
            s.ambient = ambient;
            s.mode_index = mi;
            s.mode_name = mn;
            s.tdp = tdp;
            s.gain = gain;
        });
    }
}
