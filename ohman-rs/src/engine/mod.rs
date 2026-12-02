// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs lines 377-1000 and the small setters (1700-1790): the Engine itself: lifecycle, apply, modes, work queue.
// Other parts of the same C# class live in sibling files: fans.rs (fan logic, power, GPU power), guard.rs (heartbeat, guard,
// resume, display, power source), ogh.rs (OGH takeover, key watcher, graphics mode, refresh rate), driver.rs and light.rs
// (stubs until items 5a/5b and 6a exist).
//
// PORT-NOTE (threading): C# `applySync` + every field it guards = `Engine::inner` (Mutex<Inner>). Settings (`S`) is its own
// Mutex. Lock order is always inner -> settings, never the other way round, and no settings guard is held across a call that
// locks it again (std mutexes are not re-entrant, C# Monitor is). Values the sensor thread feeds (CpuTemp, GpuTemp, ...) live in
// `live`, plain flags are atomics, like C# `volatile`.

pub mod driver;
pub mod fans;
pub mod guard;
pub mod light;
pub mod ogh;
pub mod settings;

use crate::hardware::{Hardware, SystemInfo};
use crate::log;
use crate::platform::{DriverFor, PlatformProfile};
use crate::platforms;
use crate::power;
use settings::{FanMode, GpuLevel, KeyAction, Settings};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// C# `Engine.CurveTemps`: the temperatures the user's fan curve is defined at.
pub const CURVE_TEMPS: [i32; 7] = [30, 40, 50, 60, 70, 80, 90];
pub const MODE_NAMES: [&str; 3] = ["Eco", "Balanced", "Performance"];
pub const GPU_MODE_NAMES: [&str; 4] = ["Hybrid", "Discrete", "Optimus", "iGPU only"];
/// Names the Fans page uses (Theme.cs `Choice.Fan`, indexed by `choice_of`).
pub const CHOICE_FAN: [&str; 4] = ["Auto", "Max", "Curve", "Manual"];

pub fn choice_of(m: FanMode) -> usize {
    match m {
        FanMode::Auto => 0,
        FanMode::Max => 1,
        FanMode::Custom => 2,
        FanMode::Manual => 3,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanRoute {
    Mailbox,
    Ec,
}

/// What the engine needs of the embedded controller (C# `EmbeddedController`). ec.rs implements it in item 5b.
pub trait EcFans: Send + Sync {
    /// Hold the fans at these levels through the EC; false on failure (see `last_error`).
    fn hold_fans(&self, l1: i32, l2: i32, ceiling: i32) -> bool;
    fn release_fans(&self) -> bool;
    fn last_error(&self) -> String;
    /// The controller is resting after repeated timeouts and must be left alone.
    fn resting(&self) -> bool;
    // The next four are for the support report (C# `Ec.Map.Name`, `Ec.Timeouts`, `Ec.Read()`, `Ec.ProbeFanWrite`).
    fn map_name(&self) -> String {
        String::new()
    }
    fn timeouts(&self) -> i32 {
        0
    }
    fn read_all(&self) -> crate::ec::EcReading {
        crate::ec::EcReading::default()
    }
    fn probe_fan_write(&self, _safe_level: i32, _ceiling: i32) -> (String, i32) {
        (String::new(), 0)
    }
}

type ToastFn = Arc<dyn Fn(&str, bool) + Send + Sync>;
type ChangedFn = Arc<dyn Fn() + Send + Sync>;
type KeyFn = Arc<dyn Fn(KeyAction) + Send + Sync>;
type AnyKeyFn = Arc<dyn Fn(u32, u32) + Send + Sync>;
type FrameFn = Arc<dyn Fn(&[crate::lighting::Rgb]) + Send + Sync>;

#[derive(Default)]
struct Handlers {
    state_changed: Option<ChangedFn>,
    toast: Option<ToastFn>,
    key_pressed: Option<KeyFn>,
    any_key: Option<AnyKeyFn>,
    frame_changed: Option<FrameFn>,
}

/// Values the sensor loop feeds in (C# public fields CpuTemp, CpuTempNow, GpuTemp, IrTemp, GuardChassis).
#[derive(Clone, Debug)]
pub struct Live {
    pub cpu_temp: f64, // the median of three readings
    pub cpu_temp_now: f64, // the single reading behind it, for the report
    pub gpu_temp: f64,
    pub ir_temp: f64,
    pub guard_chassis: i32,
}

impl Default for Live {
    fn default() -> Self {
        Live { cpu_temp: f64::NAN, cpu_temp_now: f64::NAN, gpu_temp: f64::NAN, ir_temp: f64::NAN, guard_chassis: -1 }
    }
}

/// Everything C# guards with `applySync`, plus the fields only ever touched under it.
pub struct Inner {
    // ---------- platform ----------
    pub p: PlatformProfile,
    pub board: String,
    pub model: String,
    pub desktop: bool,
    pub supported: bool, // false = unknown board: read-only, no BIOS writes
    pub generic: bool,
    pub info: SystemInfo,
    pub fan_count: i32,
    pub bios_ok: bool,
    pub last_error: String,
    pub last_heartbeat: Option<Instant>,
    pub gpu_mode: i32,         // graphics mode the firmware reports, -1 unknown
    pub gpu_mode_pending: i32, // written this session, live after a restart
    pub graphics_readable: bool,
    // ---------- battery override ----------
    pub eco_forced_by_battery: bool,
    pub mode_before_battery: i32,
    pub last_key: Option<Instant>,
    // ---------- driver (driver.rs) ----------
    pub cpu: Option<Arc<dyn crate::cpu::CpuRegisters>>,
    pub ec: Option<Arc<dyn EcFans>>,
    pub driver_why: String,
    pub route: FanRoute,
    pub ec_verified: bool,
    pub ec_proof: String,
    pub ec_failures: i32,
    // ---------- fans ----------
    pub cur_level1: i32, // last levels written (what the firmware currently holds)
    pub cur_level2: i32,
    pub exit_mode: i32, // mode byte Park leaves behind; -1 is the current mode
    pub pristine_ceiling: i32,
    pub fan_write_failures: i32,
    pub fan_failure_shown: bool,
    pub fan_levels_refused: bool,
    pub fan_refusals: i32,
    pub refused_before: bool,
    pub last_fan_write: Option<Instant>,
    pub spin_up_since: Option<Instant>,
    pub smooth_cpu: f64,
    pub smooth_gpu: f64,
    pub cpu_gone: i32,
    pub gpu_gone: i32,
    // ---------- max fan ----------
    pub max_flag_on: bool,
    pub top_refused: bool,
    pub max_asked_at: Option<Instant>,
    pub max_asked_from: i32,
    pub last_fan_seen: i32,
    pub max_proven: bool,
    pub max_ignored_verdicts: i32,
    pub max_since: Option<Instant>,
    pub max_cool_since: Option<Instant>,
    pub max_stop_reason: String,
    // ---------- ceiling learning + firmware hold ----------
    pub ceiling_ticks: i32,
    pub ceiling_high_water: i32,
    pub recent_fans: Option<[i32; 2]>,
    pub recent_fans_at: Option<Instant>,
    pub firmware_holding: bool,
    pub hold_since: Option<Instant>,
    // ---------- power / GPU power ----------
    pub power_failures: i32,
    pub power_refused: bool,
    pub cpu_limit_failures: i32,
    pub cpu_limit_why: Option<String>,
    pub gpu_probe_pending: bool,
    pub gpu_probe_failures: i32,
    pub gpu_retry_at: Option<Instant>,
    pub gpu_retry_gap: i32,
    pub gpu_write_failed: bool,
    // ---------- thermal guard ----------
    pub guard_safe_since: Option<Instant>,
    pub guard_hot_ticks: i32,
    pub guard_warm_ticks: i32,
    pub guard_ignored_ticks: i32,
    pub chassis_scale_known: bool,
    pub guard_stalled: bool,
    // ---------- display refresh ----------
    pub refresh_tries_left: i32,
    // ---------- Try() repeat bookkeeping ----------
    pub failing: HashMap<String, (String, i32)>,
    // ---------- keyboard lighting (light.rs) ----------
    pub light: Option<Arc<dyn crate::lighting::Lighting>>, // C# `Light`: None = no controllable lighting (or hidden)
    pub light_colors: Vec<crate::lighting::Rgb>,           // what the app believes the zones show
    pub light_hidden: Option<String>,                       // what was detected when the owner had hidden the keyboard page
    pub fx_phase: f64,
    pub fx_failures: i32,
}

impl Inner {
    fn new() -> Inner {
        Inner {
            p: PlatformProfile { name: "(detecting)".to_string(), boards: Vec::new(), ..PlatformProfile::default() },
            board: String::new(),
            model: String::new(),
            desktop: false,
            supported: false,
            generic: false,
            info: SystemInfo::default(),
            fan_count: -1,
            bios_ok: false,
            last_error: String::new(),
            last_heartbeat: None,
            gpu_mode: -1,
            gpu_mode_pending: -1,
            graphics_readable: false,
            eco_forced_by_battery: false,
            mode_before_battery: 1,
            last_key: None,
            cpu: None,
            ec: None,
            driver_why: String::new(),
            route: FanRoute::Mailbox,
            ec_verified: false,
            ec_proof: String::new(),
            ec_failures: 0,
            cur_level1: -1,
            cur_level2: -1,
            exit_mode: -1,
            pristine_ceiling: 0,
            fan_write_failures: 0,
            fan_failure_shown: false,
            fan_levels_refused: false,
            fan_refusals: 0,
            refused_before: false,
            last_fan_write: None,
            spin_up_since: None,
            smooth_cpu: f64::NAN,
            smooth_gpu: f64::NAN,
            cpu_gone: 0,
            gpu_gone: 0,
            max_flag_on: false,
            top_refused: false,
            max_asked_at: None,
            max_asked_from: 0,
            last_fan_seen: -1,
            max_proven: false,
            max_ignored_verdicts: 0,
            max_since: None,
            max_cool_since: None,
            max_stop_reason: String::new(),
            ceiling_ticks: 0,
            ceiling_high_water: 0,
            recent_fans: None,
            recent_fans_at: None,
            firmware_holding: false,
            hold_since: None,
            power_failures: 0,
            power_refused: false,
            cpu_limit_failures: 0,
            cpu_limit_why: None,
            gpu_probe_pending: false,
            gpu_probe_failures: 0,
            gpu_retry_at: None,
            gpu_retry_gap: 0,
            gpu_write_failed: false,
            guard_safe_since: None,
            guard_hot_ticks: 0,
            guard_warm_ticks: 0,
            guard_ignored_ticks: 0,
            chassis_scale_known: false,
            guard_stalled: false,
            refresh_tries_left: 0,
            failing: HashMap::new(),
            light: None,
            light_colors: Vec::new(),
            light_hidden: None,
            fx_phase: 0.0,
            fx_failures: 0,
        }
    }
}

/// A repeating background task that can be paused and stopped (C# System.Threading.Timer with Change/Dispose).
pub struct Ticker {
    ctl: Arc<(Mutex<TickState>, Condvar)>,
}

#[derive(Default)]
struct TickState {
    stop: bool,
    paused: bool,
}

impl Ticker {
    pub fn start(name: &str, first_ms: u64, period_ms: u64, f: impl Fn() + Send + 'static) -> Ticker {
        let ctl = Arc::new((Mutex::new(TickState::default()), Condvar::new()));
        let c2 = ctl.clone();
        let _ = std::thread::Builder::new().name(name.to_string()).spawn(move || {
            let mut delay = first_ms;
            loop {
                {
                    let g = c2.0.lock().unwrap_or_else(|e| e.into_inner());
                    let (g, _) = c2.1.wait_timeout_while(g, Duration::from_millis(delay), |s| !s.stop).unwrap_or_else(|e| e.into_inner());
                    if g.stop {
                        return;
                    }
                    if g.paused {
                        delay = period_ms;
                        continue;
                    }
                }
                f();
                delay = period_ms;
            }
        });
        Ticker { ctl }
    }
    /// C# `Change(Timeout.Infinite, ...)`: no further ticks start.
    pub fn pause(&self) {
        self.ctl.0.lock().unwrap_or_else(|e| e.into_inner()).paused = true;
    }
    pub fn stop(&self) {
        self.ctl.0.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        self.ctl.1.notify_all();
    }
}

/// OMEN-TAB ADDITION (limiter's copy of the engine only): a plain copy of what the Omen page shows. Read-only, takes the lock briefly.
#[derive(Clone, Debug, Default)]
pub struct HostStatus {
    pub model: String,
    pub board: String,
    pub profile: String,
    pub supported: bool,
    pub generic: bool,
    pub desktop: bool,
    pub bios_ok: bool,
    pub read_only: bool,
    pub fan_count: i32,
    pub last_error: String,
    pub max_flag_on: bool,
    pub route_ec: bool,
    pub guard_active: bool,
    pub power_gain: bool,
    pub gain_max: i32,
    pub base_tdp: i32,
    pub fan_ceiling: i32,
    pub level1: i32,
    pub level2: i32,
    /// Lowest level the profile allows, and the Max-fan cool-down rule (for the Fans page).
    pub floor: i32,
    pub cool_below: i32,
    pub cool_secs: i32,
}

pub struct Engine {
    pub hw: Arc<dyn Hardware>,
    pub s: Mutex<Settings>,
    pub(crate) inner: Mutex<Inner>,
    pub live: Mutex<Live>,
    handlers: Mutex<Handlers>,
    pub on_battery: AtomicBool, // mirrored into the SetMode payload like OGH does (BiosAutoFanControlInDc)
    pub screen_off: AtomicBool, // the console display is off
    pub guard_active: AtomicBool,
    pub stopping: AtomicBool,
    pub learning: AtomicBool,
    pub cpu_blind: AtomicBool,
    pub gpu_asleep: AtomicBool,
    pub driver_busy: AtomicBool,
    /// C# `DriverProgress`: the current install/removal step, for the Settings row.
    pub driver_progress: Mutex<String>,
    pub last_event_id: AtomicI32,
    pub last_event_data: AtomicI32,
    /// `--board` was given (C# `Platforms.BoardOverride != null`); set by main.rs.
    pub board_overridden: AtomicBool,
    work: Mutex<Option<std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>>>,
    tickers: Mutex<Vec<Ticker>>,
    /// C# `fx`: the software-effect timer (light.rs).
    fx: Mutex<Option<Ticker>>,
    me: Weak<Engine>,
}

impl Engine {
    pub fn new(hw: Arc<dyn Hardware>, s: Settings) -> Arc<Engine> {
        Arc::new_cyclic(|me| Engine {
            hw,
            s: Mutex::new(s),
            inner: Mutex::new(Inner::new()),
            live: Mutex::new(Live::default()),
            handlers: Mutex::new(Handlers::default()),
            on_battery: AtomicBool::new(false),
            screen_off: AtomicBool::new(false),
            guard_active: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            learning: AtomicBool::new(false),
            cpu_blind: AtomicBool::new(false),
            gpu_asleep: AtomicBool::new(false),
            driver_busy: AtomicBool::new(false),
            driver_progress: Mutex::new(String::new()),
            last_event_id: AtomicI32::new(0),
            last_event_data: AtomicI32::new(0),
            board_overridden: AtomicBool::new(false),
            work: Mutex::new(None),
            tickers: Mutex::new(Vec::new()),
            fx: Mutex::new(None),
            me: me.clone(),
        })
    }

    // ---------- locks and events ----------
    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn sg(&self) -> MutexGuard<'_, Settings> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn lv(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn on_state_changed(&self, f: impl Fn() + Send + Sync + 'static) {
        self.handlers.lock().unwrap_or_else(|e| e.into_inner()).state_changed = Some(Arc::new(f));
    }
    pub fn on_toast(&self, f: impl Fn(&str, bool) + Send + Sync + 'static) {
        self.handlers.lock().unwrap_or_else(|e| e.into_inner()).toast = Some(Arc::new(f));
    }
    pub fn on_key_pressed(&self, f: impl Fn(KeyAction) + Send + Sync + 'static) {
        self.handlers.lock().unwrap_or_else(|e| e.into_inner()).key_pressed = Some(Arc::new(f));
    }
    pub fn on_any_key(&self, f: impl Fn(u32, u32) + Send + Sync + 'static) {
        self.handlers.lock().unwrap_or_else(|e| e.into_inner()).any_key = Some(Arc::new(f));
    }
    /// OMEN-TAB: made `pub` (was pub(crate)) so the Omen tab's Settings page and OMEN-key code can show a toast.
    pub fn fire_toast(&self, m: &str, err: bool) {
        let h = self.handlers.lock().unwrap_or_else(|e| e.into_inner()).toast.clone();
        if let Some(h) = h {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(m, err)));
        }
    }
    pub(crate) fn fire_key(&self, a: KeyAction) {
        let h = self.handlers.lock().unwrap_or_else(|e| e.into_inner()).key_pressed.clone();
        if let Some(h) = h {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(a)));
        }
    }
    pub(crate) fn fire_any_key(&self, id: u32, data: u32) {
        let h = self.handlers.lock().unwrap_or_else(|e| e.into_inner()).any_key.clone();
        if let Some(h) = h {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(id, data)));
        }
    }
    pub fn changed(&self) {
        let h = self.handlers.lock().unwrap_or_else(|e| e.into_inner()).state_changed.clone();
        if let Some(h) = h {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h()));
        }
    }
    /// A line for the user. Only for things they did not just ask for: the guard, a battery switch, an update result.
    pub(crate) fn say(&self, m: &str) {
        log::write(m);
        self.fire_toast(m, false);
    }

    // ---------- Try ----------
    pub(crate) fn read_only_st(&self, st: &Inner) -> bool {
        !st.supported && !self.hw.is_demo()
    }
    /// OMEN-TAB ADDITION: what the benchmark page needs to turn fan levels into rpm: (rpm per level, fan ceiling).
    pub fn host_fan_scale(&self) -> (i32, i32) {
        let st = self.lock();
        (st.p.rpm_per_level, st.p.curve.ceiling)
    }
    /// OMEN-TAB ADDITION: see `HostStatus`.
    pub fn host_status(&self) -> HostStatus {
        let guard_active = self.guard_active.load(Ordering::SeqCst);
        let st = self.lock();
        HostStatus {
            model: st.model.clone(),
            board: st.board.clone(),
            profile: st.p.name.clone(),
            supported: st.supported,
            generic: st.generic,
            desktop: st.desktop,
            bios_ok: st.bios_ok,
            read_only: self.read_only_st(&st),
            fan_count: st.fan_count,
            last_error: st.last_error.clone(),
            max_flag_on: st.max_flag_on,
            route_ec: st.route == FanRoute::Ec,
            guard_active,
            power_gain: st.p.has_power_gain,
            gain_max: st.p.tdp_gain_max as i32,
            base_tdp: Self::base_tdp(&st),
            fan_ceiling: st.p.curve.ceiling as i32,
            level1: st.cur_level1,
            level2: st.cur_level2,
            floor: st.p.curve.floor as i32,
            cool_below: st.p.guard.max_fan_cool_below as i32,
            cool_secs: st.p.guard.max_fan_cool_seconds as i32,
        }
    }

    pub fn read_only(&self) -> bool {
        let st = self.lock();
        self.read_only_st(&st)
    }

    /// C# `Try(Action, what, toast, out error)`. Returns (ran ok, the error when the call threw; None when it ran or was skipped).
    /// The same command failing the same way says nothing new the second time: the first failure is toasted and logged,
    /// repeats are counted and logged every 20th, and a success or a different error starts it over.
    pub(crate) fn try_hw(
        &self,
        st: &mut Inner,
        what: &str,
        toast: bool,
        f: impl FnOnce(&dyn Hardware) -> anyhow::Result<()>,
    ) -> (bool, Option<anyhow::Error>) {
        if self.read_only_st(st) {
            log::write(&format!("read-only (unsupported board '{}'): skipped {}", st.board, what));
            return (false, None);
        }
        match f(self.hw.as_ref()) {
            Ok(()) => {
                st.last_error.clear();
                // Recovered(what)
                if let Some((_, n)) = st.failing.remove(what) {
                    if n > 1 {
                        log::write(&format!("{what} works again after {n} failures"));
                    }
                }
                (true, None)
            }
            Err(ex) => {
                let msg = ex.to_string();
                st.last_error = msg.clone();
                let n = match st.failing.get(what) {
                    Some((k, v)) if *k == msg => v + 1,
                    _ => 1,
                };
                st.failing.insert(what.to_string(), (msg.clone(), n));
                if n == 1 {
                    log::write(&format!("FAIL {what}: {msg}{}", if st.gpu_mode == 3 { " (graphics: iGPU only)" } else { "" }));
                } else if n % 20 == 0 {
                    log::write(&format!("FAIL {what}: {msg} ({n} times running)"));
                }
                if toast && n == 1 {
                    self.fire_toast(&format!("{what} failed: {msg}"), true);
                }
                (false, Some(ex))
            }
        }
    }
    pub(crate) fn try_(&self, st: &mut Inner, what: &str, f: impl FnOnce(&dyn Hardware) -> anyhow::Result<()>) -> bool {
        self.try_hw(st, what, true, f).0
    }

    // ---------- derived values ----------
    pub fn mode_index(&self) -> i32 {
        self.sg().mode_index.clamp(0, 2)
    }
    pub fn mode_name(&self) -> &'static str {
        MODE_NAMES[self.mode_index() as usize]
    }
    pub(crate) fn mode_bytes(&self, st: &Inner) -> [u8; 3] {
        let eco_cool = self.sg().eco_cool;
        [if eco_cool { st.p.mode_cool } else { st.p.mode_eco }, st.p.mode_balanced, st.p.mode_performance]
    }
    pub(crate) fn mode_byte(&self, st: &Inner) -> u8 {
        self.mode_bytes(st)[self.mode_index() as usize]
    }
    pub(crate) fn base_tdp(st: &Inner) -> i32 {
        if st.info.valid && st.info.default_concurrent_tdp > 0 { st.info.default_concurrent_tdp } else { st.p.tdp_base }
    }
    pub(crate) fn current_tdp_st(&self, st: &Inner) -> i32 {
        let off = self.sg().cur().tdp_offset;
        Self::base_tdp(st) + off.clamp(0, st.p.tdp_gain_max.max(0)) // clamped here too: the file is hand-editable
    }
    pub fn current_tdp(&self) -> i32 {
        let st = self.lock();
        self.current_tdp_st(&st)
    }
    /// learned value wins, else the profile's
    pub fn key_id(&self) -> u32 {
        let kid = self.sg().key_id; // settings guard dropped here: inner must never be locked while it is held
        if kid != 0 { kid } else { self.lock().p.key_event_id }
    }
    pub fn key_data(&self) -> u32 {
        let (kid, kdata) = {
            let s = self.sg();
            (s.key_id, s.key_data)
        };
        if kid != 0 { kdata } else { self.lock().p.key_event_data }
    }
    pub fn gpu_for_mode(mode_index: i32) -> GpuLevel {
        match mode_index {
            0 => GpuLevel::Base,
            1 => GpuLevel::Boost,
            _ => GpuLevel::Max,
        }
    }
    pub fn effective_gpu(&self) -> GpuLevel {
        let s = self.sg();
        if s.cur().gpu_auto { Self::gpu_for_mode(s.mode_index.clamp(0, 2)) } else { s.cur().gpu }
    }
    /// The third byte of the mode command, "fan control by BIOS". OGH sends 1 on battery, and so did Ohman, copied from it.
    /// But OGH has no software curve to lose and Ohman does: with the byte set the firmware ignores every level written, so
    /// the hand-off happens only in Auto on battery, or in Auto/Curve with the screen off. Manual and Max stay Ohman's.
    pub(crate) fn fans_by_bios(&self) -> bool {
        let fan = self.sg().cur().fan;
        (self.on_battery.load(Ordering::Relaxed) && fan == FanMode::Auto)
            || (self.screen_off.load(Ordering::Relaxed) && (fan == FanMode::Auto || fan == FanMode::Custom))
    }
    pub fn gpu_mode_offered(&self, mode: i32) -> bool {
        let st = self.lock();
        if !st.graphics_readable && !self.hw.is_demo() {
            return false;
        }
        let bit = if mode == 3 { 1 } else if mode == 0 { 2 } else if mode == 1 { 4 } else { 8 };
        (st.info.gpu_modes & bit) != 0
    }

    // ---------- work queue ----------
    // Work the UI hands over runs on one thread in the order it was posted. The thread pool does not promise that, and
    // apply_sync only serialises: two quick clicks could otherwise leave the firmware holding the first one.
    pub fn post(&self, a: impl FnOnce() + Send + 'static) {
        let mut w = self.work.lock().unwrap_or_else(|e| e.into_inner());
        if w.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
            let me = self.me.clone();
            let _ = std::thread::Builder::new().name("ohman-work".into()).spawn(move || {
                loop {
                    match rx.recv_timeout(Duration::from_millis(500)) {
                        Ok(job) => {
                            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                            if r.is_err() {
                                log::write("work: a posted job panicked");
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    match me.upgrade() {
                        Some(e) if !e.stopping.load(Ordering::SeqCst) => {}
                        _ => return,
                    }
                }
            });
            *w = Some(tx);
        }
        if let Some(tx) = w.as_ref() {
            let _ = tx.send(Box::new(a));
        }
    }

    // ---------- lifecycle ----------
    pub fn init(self: &Arc<Self>) {
        self.init_apply(true);
    }

    /// apply=false detects the board and the keyboard and stops there. Used by the support report, which must not kill the
    /// vendor app, move the refresh rate, write a mode byte or start a fan timer.
    pub fn init_apply(self: &Arc<Self>, apply: bool) {
        // (C# RefreshStaged: self-update is not ported)
        self.on_battery.store(power::on_battery(), Ordering::Relaxed);
        let demo = self.hw.is_demo();
        {
            let mut st = self.lock();
            st.board = platforms::read_board();
            st.model = platforms::read_model();
            st.desktop = !demo && platforms::is_desktop();
            if st.desktop {
                log::write("desktop chassis: read-only, lighting left alone");
            }
            let prof = platforms::find(&st.board);
            st.supported = prof.is_some() || demo;
            if let Some(p) = &prof {
                st.p = p.clone();
            }
            log::write(&format!(
                "platform: model='{}' board='{}' -> {}",
                st.model,
                st.board,
                prof.as_ref().map_or("no verified profile".to_string(), |p| p.name.clone())
            ));
            self.probe_bios(&mut st, prof.is_some());
            let fl_refused = self.sg().fan_levels_refused_on.clone();
            if !fl_refused.is_empty() && fl_refused == st.board && !st.refused_before {
                st.refused_before = true;
                st.fan_refusals = fans::FAN_WRITE_GIVE_UP - 1;
                log::write("fan levels: this firmware refused them in an earlier session; one more refusal and they go through the driver");
            }
            self.init_driver(&mut st); // reads only; the fan route it may pick is not written until apply_all below
        }
        // Everything above only looked. Everything below changes the machine, and the support report wants the first half
        // without the second: it must describe this laptop, not reconfigure it.
        if !apply {
            self.init_light(false);
            log::write("probe only: nothing was applied");
            return;
        }
        let (suppress, supported) = {
            let s = self.sg().suppress_ogh;
            (s, self.lock().supported)
        };
        // take the key over only where we can also take over the fans; on an unknown board OGH stays in charge
        if suppress && !demo && supported {
            self.kill_ogh();
            let me = self.clone();
            let _ = std::thread::Builder::new().name("ogh-tasks".into()).spawn(move || me.set_ogh_tasks(true));
        }
        {
            let mut st = self.lock();
            let (eco_on_batt, mi) = {
                let s = self.sg();
                (s.eco_on_battery, s.mode_index.clamp(0, 2))
            };
            if eco_on_batt && self.on_battery.load(Ordering::Relaxed) && mi != 0 {
                st.eco_forced_by_battery = true;
                st.mode_before_battery = mi;
                {
                    let mut s = self.sg();
                    s.saved_mode_override = mi;
                    s.mode_index = 0;
                }
                log::write(&format!("on battery at start: Eco (user mode {} kept)", MODE_NAMES[mi as usize]));
            }
            // a mode's custom curve starts as this model's own curve; before the profile is known there is nothing to copy
            let cpu_curve = fans::vendor_curve_at(&st.p, false);
            let gpu_curve = fans::vendor_curve_at(&st.p, true);
            let mut s = self.sg();
            for m in s.modes.iter_mut() {
                if m.curve_levels.is_none() {
                    m.curve_levels = Some(cpu_curve.clone());
                }
                if m.gpu_curve_levels.is_none() {
                    m.gpu_curve_levels = Some(gpu_curve.clone());
                }
            }
        }
        self.init_light(true);
        self.apply_refresh_rate(self.on_battery.load(Ordering::Relaxed), false);
        {
            let fan = self.sg().cur().fan;
            let mut st = self.lock();
            self.note_fan_mode(&mut st, fan);
        }
        self.apply_all(false);
        self.start_key_watcher();
        let hb = (self.sg().heartbeat_sec.max(1) as u64) * 1000;
        let mut t = self.tickers.lock().unwrap_or_else(|e| e.into_inner());
        let w = Arc::downgrade(self);
        t.push(Ticker::start("heartbeat", hb, hb, {
            let w = w.clone();
            move || {
                if let Some(e) = w.upgrade() {
                    e.heartbeat();
                }
            }
        }));
        t.push(Ticker::start("guard", 10000, 10000, {
            let w = w.clone();
            move || {
                if let Some(e) = w.upgrade() {
                    e.guard_tick();
                }
            }
        }));
        t.push(Ticker::start("fan-tick", 5000, 5000, move || {
            if let Some(e) = w.upgrade() {
                e.fan_tick();
            }
        }));
    }

    /// The BIOS self-test half of C# Init (Engine.cs 534-570). Caller holds the lock.
    fn probe_bios(&self, st: &mut Inner, have_profile: bool) {
        let demo = self.hw.is_demo();
        // The fan table (0x2F) is not in every firmware's command set: a 2018 OMEN answers 0x28 happily and returns rc 3 for
        // this one. Nothing here is allowed to decide that the whole app goes read-only: the mailbox works if 0x28 answers,
        // and every other capability is probed on its own below.
        match self.hw.get_fan_count_passive() {
            // never the 0x10 query here: it is the keep-alive trigger
            Ok(n) => st.fan_count = n,
            Err(ex) => {
                st.fan_count = -1;
                log::write(&format!("no fan table ({ex}): fan readout unavailable"));
            }
        }
        // Some firmware refuses 0x28 outright (rc 3). That is an answer, not a dead mailbox, so it must not abort the rest of
        // the check: a board can still have its mode bytes from a contributed readback.
        match self.hw.get_system_info() {
            Ok(i) => st.info = i,
            Err(ex) => {
                st.info = SystemInfo::default();
                log::write(&format!("system data (0x28) unavailable: {ex}"));
            }
        }
        st.bios_ok = true; // the mailbox answers; what it will answer is decided below
        if !st.info.valid {
            log::write("no system data: power gain and graphics cannot be offered on this board");
        }
        if st.supported && !demo && st.info.valid && st.info.thermal_policy != st.p.thermal_policy {
            st.supported = false;
            log::write(&format!(
                "thermal policy v{} does not match the profile (v{}); switching to read-only",
                st.info.thermal_policy, st.p.thermal_policy
            ));
        }
        if !have_profile && (!demo || self.board_overridden.load(Ordering::Relaxed)) {
            // no verified profile: build one from what the firmware says about itself, the way the Linux driver does
            let info = st.info.clone();
            match platforms::generic(&st.board, Some(&info)) {
                Some(mut g) => {
                    match self.hw.get_gpu_power() {
                        Ok(_) => g.has_gpu_power = true,
                        Err(ex) => {
                            if crate::bios::bios_code(&ex).is_some() {
                                log::write(&format!("generic: no GPU power control ({ex})"));
                            } else {
                                // A WMI failure is not the firmware saying no: 8D2F answers 0x21 in one session and fails the
                                // call in the next (#81), and 8D40 failed it in its support run (#91). Ask again from the
                                // heartbeat until it answers either way.
                                st.gpu_probe_pending = true;
                                log::write(&format!("generic: GPU power query failed ({ex}); asking again while the GPU is awake"));
                            }
                        }
                    }
                    if let Ok(top) = self.hw.get_fan_table_max() {
                        if top > g.curve.ceiling {
                            g.curve.rescale(top);
                        }
                    }
                    log::write(&format!(
                        "generic profile: {} · modes {:02X}/{:02X}/{:02X} · powerGain={} (base {} W) · gpuPower={} · fan ceiling {}",
                        g.notes, g.mode_eco, g.mode_balanced, g.mode_performance, g.has_power_gain, g.tdp_base, g.has_gpu_power, g.curve.ceiling
                    ));
                    st.p = g;
                    st.supported = true;
                    st.generic = true;
                }
                None => {
                    let why = if st.desktop {
                        "desktop".to_string()
                    } else if st.info.valid {
                        format!("thermal policy v{}", st.info.thermal_policy)
                    } else {
                        "thermal policy unknown".to_string()
                    };
                    log::write(&format!("generic profile not possible ({why}); read-only"));
                }
            }
        }
        self.apply_measured_ceiling(st);
        // Byte 7 advertises which graphics modes exist, but 8BC2 advertises them and then refuses 0x52 both ways: rc 3 reading,
        // rc 6 writing. So a firmware that will not say which mode it is in does not get to be asked to change it.
        if let Ok(on) = self.hw.get_max_fan() {
            st.max_flag_on = on;
            if on {
                log::write("max fan flag is set at start");
            }
        }
        match self.hw.get_gpu_mode() {
            Ok(m) => {
                st.gpu_mode = m;
                st.graphics_readable = true;
            }
            Err(ex) => log::write(&format!("graphics mode read: {ex} - graphics switching not offered")),
        }
        log::write(&format!(
            "BIOS ok: fans={} policy=v{} swFan={} defPL4={}W baseTdp={}W raw={}{}",
            st.fan_count,
            st.info.thermal_policy,
            st.info.sw_fan_control,
            st.info.default_pl4,
            st.info.default_concurrent_tdp,
            st.info.hex(),
            if demo { " (DEMO)" } else { "" }
        ));
    }

    // ---------- shutdown ----------
    /// Set stopping, but never wait on the lock for long: a firmware call that hangs in a fan tick must not hang quitting
    /// with it.
    pub(crate) fn mark_stopping(&self) {
        let deadline = Instant::now() + Duration::from_millis(2000);
        loop {
            if let Ok(g) = self.inner.try_lock() {
                self.stopping.store(true, Ordering::SeqCst);
                drop(g);
                return;
            }
            if Instant::now() >= deadline {
                self.stopping.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn pause_tickers(&self) {
        for t in self.tickers.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            t.pause();
        }
    }

    pub fn dispose(&self) {
        self.mark_stopping();
        self.stop_effect();
        {
            let mut st = self.lock();
            self.close_driver(&mut st);
        }
        for t in self.tickers.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.stop();
        }
        self.stop_key_watcher();
        self.release_per_key();
        self.dispose_light();
    }

    // ---------- apply ----------
    pub fn apply_all(&self, announce: bool) {
        let (mode_name, tdp_offset) = {
            let mut st = self.lock();
            if !st.bios_ok && !self.hw.is_demo() {
                return;
            }
            self.clear_max_first(&mut st);
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb));
            self.apply_fan_core(&mut st, true);
            self.apply_power_core(&mut st);
            self.apply_gpu_core(&mut st, true);
            let (sync, mi) = {
                let s = self.sg();
                (s.sync_win_power, s.mode_index.clamp(0, 2))
            };
            if sync {
                power::set_win_power_overlay(mi);
            }
            st.last_heartbeat = Some(Instant::now());
            self.apply_light_core(&mut st);
            (self.mode_name(), self.sg().cur().tdp_offset)
        };
        if announce {
            self.say(&format!("Applied {mode_name} · +{tdp_offset} W"));
        }
        self.changed();
    }

    pub fn set_mode(&self, index: i32, announce: bool) {
        {
            let mut st = self.lock();
            if st.eco_forced_by_battery {
                st.eco_forced_by_battery = false;
                self.sg().saved_mode_override = -1; // an explicit choice ends the battery override
            }
        }
        self.set_mode_core(index, announce);
    }

    pub(crate) fn set_mode_core(&self, index: i32, announce: bool) {
        let index = index.clamp(0, 2);
        {
            let mut s = self.sg();
            s.mode_index = index;
            s.save();
        }
        let fan = self.sg().cur().fan; // the new mode brings its own fan setting with it
        {
            let mut st = self.lock();
            self.note_fan_mode(&mut st, fan);
            // the mode's own profile comes with it: fans, power gain and GPU power are remembered per mode
            self.clear_max_first(&mut st);
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            if self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb)) && announce {
                self.say(&format!("{} mode", MODE_NAMES[index as usize]));
            }
            if !self.guard_active.load(Ordering::SeqCst) {
                self.apply_fan_core(&mut st, false);
                st.last_fan_write = Some(Instant::now());
            }
            self.apply_power_core(&mut st);
            self.apply_gpu_core(&mut st, true);
            if self.sg().sync_win_power {
                power::set_win_power_overlay(index);
            }
        }
        self.changed();
    }

    pub fn set_eco_cool(&self, on: bool) {
        {
            let mut s = self.sg();
            s.eco_cool = on;
            s.save();
        }
        if self.mode_index() == 0 {
            let mut st = self.lock();
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb));
        }
        self.changed();
    }

    pub fn set_fan(&self, mode: FanMode, f1: i32, f2: i32, announce: bool) {
        let (was, fan1, fan2);
        {
            let mut st = self.lock();
            // Max fan is a detour, not a destination: remember what it interrupted so leaving it puts the fans back under the
            // curve the owner drew rather than handing them to the firmware's own.
            was = self.sg().cur().fan;
            if mode == FanMode::Max && was != FanMode::Max {
                st.max_since = None;
                self.sg().fan_before_max = was as i32; // saved with S below
            }
            self.note_fan_mode(&mut st, mode);
            fan1 = st.p.curve.clamp_or_off(f1);
            fan2 = st.p.curve.clamp_or_off(f2);
            let mut s = self.sg();
            let c = s.cur_mut();
            c.fan = mode;
            c.fan1 = fan1;
            c.fan2 = fan2;
            s.save();
        }
        let leaving_max = was == FanMode::Max && mode != FanMode::Max;
        if self.guard_active.load(Ordering::SeqCst) && mode != FanMode::Max {
            self.say(&format!("Thermal guard is holding the fans; {} resumes when cool", CHOICE_FAN[choice_of(mode)]));
            self.changed();
            return;
        }
        // On battery the mode command carries who drives the fans (FansByBios), and that follows the fan mode: leaving Auto
        // has to take control back before the first level is written.
        let mut st = self.lock();
        if leaving_max {
            self.max_fan(&mut st, false, "Max fan off");
        }
        // The same with the screen off, where Auto and Curve hand the fans to the firmware (OnDisplay).
        let sent = self.on_battery.load(Ordering::Relaxed) || self.screen_off.load(Ordering::Relaxed);
        if sent {
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb));
        }
        self.apply_fan_core(&mut st, sent);
        st.last_fan_write = Some(Instant::now());
        let text = if announce {
            Some(match mode {
                FanMode::Max => "Max fan".to_string(),
                FanMode::Manual => format!("Fans {} / {}", self.rpm_st(&st, fan1), self.rpm_st(&st, fan2)),
                FanMode::Custom => "Fans on your curve".to_string(),
                FanMode::Auto => "Fans auto".to_string(),
            })
        } else {
            None
        };
        drop(st);
        if let Some(t) = text {
            self.say(&t);
        }
        self.changed();
    }

    pub fn toggle_max_fan(&self) {
        let (fan, before, f1, f2) = {
            let s = self.sg();
            (s.cur().fan, FanMode::from_int(s.fan_before_max), s.cur().fan1, s.cur().fan2)
        };
        self.set_fan(if fan == FanMode::Max { before } else { FanMode::Max }, f1, f2, false);
    }

    pub fn set_tdp_offset(&self, off: i32, announce: bool) {
        let max = self.lock().p.tdp_gain_max.max(0);
        {
            let mut s = self.sg();
            s.cur_mut().tdp_offset = off.clamp(0, max);
            s.save();
        }
        {
            let mut st = self.lock();
            self.apply_power_core(&mut st);
        }
        if announce {
            let o = self.sg().cur().tdp_offset;
            let t = self.current_tdp();
            self.say(&format!("Power gain +{o} W · {t} W budget"));
        }
        self.changed();
    }

    pub fn set_gpu(&self, lvl: GpuLevel, auto: bool, announce: bool) {
        {
            let mut s = self.sg();
            let c = s.cur_mut();
            c.gpu = lvl;
            c.gpu_auto = auto;
            s.save();
        }
        {
            let mut st = self.lock();
            self.apply_gpu_core(&mut st, true);
        }
        if announce {
            self.say(&format!("GPU {}", if auto { "auto".to_string() } else { format!("{lvl:?}") }));
        }
        self.changed();
    }

    pub fn set_key(&self, a: KeyAction) {
        let mut s = self.sg();
        s.key = a;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_key_command(&self, cmd: &str) {
        let mut s = self.sg();
        s.key_command = cmd.trim().to_string();
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_hotkeys(&self, on: bool) {
        let mut s = self.sg();
        s.hotkeys = on;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_eco_on_battery(&self, on: bool) {
        let mut s = self.sg();
        s.eco_on_battery = on;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_sync_win_power(&self, on: bool) {
        let mi = {
            let mut s = self.sg();
            s.sync_win_power = on;
            s.save();
            s.mode_index.clamp(0, 2)
        };
        if on {
            power::set_win_power_overlay(mi);
        }
        self.changed();
    }
    pub fn set_low_hz_on_battery(&self, on: bool) {
        let mut s = self.sg();
        s.low_hz_on_battery = on;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_tray_temp(&self, on: bool) {
        let mut s = self.sg();
        s.tray_temp = on;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_bench_pill(&self, on: bool) {
        let mut s = self.sg();
        s.bench_pill = on;
        s.save();
        drop(s);
        self.changed();
    }
    pub fn set_update_on_launch(&self, on: bool) {
        let mut s = self.sg();
        s.update_on_launch = on;
        s.save();
        drop(s);
        self.changed();
    }

    // ---------- park / reset ----------
    /// Leave the fans somewhere they can survive being left. We hold them by refreshing the firmware's user-defined state;
    /// stop refreshing and the firmware keeps the last level we wrote for about 120 s before its own curve resumes
    /// (research.md section 4). Quitting at an idle level and then starting a game would therefore leave the fans idle while the
    /// chips climb. Fallback is the level the curve uses when it cannot see a temperature at all, which is exactly the
    /// situation we are about to be in. Never writes lower than what is already set.
    pub fn park(&self) {
        self.park_quiet(false);
    }

    /// `quiet`: nothing is going to need the parting level raised: Windows is logging off or restarting, or a replacement
    /// build is starting this second. The level we leave behind is replayed by the firmware for about two minutes, which on a
    /// restart is most of the next boot.
    pub fn park_quiet(&self, quiet: bool) {
        // Mark shutdown before stopping the timers. A delayed resume re-apply takes the same lock, so it cannot start after the
        // handoff has begun.
        self.mark_stopping();
        // The timers are still alive until dispose, and any of them could undo what follows: the Max keep-alive re-sends
        // 0x27 {1}, the guard sends max, the heartbeat re-sends the mode without the BIOS byte. Stop them first so the last
        // word to the firmware is ours.
        self.pause_tickers();
        // Give the keyboard back before anything else. To paint it at all we switch Windows Dynamic Lighting off, and we were
        // never switching it back: quitting left the keyboard frozen on the last thing we wrote.
        self.give_back_win_lighting("release lighting", true);
        self.release_per_key();
        let (bios_ok, ro) = {
            let st = self.lock();
            (st.bios_ok, self.read_only_st(&st))
        };
        if !bios_ok || self.hw.is_demo() || ro {
            return;
        }
        // Max fan is a flag the firmware holds until something clears it, and once we have exited nothing will. Whatever we
        // were doing, the fans go back to the firmware before we go.
        let mut st = self.lock();
        let cur = st.cur_level1.max(st.cur_level2); // before max_fan(false), which may write the ceiling
        self.max_fan(&mut st, false, "Max fan off on exit");
        // The level is still written high on purpose. The firmware replays the last pair for about two minutes before its own
        // curve resumes, and that is the handover: a hot machine keeps its cooling across it.
        // cur is -1 until a level has actually been written, and in Max fan mode nothing ever writes one, so quiet + -1 used
        // to come out as 0. Quiet only means "do not raise a level we know"; not knowing one is exactly the case Fallback
        // exists for.
        let want = if quiet && cur >= 0 { cur } else { st.p.curve.fallback.max(cur) };
        // On the EC route the fans are handed back rather than parked: the EC resumes its own curve on its own clock once
        // manual mode is cleared, and there is no replay of the last level to survive.
        if st.route == FanRoute::Ec {
            self.release_ec_fans(&mut st, "exit");
        } else {
            self.write_levels(&mut st, want, want, "Fan level on exit", 0);
            log::write(&format!("parked fans at {want} and cleared max fan"));
        }
        // Then hand the fans to the firmware outright. The mode command's third byte is "fan control by BIOS": with it set
        // the firmware runs its own curve and ignores levels. Parking alone waited for the keep-alive to lapse and on the
        // Transcend 14 it did not: quitting with max fan on left both fans stopped at 101 C. The level above stays for
        // firmware that ignores the byte. The next start clears it again in apply_all before the first level is written.
        let m = if st.exit_mode >= 0 { st.exit_mode as u8 } else { self.mode_byte(&st) };
        if self.try_(&mut st, "Fans to the firmware on exit", |h| h.set_mode(m, true)) {
            log::write(&format!("fans handed to the firmware's own curve (mode 0x{m:02X}, fan control by BIOS)"));
        }
    }

    /// Put the machine back the way it was, then let the caller quit. Everything Ohman changes outside its own folder is
    /// undone here, vendor software first so the laptop has its own tools back.
    ///
    /// This exists because an owner panicked. He could not get his keyboard back, uninstalling did not help, and he had no
    /// route to the software he already knew. Anything that writes to firmware and switches off the vendor's own tools owes
    /// people a way out that does not depend on the author shipping a fix in time.
    ///
    /// The graphics mode is deliberately not reverted: changing it needs a restart and it is an explicit choice somebody
    /// made, so the dialog names it rather than silently undoing it.
    pub fn factory_reset(&self) -> String {
        let mut done: Vec<String> = Vec::new();
        self.set_ogh_tasks(false);
        done.push("re-enabled OMEN Gaming Hub's tasks".to_string());
        if self.give_back_win_lighting("reset lighting", false) {
            done.push("gave the keyboard back to Windows Dynamic Lighting".to_string());
        }
        {
            let top = crate::display::highest_hz();
            let (rh, lh) = {
                let s = self.sg();
                (s.refresh_hz, s.low_hz_on_battery)
            };
            if top > 0 && (rh > 0 || lh) && crate::display::current_hz() != top {
                crate::display::set_hz(top);
                done.push(format!("put the refresh rate back to {top} Hz"));
            }
        }
        let (bios_ok, ro) = {
            let st = self.lock();
            (st.bios_ok, self.read_only_st(&st))
        };
        if bios_ok && !self.hw.is_demo() && !ro {
            let mut st = self.lock();
            // Max off and a level written while the fans are still ours; after the mode command below hands them to the BIOS,
            // a level write is ignored (the #57 second step would not land).
            self.max_fan(&mut st, false, "Reset max fan");
            if st.route == FanRoute::Ec {
                self.release_ec_fans(&mut st, "reset");
            } else {
                let fb = st.p.curve.fallback;
                self.write_levels(&mut st, fb, fb, "Reset fan level", 0);
            }
            let bal = st.p.mode_balanced;
            self.try_(&mut st, "Reset mode", |h| h.set_mode(bal, true));
            st.exit_mode = bal as i32; // Park re-sends the mode on the way out; it must not undo this one
            done.push("set the mode back to balanced and handed the fans back".to_string());
        }
        self.reset_backlight(&mut done);
        self.release_per_key(); // after the backlight step: painting takes the keyboard again
        let mut sb = String::new();
        for d in &done {
            sb.push_str(&format!("  - {d}\r\n"));
        }
        log::write(&format!("factory reset: {}", done.join("; ")));
        sb
    }

    pub fn driver_for_none(&self) -> bool {
        self.lock().p.driver_for == DriverFor::NONE
    }

    /// OMEN-TAB ADDITION (limiter's copy only): the extra numbers the Omen Home page needs, resolved the way Ohman's own Home page
    /// resolves them (the owner's guard limits when set, else the profile's). Read-only, takes the locks briefly (inner -> settings).
    pub fn host_extra(&self) -> HostExtra {
        let driver_ready = self.driver_ready(); // before the lock: it may take it itself
        let driver_nudge = self.driver_nudge(); // Home's blue driver note (takes the locks itself, so before ours)
        let drv_busy = self.driver_busy.load(Ordering::SeqCst);
        let drv_progress = self.driver_progress_text();
        let demo = self.hw.is_demo();
        let drv_ver = if demo { None } else { crate::driver::installed_version() };
        let drv_installed = demo || drv_ver.is_some();
        let drv_outdated = !demo && drv_ver.is_some_and(|v| v < crate::driver::MIN_VERSION);
        let drv_name = drv_ver.map(|v| format!("PawnIO {}", crate::engine::driver::version_text(v))).unwrap_or_default();
        let drv_min = crate::engine::driver::version_text(crate::driver::MIN_VERSION);
        let drv_intel = demo || crate::cpu::is_intel();
        let st = self.lock();
        let s = self.sg();
        let g = &st.p.guard;
        let pick = |own: i32, prof: i32| if own > 0 { own } else { prof };
        let short = {
            let m = st.model.trim();
            let m = m.strip_prefix("HP ").unwrap_or(m);
            let m = m.split(" - ").next().unwrap_or(m);
            let m = m.split('(').next().unwrap_or(m);
            m.replace(" Gaming Laptop PC", "").replace(" Gaming Laptop", "").replace(" Laptop PC", "").replace(" Laptop", "").trim().to_string()
        };
        HostExtra {
            has_gpu_power: st.p.has_gpu_power,
            gpu_level: s.cur().gpu as i32,
            gpu_auto: s.cur().gpu_auto,
            guard_cpu_hot: pick(s.guard_cpu, g.cpu_hot),
            guard_chassis_hot: pick(s.guard_chassis, g.chassis_hot),
            warn_at: g.warn_at,
            use_chassis: st.p.curve.use_chassis,
            chassis_now: self.lv().guard_chassis,
            heartbeat_age: st.last_heartbeat.map(|t| t.elapsed().as_secs_f64()),
            heartbeat_sec: s.heartbeat_sec,
            short_model: short,
            verified: st.p.verified,
            info_dismissed: s.info_dismissed,
            cpu_pl1_known: st.p.cpu_pl1.is_some(),
            gpu_mode: st.gpu_mode,
            gpu_mode_pending: st.gpu_mode_pending,
            driver_ready,
            driver_nudge,
            ceiling: st.p.curve.ceiling,
            driver_busy: drv_busy,
            driver_progress: drv_progress,
            driver_installed: drv_installed,
            driver_outdated: drv_outdated,
            driver_name: drv_name,
            driver_min: drv_min,
            driver_intel: drv_intel,
            driver_use: s.driver_use,
            driver_pending: s.driver_restart_pending,
            driver_by_us: s.driver_installed_by_ohman,
            driver_why: st.driver_why.clone(),
            driver_fans_need: st.p.driver_for.contains(DriverFor::FAN_LEVELS),
            driver_route_ec: st.route == FanRoute::Ec,
            driver_has_cpu: st.cpu.is_some(),
            demo,
        }
    }
}

/// OMEN-TAB ADDITION: see `Engine::host_extra`.
#[derive(Clone, Debug, Default)]
pub struct HostExtra {
    pub has_gpu_power: bool,
    /// GpuLevel as an int: 0 Base, 1 Boost, 2 Max.
    pub gpu_level: i32,
    pub gpu_auto: bool,
    pub guard_cpu_hot: i32,
    pub guard_chassis_hot: i32,
    pub warn_at: i32,
    pub use_chassis: bool,
    pub chassis_now: i32,
    pub heartbeat_age: Option<f64>,
    pub heartbeat_sec: i32,
    pub short_model: String,
    pub verified: bool,
    pub info_dismissed: bool,
    pub cpu_pl1_known: bool,
    /// Settings page: graphics mode the firmware reports (-1 unknown) and the one written but not live yet, the driver state, the fan table top.
    pub gpu_mode: i32,
    pub gpu_mode_pending: i32,
    pub driver_ready: bool,
    /// Home page: the line of Ohman's blue driver note, or None when there is nothing to ask for.
    pub driver_nudge: Option<String>,
    pub ceiling: i32,
    /// Settings page, DRIVER row (the facts Ohman's own row reads): busy + its progress line, installed / outdated / version words,
    /// the switch, restart pending, installed by us, why it is not open, what it does here.
    pub driver_busy: bool,
    pub driver_progress: String,
    pub driver_installed: bool,
    pub driver_outdated: bool,
    pub driver_name: String,
    pub driver_min: String,
    pub driver_intel: bool,
    pub driver_use: bool,
    pub driver_pending: bool,
    pub driver_by_us: bool,
    pub driver_why: String,
    pub driver_fans_need: bool,
    pub driver_route_ec: bool,
    pub driver_has_cpu: bool,
    pub demo: bool,
}
