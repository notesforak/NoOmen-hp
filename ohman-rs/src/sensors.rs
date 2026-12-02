// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Sensors.cs: extra sensors that do not need the BIOS: ACPI thermal zone + CPU utilisation, package power and the
// NVIDIA GPU (the GPU half lives in gpu.rs). All reads are best-effort and never fail the caller.
//
// PORT-NOTE (deviation, same numbers): the C# reads Windows performance counters through System.Diagnostics. Here they are read
// through the WMI formatted-performance classes (Win32_PerfFormattedData_Counters_ThermalZoneInformation /
// _ProcessorInformation, and the Energy Meter class when present), over the WMI wrapper we already have, instead of the PDH C
// API. Owner check: Home-page CPU load and clock should agree with Task Manager. If they do not, port PDH here.

use crate::cpu::CpuRegisters;
use crate::gpu::GpuReader;
use crate::log;
use crate::wmi::{Namespace, Object};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct SensorSnapshot {
    pub cpu_temp: f64,
    pub cpu_load: f64,
    pub cpu_mhz: f64,
    pub cpu_watts: f64,
    pub acpi_temp: f64,      // the hottest ACPI zone, kept beside cpu_temp when the driver supplies that
    pub cpu_temp_now: f64,   // the single reading behind cpu_temp, before the median; for the report
    pub cpu_from_driver: bool, // cpu_temp is the package sensor read through the driver
    pub acpi_dead: bool,     // the zone sat on one number through real work ...
    pub acpi_moved: bool,    // ... / has changed at least once
    pub acpi_deci_kelvin: i32, // the zone's raw reading in tenths of a kelvin, 0 when there is none
    pub pl1: f64,
    pub pl2: f64,            // package power limits the CPU is holding (driver only)
    pub throttle: String,    // "" or why the CPU is being held back (driver only)
    pub gpu_read: Option<Instant>, // when the GPU numbers below were actually measured
    pub gpu_temp: f64,
    pub gpu_load: f64,
    pub gpu_watts: f64,
    pub gpu_mhz: f64,
    pub gpu_limits: u64,     // NVML clock event reasons (what holds the GPU clock back); u64::MAX = unknown
    pub gpu_asleep: bool,    // the dGPU was in D3 at the last check: gpu_temp is the reading from before it slept
    pub on_battery: bool,
    pub battery_percent: i32,
}

impl Default for SensorSnapshot {
    fn default() -> Self {
        SensorSnapshot {
            cpu_temp: f64::NAN,
            cpu_load: f64::NAN,
            cpu_mhz: f64::NAN,
            cpu_watts: f64::NAN,
            acpi_temp: f64::NAN,
            cpu_temp_now: f64::NAN,
            cpu_from_driver: false,
            acpi_dead: false,
            acpi_moved: false,
            acpi_deci_kelvin: 0,
            pl1: f64::NAN,
            pl2: f64::NAN,
            throttle: String::new(),
            gpu_read: None,
            gpu_temp: f64::NAN,
            gpu_load: f64::NAN,
            gpu_watts: f64::NAN,
            gpu_mhz: f64::NAN,
            gpu_limits: u64::MAX,
            gpu_asleep: false,
            on_battery: false,
            battery_percent: -1,
        }
    }
}

#[repr(C)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
}

const GPU_IDLE_MS: f64 = 30000.0;
const GPU_STALE_MS: f64 = 45000.0;
const GPU_TRAY_MS: i32 = 15000; // a busy GPU with the window shut: the curve still reads it, a third as often as GPU_STALE_MS allows
const ZONE_BUSY_LOAD: f64 = 40.0;
const ZONE_BUSY_SECONDS: f64 = 60.0;
const ZONE_COLD_BELOW: i32 = 3132; // 40 C in tenths of a kelvin
const WATTS_CEILING: f64 = 200.0;

type UpdatedFn = Arc<dyn Fn(&SensorSnapshot) + Send + Sync>;
type CpuSourceFn = Box<dyn Fn() -> Option<Arc<dyn CpuRegisters>> + Send + Sync>;

struct Shared {
    stop: AtomicBool,
    skip_gpu: AtomicBool, // set by the UI when the machine is running on the iGPU alone
    bench: AtomicBool,    // a benchmark is running: the GPU is read on every tick, while NVML makes that cheap
    interval_ms: AtomicI32,
    /// The constant an earlier session proved for a dead ACPI zone, so the next start does not spend its first busy minute
    /// believing it again.
    dead_zone_hint: AtomicI32,
    // One wait for the whole interval costs one timer interrupt instead of ten a second; the flag still ends it at once.
    wake: (Mutex<bool>, Condvar),
    last: Mutex<SensorSnapshot>,
    updated: Mutex<Option<UpdatedFn>>,
    /// Where the CPU's own registers are, when there is a driver. Asked on every tick rather than held, because the engine
    /// opens and closes them as the driver is installed and removed.
    cpu_source: Mutex<Option<CpuSourceFn>>,
}

impl Shared {
    fn wake_set(&self) {
        *self.wake.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.1.notify_all();
    }
    fn wake_reset(&self) {
        *self.wake.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
    fn wait(&self, ms: u64) {
        let guard = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.wake.1.wait_timeout_while(guard, Duration::from_millis(ms), |set| !*set);
    }
}

pub struct Sensors {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for Sensors {
    fn default() -> Self {
        Self::new()
    }
}

impl Sensors {
    pub fn new() -> Sensors {
        Sensors {
            shared: Arc::new(Shared {
                stop: AtomicBool::new(false),
                skip_gpu: AtomicBool::new(false),
                bench: AtomicBool::new(false),
                interval_ms: AtomicI32::new(2000),
                dead_zone_hint: AtomicI32::new(0),
                wake: (Mutex::new(false), Condvar::new()),
                last: Mutex::new(SensorSnapshot::default()),
                updated: Mutex::new(None),
                cpu_source: Mutex::new(None),
            }),
            worker: Mutex::new(None),
        }
    }

    pub fn set_updated(&self, f: impl Fn(&SensorSnapshot) + Send + Sync + 'static) {
        *self.shared.updated.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
    }
    pub fn set_cpu_source(&self, f: impl Fn() -> Option<Arc<dyn CpuRegisters>> + Send + Sync + 'static) {
        *self.shared.cpu_source.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
    }
    pub fn set_skip_gpu(&self, on: bool) {
        self.shared.skip_gpu.store(on, Ordering::Relaxed);
    }
    pub fn set_bench(&self, on: bool) {
        self.shared.bench.store(on, Ordering::Relaxed);
    }
    pub fn set_dead_zone_hint(&self, deci_kelvin: i32) {
        self.shared.dead_zone_hint.store(deci_kelvin, Ordering::Relaxed);
    }
    /// The most recent published reading.
    pub fn latest(&self) -> SensorSnapshot {
        self.shared.last.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_interval(&self, ms: i32) {
        let now = ms.max(500);
        if now == self.shared.interval_ms.load(Ordering::Relaxed) {
            return;
        }
        self.shared.interval_ms.store(now, Ordering::Relaxed);
        if now < 3000 {
            self.shared.wake_set(); // going faster: take the next reading now rather than after the old wait
        }
    }

    pub fn start(&self) {
        let mut w = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if w.is_some() {
            return;
        }
        let shared = self.shared.clone();
        let handle = std::thread::Builder::new().name("sensors".into()).spawn(move || Worker::new(shared).run());
        if let Ok(h) = handle {
            *w = Some(h);
        }
    }

    pub fn dispose(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.wake_set();
        let handle = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        // The worker owns all sensor reads; wait for it to leave its loop. Bounded: a read that hangs (a stuck WMI query,
        // nvidia-smi taking its 4.5 s) must not hold up quitting. Past the cap the thread goes with the process.
        if let Some(h) = handle {
            if h.thread().id() != std::thread::current().id() {
                let deadline = Instant::now() + Duration::from_millis(3000);
                while !h.is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if h.is_finished() {
                    let _ = h.join();
                }
            }
        }
    }

    /// The hottest ACPI zone right now, in degrees C, or NaN: the same 283..398 K window the sensor loop applies, for the
    /// reports, so that the number they print is the number the panel would show.
    pub fn acpi_zone_once() -> f64 {
        let mut hot = f64::NAN;
        if let Ok(ns) = Namespace::connect(r"root\cimv2") {
            if let Ok(rows) = ns.query(THERMAL_QUERY) {
                for r in rows {
                    if let Some(k) = num(&r, "Temperature") {
                        if (283.0..=398.0).contains(&k) && (hot.is_nan() || k > hot) {
                            hot = k;
                        }
                    }
                }
            }
        }
        if hot.is_nan() { hot } else { (hot - 273.15).round_ties_even() }
    }
}

impl Drop for Sensors {
    fn drop(&mut self) {
        self.dispose();
    }
}

const THERMAL_QUERY: &str = "SELECT Name, Temperature FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation";
const CPU_QUERY: &str = "SELECT PercentProcessorUtility, PercentProcessorPerformance, ProcessorFrequency FROM Win32_PerfFormattedData_Counters_ProcessorInformation WHERE Name='_Total'";
const ENERGY_QUERY: &str = "SELECT Name, Power FROM Win32_PerfFormattedData_EnergyMeter_EnergyMeter";

/// A numeric WMI property (WMI hands uint64 over as a string; VariantToString renders the others the same way).
fn num(row: &Object, name: &str) -> Option<f64> {
    row.string(name)?.trim().parse::<f64>().ok()
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round_ties_even() / 10.0
}

/// Three readings, middle one wins.
fn median3(a: f64, b: f64, c: f64) -> f64 {
    a.min(b).max(a.max(b).min(c))
}

struct Worker {
    shared: Arc<Shared>,
    ns: Option<Namespace>,
    gpu: Option<GpuReader>,
    thermal_names: Vec<String>,
    cpu_counters: bool,
    power_name: Option<String>,
    // Asking nvidia-smi anything wakes the discrete GPU. On a hybrid laptop, asking every few seconds stops it ever reaching
    // its deepest idle state, which costs several watts and shows up as a warmer chassis and busier fans. So: ask at the
    // normal rate while the GPU is doing something, and back off hard once it goes quiet.
    gpu_quiet: i32,
    last_nv: Option<Instant>,
    cpu_poll_failures: i32,
    disagreement_logged: bool,
    // An ACPI zone that is not the CPU. On 8C99 and 8BAA the only zone in range reads 27.9 C whatever the machine is doing
    // (#115, #117), and without the driver that number was the CPU temperature, which then idled the fans under any load
    // that was not also the GPU's (#113). A zone is called dead only on its own evidence: it has not changed by a tenth of
    // a degree since this process started, through a minute of ticks with the CPU at 40 % or more, and the number it sits on
    // is under 40 C. A chip held at its throttle point also reads one number for minutes, and calling that zone dead would
    // take the fans off a CPU at 95. One change, ever, and it is alive again.
    zone_first: i32,
    zone_moved: bool,
    zone_busy: f64,
    zone_tick: Option<Instant>,
    // A temperature is worth acting on only if it is still there a moment later: median of three (measured: 3 of 64 samples
    // at or above 90 while the floor was 55, enough to latch the thermal guard).
    recent: [f64; 3],
    recent_count: i32,
    temp_from_driver: bool,
    // The Energy Meter counter is an energy delta divided by the sampling window, so a short or missed window reports a number
    // the package cannot physically draw. Drop those, then take the median of three.
    watts_avg: f64,
    recent_watts: [f64; 3],
    recent_watts_count: i32,
    watts_from_driver: bool,
}

impl Worker {
    fn new(shared: Arc<Shared>) -> Worker {
        Worker {
            shared,
            ns: None,
            gpu: None,
            thermal_names: Vec::new(),
            cpu_counters: false,
            power_name: None,
            gpu_quiet: 0,
            last_nv: None,
            cpu_poll_failures: 0,
            disagreement_logged: false,
            zone_first: 0,
            zone_moved: false,
            zone_busy: 0.0,
            zone_tick: None,
            recent: [0.0; 3],
            recent_count: 0,
            temp_from_driver: false,
            watts_avg: f64::NAN,
            recent_watts: [0.0; 3],
            recent_watts_count: 0,
            watts_from_driver: false,
        }
    }

    fn steady(&mut self, now: f64) -> f64 {
        if now.is_nan() {
            self.recent_count = 0;
            return now;
        }
        self.recent[2] = self.recent[1];
        self.recent[1] = self.recent[0];
        self.recent[0] = now;
        if self.recent_count < 3 {
            self.recent_count += 1;
            if self.recent_count < 3 {
                return now;
            }
        }
        median3(self.recent[0], self.recent[1], self.recent[2])
    }

    fn watts(&mut self, w: f64) -> f64 {
        if w <= 0.0 || w > WATTS_CEILING {
            return self.watts_avg; // nothing believable this time; keep what we had
        }
        self.recent_watts[2] = self.recent_watts[1];
        self.recent_watts[1] = self.recent_watts[0];
        self.recent_watts[0] = w;
        if self.recent_watts_count < 3 {
            self.recent_watts_count += 1;
            if self.recent_watts_count < 3 {
                self.watts_avg = w;
                return w;
            }
        }
        self.watts_avg = median3(self.recent_watts[0], self.recent_watts[1], self.recent_watts[2]);
        self.watts_avg
    }

    /// Counter setup takes seconds the first time; it runs on the worker so the window is not held back.
    fn init_counters(&mut self) {
        match Namespace::connect(r"root\cimv2") {
            Ok(ns) => self.ns = Some(ns),
            Err(e) => {
                log::write(&format!("no thermal zone counter: {e}"));
                self.gpu = Some(GpuReader::new());
                return;
            }
        }
        let ns = self.ns.as_ref().expect("namespace just set");
        // Machines expose several ACPI thermal zones and the order means nothing: one is as likely to be a skin sensor, or a
        // constant, as the processor. Keep every zone that reads like a temperature and take the hottest on each poll.
        match ns.query(THERMAL_QUERY) {
            Ok(rows) => {
                let total = rows.len();
                let mut live = Vec::new();
                for r in &rows {
                    if let (Some(name), Some(k)) = (r.string("Name"), num(r, "Temperature")) {
                        if (283.0..=398.0).contains(&k) {
                            live.push(name); // 10 C to 125 C; anything else is not a temperature
                        }
                    }
                }
                if !live.is_empty() {
                    log::write(&format!("thermal zones: {} usable of {}, hottest wins each poll", live.len(), total));
                } else {
                    log::write(&format!("no usable thermal zone among {total}; CPU temperature unavailable"));
                }
                self.thermal_names = live;
            }
            Err(e) => log::write(&format!("no thermal zone counter: {e}")),
        }
        match ns.query(CPU_QUERY) {
            Ok(rows) if !rows.is_empty() => self.cpu_counters = true,
            Ok(_) => log::write("no cpu util counter: class returned nothing"),
            Err(e) => log::write(&format!("no cpu util counter: {e}")),
        }
        // CPU package power: the Energy Meter counters (Intel RAPL through Windows' energy metering interface, no driver needed)
        match ns.query(ENERGY_QUERY) {
            Ok(rows) => {
                for r in &rows {
                    if let Some(name) = r.string("Name") {
                        if name.to_uppercase().contains("PKG") {
                            log::write(&format!("cpu power counter: {name}"));
                            self.power_name = Some(name);
                            break;
                        }
                    }
                }
            }
            Err(e) => log::write(&format!("no cpu power counter: {e}")),
        }
        self.gpu = Some(GpuReader::new());
    }

    fn run(mut self) {
        self.init_counters();
        // The first read of a delta counter has no window to divide by, so it is thrown away and the panel shows "--" until
        // the second one. Run the first few passes fast whatever rate is configured, so a window that opens straight into the
        // tray-rate or battery-rate schedule still has real numbers in it.
        let mut warm = 3;
        let shared = self.shared.clone();
        while !shared.stop.load(Ordering::SeqCst) {
            shared.wake_reset();
            self.tick();
            if shared.stop.load(Ordering::SeqCst) {
                break; // Dispose may have set wake before the reset above; do not sleep through it
            }
            let interval = shared.interval_ms.load(Ordering::Relaxed).max(1) as u64;
            shared.wait(if warm > 0 { interval.min(1000) } else { interval });
            if warm > 0 {
                warm -= 1;
            }
        }
        if let Some(g) = self.gpu.as_mut() {
            g.close_nvml();
        }
    }

    fn tick(&mut self) {
        let shared = self.shared.clone();
        let mut s = SensorSnapshot::default();
        // The die is read first, a whole interval after this thread last did anything. It answers in under a millisecond and
        // takes a few hundred to settle, so read after the (not free) counters below it reports the transient our own
        // measurement just caused: measured, a median of 68 that way against a floor of 55 free-running.
        let mut driver_watts = f64::NAN;
        let mut die = f64::NAN;
        let mut driver_mhz = f64::NAN;
        let cpu = shared.cpu_source.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|f| f());
        if let Some(cpu) = cpu {
            match cpu.poll() {
                Ok(ct) => {
                    die = ct.die_temp;
                    if ct.pl1_on {
                        s.pl1 = ct.pl1;
                    }
                    if ct.pl2_on {
                        s.pl2 = ct.pl2;
                    }
                    s.throttle = ct.throttle.clone();
                    driver_watts = ct.watts;
                    driver_mhz = ct.mhz;
                }
                Err(e) => {
                    if self.cpu_poll_failures == 0 {
                        log::write(&format!("driver cpu poll: {e}"));
                    }
                    self.cpu_poll_failures += 1;
                }
            }
        }
        if self.ns.is_none() {
            self.ns = Namespace::connect(r"root\cimv2").ok();
        }
        // The same 283..398 K window init_counters uses, applied on every read and not only the first. Taking the maximum
        // across zones means one zone reporting nonsense decides the answer for all of them.
        let mut hot = f64::NAN;
        if let Some(ns) = self.ns.as_ref() {
            if let Ok(rows) = ns.query(THERMAL_QUERY) {
                for r in &rows {
                    if let (Some(name), Some(k)) = (r.string("Name"), num(r, "Temperature")) {
                        if self.thermal_names.contains(&name) && (283.0..=398.0).contains(&k) && (hot.is_nan() || k > hot) {
                            hot = k;
                        }
                    }
                }
            }
        }
        if !hot.is_nan() {
            s.acpi_temp = round1(hot - 273.15);
            s.acpi_deci_kelvin = (hot * 10.0).round_ties_even() as i32;
            if self.zone_first == 0 {
                self.zone_first = s.acpi_deci_kelvin;
            } else if s.acpi_deci_kelvin != self.zone_first {
                self.zone_moved = true;
            }
            s.acpi_moved = self.zone_moved;
            let hint = shared.dead_zone_hint.load(Ordering::Relaxed);
            s.acpi_dead = !self.zone_moved && s.acpi_deci_kelvin < ZONE_COLD_BELOW && (self.zone_busy >= ZONE_BUSY_SECONDS || s.acpi_deci_kelvin == hint);
        }
        // The driver's number wins where there is one: it is the package sensor itself, not whichever zone the firmware chose
        // to expose. A dead zone is no reading at all: "--" on the panel and the curve's own answer to having none.
        s.cpu_from_driver = !die.is_nan();
        s.cpu_temp_now = if s.cpu_from_driver {
            die
        } else if s.acpi_dead {
            f64::NAN
        } else {
            s.acpi_temp
        };
        // The die and the ACPI zone are not the same numbers, and a median that ranks one against the other after a source
        // change reports a temperature neither produced.
        if s.cpu_from_driver != self.temp_from_driver {
            self.temp_from_driver = s.cpu_from_driver;
            self.recent_count = 0;
        }
        s.cpu_temp = self.steady(s.cpu_temp_now);
        if !self.disagreement_logged && s.cpu_from_driver && !s.acpi_temp.is_nan() && (s.cpu_temp - s.acpi_temp).abs() > 15.0 {
            self.disagreement_logged = true;
            log::write(&format!("cpu temperature: the driver reads {:.0}, the ACPI zone {:.0}; the driver's number is used", s.cpu_temp, s.acpi_temp));
        }
        // Processor counters: load, and the real clock = base frequency x "% Processor Performance".
        let mut cpu_row: Option<(Option<f64>, Option<f64>, Option<f64>)> = None;
        if self.cpu_counters {
            if let Some(ns) = self.ns.as_ref() {
                if let Ok(rows) = ns.query(CPU_QUERY) {
                    if let Some(r) = rows.first() {
                        cpu_row = Some((num(r, "PercentProcessorUtility"), num(r, "PercentProcessorPerformance"), num(r, "ProcessorFrequency")));
                    }
                }
            }
        }
        if let Some((Some(util), _, _)) = cpu_row {
            s.cpu_load = util.min(100.0);
        }
        // The load just read covers the time since the last tick; count it against the zone while the zone has still never
        // moved. Capped, so one long tray-rate gap is not most of the minute by itself.
        let tick_at = Instant::now();
        if !self.zone_moved && self.zone_first != 0 && s.cpu_load >= ZONE_BUSY_LOAD {
            if let Some(prev) = self.zone_tick {
                self.zone_busy += (tick_at - prev).as_secs_f64().min(10.0);
            }
        }
        self.zone_tick = Some(tick_at);
        if let Some((_, pct, base)) = cpu_row {
            if let Some(base) = base {
                // "Processor Frequency" is the *base* clock on most machines and never moves. "% Processor Performance"
                // tracks the real clock as a percentage of base. Without the percentage there is no way to know the real
                // clock, and the base one dressed up as the current one is exactly what got reported: show nothing instead.
                s.cpu_mhz = match pct {
                    Some(p) if p > 1.0 && p < 500.0 => base * p / 100.0,
                    _ => f64::NAN,
                };
            }
        }
        // The CPU's own answer wins. The counter above is a sampled estimate of the same ratio.
        if !driver_mhz.is_nan() {
            s.cpu_mhz = driver_mhz;
        }
        // Package power from the energy counter the driver reads, when there is one. RAPL through the driver and the Energy
        // Meter counter are the same quantity but not the same numbers, so a switch of source restarts the median.
        let from_driver = !driver_watts.is_nan();
        if from_driver != self.watts_from_driver {
            self.watts_from_driver = from_driver;
            self.recent_watts_count = 0;
        }
        if from_driver {
            s.cpu_watts = self.watts(driver_watts);
        } else if let Some(name) = self.power_name.clone() {
            let mut p = f64::NAN;
            if let Some(ns) = self.ns.as_ref() {
                if let Ok(rows) = ns.query(ENERGY_QUERY) {
                    for r in &rows {
                        if r.string("Name").as_deref() == Some(name.as_str()) {
                            if let Some(v) = num(r, "Power") {
                                p = v;
                            }
                        }
                    }
                }
            }
            if !p.is_nan() {
                s.cpu_watts = self.watts(p / 1000.0);
            }
        }
        let mut ps = SystemPowerStatus { ac_line_status: 255, battery_flag: 0, battery_life_percent: 255, system_status_flag: 0, battery_life_time: 0, battery_full_life_time: 0 };
        if unsafe { GetSystemPowerStatus(&mut ps) } != 0 {
            s.on_battery = ps.ac_line_status == 0;
            s.battery_percent = if ps.battery_life_percent == 255 { 100 } else { ps.battery_life_percent as i32 };
        }
        // nvidia-smi wakes the discrete GPU; ask it every other tick and keep the previous numbers in between
        let can_gpu = self.gpu.as_ref().is_some_and(|g| g.available());
        if can_gpu && !shared.skip_gpu.load(Ordering::Relaxed) && self.due_for_gpu(&s) {
            self.last_nv = Some(Instant::now());
            if let Some(g) = self.gpu.as_mut() {
                g.read(&mut s);
            }
            self.note_gpu_activity(&s);
            if self.gpu_quiet >= 3 {
                if let Some(g) = self.gpu.as_mut() {
                    g.close_nvml(); // quiet: let it sleep, nothing of ours held open
                }
            }
            if !s.gpu_temp.is_nan() {
                s.gpu_read = Some(Instant::now());
            }
        } else {
            let last = shared.last.lock().unwrap_or_else(|e| e.into_inner());
            s.gpu_temp = last.gpu_temp;
            s.gpu_load = last.gpu_load;
            s.gpu_watts = last.gpu_watts;
            s.gpu_mhz = last.gpu_mhz;
            s.gpu_limits = last.gpu_limits;
            s.gpu_read = last.gpu_read;
            s.gpu_asleep = last.gpu_asleep;
        }
        // Carrying the last number forward is fine for a display; it is not fine for the fan curve, which would believe an
        // idle GPU while a job heats it up between two backed-off reads.
        if let Some(t) = s.gpu_read {
            if t.elapsed().as_secs_f64() * 1000.0 > GPU_STALE_MS {
                s.gpu_temp = f64::NAN;
                s.gpu_load = f64::NAN;
                s.gpu_watts = f64::NAN;
                s.gpu_mhz = f64::NAN;
                s.gpu_limits = u64::MAX;
            }
        }
        // Publish unless shutting down. (Dispose joins this thread, so the callback below completes before it returns.)
        if !shared.stop.load(Ordering::SeqCst) {
            *shared.last.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
            let cb = shared.updated.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(cb) = cb {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(&s)));
            }
        }
    }

    /// Every other tick while the GPU is busy; every 30 s once it has been idle three times running. Work that could be
    /// heating the GPU almost always shows on the CPU first, so a busy CPU brings the rate back at once.
    fn due_for_gpu(&mut self, s: &SensorSnapshot) -> bool {
        let shared = self.shared.clone();
        let interval = shared.interval_ms.load(Ordering::Relaxed);
        let cpu_busy = !s.cpu_load.is_nan() && s.cpu_load > 25.0;
        // With the window shut (the tray rates are 5 s and slower) nobody is watching the GPU numbers; only the fan curve
        // reads them, so a busy GPU is asked every 15 s at the most often, well inside GPU_STALE_MS (45 s). A lag spike every
        // 10 s while gaming was reported (#72). The thermal guard never used the GPU, so it is unaffected.
        let mut want: f64 = if self.gpu_quiet >= 3 && !cpu_busy {
            GPU_IDLE_MS
        } else {
            let base = if interval >= 5000 { GPU_TRAY_MS } else { 4000 };
            base.max(interval * 2) as f64
        };
        // A benchmark wants a GPU reading a second, only through NVML in process (about 10 ms a read on a held session);
        // nvidia-smi costs a process and an NVML init each time, which is the stutter #72 was about. Not a quiet GPU: its
        // session is closed after every quiet read. And not through nvidia-smi at all: a run on a machine without NVML keeps
        // the tray's pace, or the run would measure its own hitches.
        if shared.bench.load(Ordering::Relaxed) {
            let nvml = self.gpu.as_ref().is_some_and(|g| g.nvml_usable());
            if nvml {
                if self.gpu_quiet < 3 {
                    want = want.min((interval - 100) as f64);
                }
            } else {
                want = want.max(GPU_TRAY_MS as f64);
            }
        }
        // Asleep, the check below reads Windows' device record and does not wake it, so look often: a GPU that wakes for a
        // load is read within seconds instead of after the idle interval (#95).
        let last_asleep = shared.last.lock().unwrap_or_else(|e| e.into_inner()).gpu_asleep;
        if last_asleep {
            want = want.min(4000.0);
        }
        if let Some(t) = self.last_nv {
            if (t.elapsed().as_secs_f64() * 1000.0) < want {
                return false;
            }
        }
        // Asking nvidia-smi anything wakes the GPU to answer, and a hybrid laptop's dGPU spends most of its day asleep. One
        // owner saw it pinned awake at 60-100 W idle. Asleep is also the answer: it is cool. It cannot heat up while it
        // sleeps, so its last reading stays good for the display (not for the fan curve: it is the temperature it went to
        // sleep at, flagged so the curve does not hold the fans on it for hours after a game (#95)); its load, power, clock
        // and limits do not stay good: a GPU in D3 does nothing.
        let asleep = self.gpu.as_ref().is_some_and(|g| g.asleep());
        if asleep {
            if let Some(g) = self.gpu.as_mut() {
                g.close_nvml();
            }
            self.last_nv = Some(Instant::now());
            let mut last = shared.last.lock().unwrap_or_else(|e| e.into_inner());
            last.gpu_asleep = true;
            if last.gpu_read.is_some() {
                last.gpu_read = Some(Instant::now());
                last.gpu_load = 0.0;
                last.gpu_watts = 0.0;
                last.gpu_mhz = f64::NAN;
                last.gpu_limits = u64::MAX;
            }
            return false;
        }
        true
    }

    fn note_gpu_activity(&mut self, s: &SensorSnapshot) {
        let busy = (!s.gpu_load.is_nan() && s.gpu_load > 1.0) || (!s.gpu_watts.is_nan() && s.gpu_watts >= 12.0);
        if busy {
            self.gpu_quiet = 0;
        } else if self.gpu_quiet < 100 {
            self.gpu_quiet += 1;
        }
    }
}
