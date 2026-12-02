// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs part 2 (BenchSample, BenchRun, RunStore): one stored run and the bench\runs folder.
//
// Runs on disk: bench\runs\yyyyMMdd-HHmmss-exe.run, one small text file each. Summary keys first, so the history list reads only up
// to [hist]; then the frame-time histogram and one row a second. The file format is the C# one, key for key.
//
// PORT-NOTE: C# kept `Started` as a UTC DateTime. Here it is `started` = Unix seconds UTC (no chrono crate); `Civil` converts to
// UTC or to local time (kernel32 SystemTimeToTzSpecificLocalTime, declared by hand).
// PORT-NOTE: C# `Csv` chose ';' and the decimal comma from the machine's culture. Rust has no culture, so `csv(runs, semicolon)` takes
// that choice as a parameter (the UI passes false until a locale hook exists).

use crate::log;
use std::fs;
use std::path::{Path, PathBuf};

const KEEP: usize = 200;

// ------------------------------------------------------------------ dates
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SysTime {
    year: u16,
    month: u16,
    dow: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    ms: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SystemTimeToTzSpecificLocalTime(tz: *const core::ffi::c_void, utc: *const SysTime, local: *mut SysTime) -> i32;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Civil {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Civil {
    pub fn utc(unix: i64) -> Civil {
        let days = unix.div_euclid(86400);
        let secs = unix.rem_euclid(86400);
        let (y, m, d) = civil_from_days(days);
        Civil { year: y as i32, month: m as u32, day: d as u32, hour: (secs / 3600) as u32, minute: (secs % 3600 / 60) as u32, second: (secs % 60) as u32 }
    }
    pub fn to_unix(&self) -> i64 {
        days_from_civil(self.year as i64, self.month as i64, self.day as i64) * 86400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64
    }
    /// The same instant on this machine's wall clock (falls back to UTC when Windows cannot convert it).
    pub fn local(unix: i64) -> Civil {
        let u = Civil::utc(unix);
        let st = SysTime { year: u.year as u16, month: u.month as u16, dow: 0, day: u.day as u16, hour: u.hour as u16, minute: u.minute as u16, second: u.second as u16, ms: 0 };
        let mut out = SysTime::default();
        let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &st, &mut out) };
        if ok == 0 {
            return u;
        }
        Civil { year: out.year as i32, month: out.month as u32, day: out.day as u32, hour: out.hour as u32, minute: out.minute as u32, second: out.second as u32 }
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Now as Unix seconds UTC.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ------------------------------------------------------------------ one sample, one run
#[derive(Clone, Debug)]
pub struct BenchSample {
    pub t: f64,
    pub fps: f64,
    pub ft_max: f64,
    pub cpu_t: f64,
    pub gpu_t: f64,
    pub cpu_w: f64,
    pub gpu_w: f64,
    pub cpu_mhz: f64,
    pub gpu_load: f64,
    pub gpu_mhz: f64,
    pub fan1: i32,
    pub fan2: i32,
    pub power_limited: bool,
    pub limits_known: bool,
    /// The QPC window it covers, while the run is being built; not stored.
    pub q0: i64,
    pub q1: i64,
}

impl BenchSample {
    pub fn new() -> BenchSample {
        let n = f64::NAN;
        BenchSample { t: 0.0, fps: n, ft_max: n, cpu_t: n, gpu_t: n, cpu_w: n, gpu_w: n, cpu_mhz: n, gpu_load: n, gpu_mhz: n, fan1: -1, fan2: -1, power_limited: false, limits_known: false, q0: 0, q1: 0 }
    }
}

impl Default for BenchSample {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct BenchRun {
    pub id: String,
    pub exe: String,
    pub game: String,
    pub app: String,
    pub board: String,
    pub model: String,
    pub cpu: String,
    pub gpu: String,
    pub gpu_driver: String,
    pub mode: String,
    pub settings: String,
    pub present_mode: String,
    pub ended: String,
    /// Unix seconds, UTC.
    pub started: i64,
    pub mode_index: i32,
    pub res_w: i32,
    pub res_h: i32,
    pub hz: i32,
    pub cap_fps: i32,
    pub on_ac: bool,
    pub guard_fired: bool,
    pub frame_gen: bool,
    /// Set when the run could not be written: it exists only in memory.
    pub save_error: String,
    /// Where it was read from; not stored.
    pub file: String,
    pub warm_sec: f64,
    pub measure_sec: f64,
    pub measured_sec: f64,
    pub frames: i32,
    pub ft_sum: f64,
    pub avg_fps: f64,
    pub low1: f64,
    pub low01: f64,
    pub ft_p50: f64,
    pub ft_p99: f64,
    pub stutter_pct: f64,
    pub cpu_t_avg: f64,
    pub cpu_t_max: f64,
    pub gpu_t_avg: f64,
    pub gpu_t_max: f64,
    pub cpu_w_avg: f64,
    pub cpu_w_max: f64,
    pub gpu_w_avg: f64,
    pub gpu_w_max: f64,
    pub cpu_mhz_avg: f64,
    pub cpu_mhz_max: f64,
    pub gpu_load_avg: f64,
    pub gpu_mhz_avg: f64,
    pub fan1_avg: f64,
    pub fan2_avg: f64,
    pub fan_max: f64,
    pub power_limited_pct: f64,
    pub cpu_t_end: f64,
    pub gpu_t_end: f64,
    /// How the fan columns read: levels times this, out of `fan_ceiling`.
    pub rpm_per_level: i32,
    pub fan_ceiling: i32,
    /// Frame-time histogram, 0.1 ms bins (bin = floor(ms * 10)), the last bin catching 100 ms and over.
    pub hist: Vec<i32>,
    pub samples: Vec<BenchSample>,
    pub has_samples: bool,
}

impl BenchRun {
    pub fn new() -> BenchRun {
        let n = f64::NAN;
        BenchRun {
            id: String::new(), exe: String::new(), game: String::new(), app: String::new(), board: String::new(), model: String::new(), cpu: String::new(),
            gpu: String::new(), gpu_driver: String::new(), mode: String::new(), settings: String::new(), present_mode: String::new(), ended: String::new(),
            started: 0, mode_index: 1, res_w: 0, res_h: 0, hz: 0, cap_fps: 0, on_ac: true, guard_fired: false, frame_gen: false,
            save_error: String::new(), file: String::new(), warm_sec: 0.0, measure_sec: 0.0, measured_sec: 0.0, frames: 0, ft_sum: 0.0, avg_fps: 0.0,
            low1: n, low01: n, ft_p50: 0.0, ft_p99: 0.0, stutter_pct: 0.0, cpu_t_avg: n, cpu_t_max: n, gpu_t_avg: n, gpu_t_max: n, cpu_w_avg: n, cpu_w_max: n,
            gpu_w_avg: n, gpu_w_max: n, cpu_mhz_avg: n, cpu_mhz_max: n, gpu_load_avg: n, gpu_mhz_avg: n, fan1_avg: n, fan2_avg: n, fan_max: n,
            power_limited_pct: n, cpu_t_end: n, gpu_t_end: n, rpm_per_level: 0, fan_ceiling: 0, hist: Vec::new(), samples: Vec::new(), has_samples: false,
        }
    }

    pub fn total_w(&self) -> f64 {
        if self.cpu_w_avg.is_nan() {
            self.gpu_w_avg
        } else if self.gpu_w_avg.is_nan() {
            self.cpu_w_avg
        } else {
            self.cpu_w_avg + self.gpu_w_avg
        }
    }
    pub fn fps_per_watt(&self) -> f64 {
        let w = self.total_w();
        if w > 1.0 { self.avg_fps / w } else { f64::NAN }
    }
    pub fn res(&self) -> String {
        if self.res_h > 0 { format!("{}p", self.res_h) } else { String::new() }
    }
    pub fn res_long(&self) -> String {
        if self.res_w > 0 { format!("{}\u{d7}{}", self.res_w, self.res_h) } else { String::new() }
    }
    pub fn local(&self) -> Civil {
        Civil::local(self.started)
    }
    /// "5 Nov"
    pub fn day(&self) -> String {
        let l = self.local();
        format!("{} {}", l.day, MONTHS[(l.month.clamp(1, 12) - 1) as usize])
    }
    /// Things a reader needs to know before trusting the number, in the order they matter.
    pub fn flags(&self) -> Vec<String> {
        let mut f = Vec::new();
        if !self.ended.is_empty() {
            f.push(format!("ended early: {}", self.ended));
        }
        if self.guard_fired {
            f.push("thermal guard stepped in".to_string());
        }
        if self.frame_gen {
            f.push("frame generation: timed on screen".to_string());
        }
        if self.cap_fps > 0 {
            f.push(format!("capped at {}", self.cap_fps));
        }
        f
    }
    /// The first of those in a word or two, for a list row.
    pub fn flag(&self) -> String {
        if !self.ended.is_empty() {
            "ended early".to_string()
        } else if self.guard_fired {
            "thermal guard".to_string()
        } else if self.frame_gen {
            "frame gen".to_string()
        } else if self.cap_fps > 0 {
            format!("capped {}", self.cap_fps)
        } else {
            String::new()
        }
    }
    /// Runs worth comparing: the same game at the same resolution in the same mode, both on the charger or both on battery.
    pub fn same_setup(&self, o: &BenchRun) -> bool {
        o.exe.eq_ignore_ascii_case(&self.exe) && o.mode_index == self.mode_index && o.res_w == self.res_w && o.res_h == self.res_h && o.on_ac == self.on_ac
    }
}

impl Default for BenchRun {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------------ the store
/// C# `RunStore`.
pub struct RunStore;

fn n(v: f64) -> String {
    if v.is_nan() || v.is_infinite() {
        return String::new();
    }
    let mut s = format!("{:.3}", v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" { "0".to_string() } else { s }
}
fn d(s: &str) -> f64 {
    s.trim().parse::<f64>().ok().filter(|v| !v.is_nan()).unwrap_or(f64::NAN)
}
fn i(s: &str) -> i32 {
    s.trim().parse::<i32>().unwrap_or(0)
}
fn clean(s: &str) -> String {
    s.replace(['\r', '\n'], " ").trim().to_string()
}
fn safe(id: &str) -> String {
    id.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

impl RunStore {
    pub fn dir() -> PathBuf {
        crate::meta::exe_dir().join("bench").join("runs")
    }

    pub fn save(r: &mut BenchRun) -> std::io::Result<()> {
        fs::create_dir_all(Self::dir())?;
        let mut sb = String::new();
        let mut kv = |k: &str, v: &str| {
            sb.push_str(k);
            sb.push('=');
            sb.push_str(&clean(v));
            sb.push('\n');
        };
        let u = Civil::utc(r.started);
        kv("v", "1");
        kv("id", &r.id);
        kv("exe", &r.exe);
        kv("game", &r.game);
        kv("started", &format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", u.year, u.month, u.day, u.hour, u.minute, u.second));
        kv("app", &r.app);
        kv("board", &r.board);
        kv("model", &r.model);
        kv("cpu", &r.cpu);
        kv("gpu", &r.gpu);
        kv("gpudriver", &r.gpu_driver);
        kv("mode", &r.mode);
        kv("modeindex", &r.mode_index.to_string());
        kv("ac", if r.on_ac { "1" } else { "0" });
        kv("res", &format!("{}x{}", r.res_w, r.res_h));
        kv("hz", &r.hz.to_string());
        kv("present", &r.present_mode);
        kv("settings", &r.settings);
        kv("warm_s", &n(r.warm_sec));
        kv("measure_s", &n(r.measure_sec));
        kv("measured_s", &n(r.measured_sec));
        kv("ended", &r.ended);
        kv("frames", &r.frames.to_string());
        kv("ft_sum", &n(r.ft_sum));
        kv("avg_fps", &n(r.avg_fps));
        kv("low1", &n(r.low1));
        kv("low01", &n(r.low01));
        kv("ft_p50", &n(r.ft_p50));
        kv("ft_p99", &n(r.ft_p99));
        kv("stutter_pct", &n(r.stutter_pct));
        kv("cap", &r.cap_fps.to_string());
        kv("guard", if r.guard_fired { "1" } else { "0" });
        kv("fg", if r.frame_gen { "1" } else { "0" });
        kv("cpu_t_avg", &n(r.cpu_t_avg));
        kv("cpu_t_max", &n(r.cpu_t_max));
        kv("cpu_t_end", &n(r.cpu_t_end));
        kv("gpu_t_avg", &n(r.gpu_t_avg));
        kv("gpu_t_max", &n(r.gpu_t_max));
        kv("gpu_t_end", &n(r.gpu_t_end));
        kv("cpu_w_avg", &n(r.cpu_w_avg));
        kv("cpu_w_max", &n(r.cpu_w_max));
        kv("gpu_w_avg", &n(r.gpu_w_avg));
        kv("gpu_w_max", &n(r.gpu_w_max));
        kv("cpu_mhz_avg", &n(r.cpu_mhz_avg));
        kv("cpu_mhz_max", &n(r.cpu_mhz_max));
        kv("gpu_load_avg", &n(r.gpu_load_avg));
        kv("gpu_mhz_avg", &n(r.gpu_mhz_avg));
        kv("fan1_avg", &n(r.fan1_avg));
        kv("fan2_avg", &n(r.fan2_avg));
        kv("fan_max", &n(r.fan_max));
        kv("rpm_per_level", &r.rpm_per_level.to_string());
        kv("fan_ceiling", &r.fan_ceiling.to_string());
        kv("power_limited_pct", &n(r.power_limited_pct));
        sb.push_str("[hist]\n");
        let mut first = true;
        for (idx, c) in r.hist.iter().enumerate() {
            if *c > 0 {
                if !first {
                    sb.push(',');
                }
                sb.push_str(&format!("{idx}:{c}"));
                first = false;
            }
        }
        sb.push_str("\n[samples]\nt,fps,ftmax,cput,gput,cpuw,gpuw,cpumhz,gpuload,gpumhz,fan1,fan2,plim\n");
        for s in &r.samples {
            let fan = |v: i32| if v < 0 { String::new() } else { v.to_string() };
            let plim = if !s.limits_known { "" } else if s.power_limited { "1" } else { "0" };
            sb.push_str(&format!(
                "{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                n(s.t), n(s.fps), n(s.ft_max), n(s.cpu_t), n(s.gpu_t), n(s.cpu_w), n(s.gpu_w), n(s.cpu_mhz), n(s.gpu_load), n(s.gpu_mhz), fan(s.fan1), fan(s.fan2), plim
            ));
        }
        let path = Self::dir().join(format!("{}.run", safe(&r.id)));
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        let res = fs::write(&tmp, sb.as_bytes()).and_then(|_| match fs::rename(&tmp, &path) {
            Ok(()) => Ok(()),
            Err(_) => fs::copy(&tmp, &path).map(|_| ()),
        });
        let _ = fs::remove_file(&tmp);
        res?;
        r.file = path.to_string_lossy().to_string();
        log::write(&format!("benchmark saved: {} {} frames, {} fps avg", r.id, r.frames, n(r.avg_fps)));
        Self::prune();
        Ok(())
    }

    fn prune() {
        let dir = Self::dir();
        let Ok(rd) = fs::read_dir(&dir) else { return };
        let mut files: Vec<PathBuf> = Vec::new();
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            if name.ends_with(".run.tmp") {
                let _ = fs::remove_file(&p); // left by a crash mid-save
            } else if name.ends_with(".run") {
                files.push(p);
            }
        }
        if files.len() <= KEEP {
            return;
        }
        files.sort(); // names are sortable UTC stamps
        for p in &files[..files.len() - KEEP] {
            let _ = fs::remove_file(p);
        }
    }

    /// Remove one stored run (#85: a run made on the wrong settings stayed in the history for good). Only the .run file the run was
    /// read from, and only when it sits directly in runs\, is ever deleted.
    pub fn delete(r: &BenchRun) -> bool {
        if r.file.is_empty() {
            return false;
        }
        let Ok(path) = std::path::absolute(&r.file) else { return false };
        let Ok(dir) = std::path::absolute(Self::dir()) else { return false };
        let same_dir = path.parent().map(|p| p.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(dir.to_string_lossy().trim_end_matches('\\'))).unwrap_or(false);
        let is_run = path.to_string_lossy().to_ascii_lowercase().ends_with(".run");
        if !same_dir || !is_run || !path.exists() {
            return false;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                log::write(&format!("benchmark deleted: {}", r.id));
                true
            }
            Err(ex) => {
                log::write(&format!("benchmark delete {}: {}", r.id, ex));
                false
            }
        }
    }

    /// Every run, newest first, summaries only.
    pub fn list() -> Vec<BenchRun> {
        let mut list = Vec::new();
        let dir = Self::dir();
        let Ok(rd) = fs::read_dir(&dir) else { return list };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".run")).collect();
        files.sort();
        for p in files.iter().rev() {
            if let Some(r) = Self::load(p, false) {
                list.push(r);
            }
        }
        list
    }

    pub fn full(summary: &BenchRun) -> BenchRun {
        if summary.has_samples || summary.file.is_empty() {
            return summary.clone();
        }
        Self::load(Path::new(&summary.file), true).unwrap_or_else(|| summary.clone())
    }

    fn load(path: &Path, full: bool) -> Option<BenchRun> {
        let text = match fs::read(path) {
            Ok(b) => String::from_utf8_lossy(&b).to_string(),
            Err(ex) => {
                log::write(&format!("run {}: {}", path.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(), ex));
                return None;
            }
        };
        let mut r = BenchRun::new();
        let mut section = String::new();
        let mut header = false;
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            if line.starts_with('[') {
                section = line.to_string();
                header = false;
                if !full {
                    break;
                }
                continue;
            }
            if section == "[hist]" {
                let mut bins: Vec<i32> = Vec::new();
                for p in line.split(',') {
                    let Some(c) = p.find(':') else { continue };
                    if c < 1 {
                        continue;
                    }
                    let (b, cnt) = (i(&p[..c]), i(&p[c + 1..]));
                    if !(0..=1000).contains(&b) || cnt <= 0 {
                        continue;
                    }
                    while bins.len() <= b as usize {
                        bins.push(0);
                    }
                    bins[b as usize] += cnt;
                }
                r.hist = bins;
                continue;
            }
            if section == "[samples]" {
                if !header {
                    header = true;
                    continue;
                }
                let f: Vec<&str> = line.split(',').collect();
                if f.len() < 12 {
                    continue;
                }
                let mut s = BenchSample::new();
                s.t = d(f[0]);
                s.fps = d(f[1]);
                s.ft_max = d(f[2]);
                s.cpu_t = d(f[3]);
                s.gpu_t = d(f[4]);
                s.cpu_w = d(f[5]);
                s.gpu_w = d(f[6]);
                s.cpu_mhz = d(f[7]);
                s.gpu_load = d(f[8]);
                s.gpu_mhz = d(f[9]);
                s.fan1 = if f[10].is_empty() { -1 } else { i(f[10]) };
                s.fan2 = if f[11].is_empty() { -1 } else { i(f[11]) };
                s.power_limited = f.len() > 12 && f[12] == "1";
                s.limits_known = f.len() > 12 && !f[12].is_empty();
                r.samples.push(s);
                continue;
            }
            let Some(eq) = line.find('=') else { continue };
            if eq < 1 {
                continue;
            }
            let (k, v) = (&line[..eq], &line[eq + 1..]);
            match k {
                "id" => r.id = v.to_string(),
                "exe" => r.exe = v.to_string(),
                "game" => r.game = v.to_string(),
                "started" => {
                    // yyyy-MM-ddTHH:mm:ssZ
                    let b = v.trim_end_matches('Z');
                    let ok = (|| -> Option<i64> {
                        let (date, time) = b.split_once('T')?;
                        let mut dp = date.split('-');
                        let mut tp = time.split(':');
                        let c = Civil {
                            year: dp.next()?.parse().ok()?,
                            month: dp.next()?.parse().ok()?,
                            day: dp.next()?.parse().ok()?,
                            hour: tp.next()?.parse().ok()?,
                            minute: tp.next()?.parse().ok()?,
                            second: tp.next().and_then(|x| x.parse().ok()).unwrap_or(0),
                        };
                        Some(c.to_unix())
                    })();
                    if let Some(t) = ok {
                        r.started = t;
                    }
                }
                "app" => r.app = v.to_string(),
                "board" => r.board = v.to_string(),
                "model" => r.model = v.to_string(),
                "cpu" => r.cpu = v.to_string(),
                "gpu" => r.gpu = v.to_string(),
                "gpudriver" => r.gpu_driver = v.to_string(),
                "mode" => r.mode = v.to_string(),
                "modeindex" => r.mode_index = i(v).clamp(0, 2),
                "ac" => r.on_ac = v != "0",
                "res" => {
                    if let Some(x) = v.find('x') {
                        if x > 0 {
                            r.res_w = i(&v[..x]);
                            r.res_h = i(&v[x + 1..]);
                        }
                    }
                }
                "hz" => r.hz = i(v),
                "present" => r.present_mode = v.to_string(),
                "settings" => r.settings = v.to_string(),
                "warm_s" => r.warm_sec = d(v),
                "measure_s" => r.measure_sec = d(v),
                "measured_s" => r.measured_sec = d(v),
                "ended" => r.ended = v.to_string(),
                "frames" => r.frames = i(v),
                "ft_sum" => r.ft_sum = d(v),
                "avg_fps" => r.avg_fps = d(v),
                "low1" => r.low1 = d(v),
                "low01" => r.low01 = d(v),
                "ft_p50" => r.ft_p50 = d(v),
                "ft_p99" => r.ft_p99 = d(v),
                "stutter_pct" => r.stutter_pct = d(v),
                "cap" => r.cap_fps = i(v),
                "guard" => r.guard_fired = v == "1",
                "fg" => r.frame_gen = v == "1",
                "cpu_t_avg" => r.cpu_t_avg = d(v),
                "cpu_t_max" => r.cpu_t_max = d(v),
                "cpu_t_end" => r.cpu_t_end = d(v),
                "gpu_t_avg" => r.gpu_t_avg = d(v),
                "gpu_t_max" => r.gpu_t_max = d(v),
                "gpu_t_end" => r.gpu_t_end = d(v),
                "cpu_w_avg" => r.cpu_w_avg = d(v),
                "cpu_w_max" => r.cpu_w_max = d(v),
                "gpu_w_avg" => r.gpu_w_avg = d(v),
                "gpu_w_max" => r.gpu_w_max = d(v),
                "cpu_mhz_avg" => r.cpu_mhz_avg = d(v),
                "cpu_mhz_max" => r.cpu_mhz_max = d(v),
                "gpu_load_avg" => r.gpu_load_avg = d(v),
                "gpu_mhz_avg" => r.gpu_mhz_avg = d(v),
                "fan1_avg" => r.fan1_avg = d(v),
                "fan2_avg" => r.fan2_avg = d(v),
                "fan_max" => r.fan_max = d(v),
                "rpm_per_level" => r.rpm_per_level = i(v),
                "fan_ceiling" => r.fan_ceiling = i(v),
                "power_limited_pct" => r.power_limited_pct = d(v),
                _ => {}
            }
        }
        // The file's own name is its id: an id line that says otherwise is ignored, so nothing read from a run can point a later save
        // anywhere else.
        r.id = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        r.file = path.to_string_lossy().to_string();
        if r.frames <= 0 || !(r.avg_fps > 0.0) || r.avg_fps.is_infinite() {
            return None;
        }
        r.has_samples = full;
        Some(r)
    }

    /// A fan's average level in the unit the page shows it in: rpm, or percent of top speed on boards that report levels without a
    /// speed.
    pub fn fan_value(r: &BenchRun, level: f64) -> f64 {
        if level.is_nan() || level < 0.0 {
            return f64::NAN;
        }
        if r.rpm_per_level > 0 { level * r.rpm_per_level as f64 } else { 100.0 * level / (r.fan_ceiling.max(1)) as f64 }
    }

    /// Every run as one CSV row, for a spreadsheet. With `semicolon` the file uses ';' and the decimal comma, the way Excel opens a
    /// CSV where the list separator is ';' (most of Europe); otherwise commas and points.
    pub fn csv(runs: &[BenchRun], semicolon: bool) -> String {
        let sep = if semicolon { ';' } else { ',' };
        let num = |v: f64| -> String {
            let s = n(v);
            if semicolon { s.replace('.', ",") } else { s }
        };
        let q = |s: &str| -> String {
            if s.contains(sep) || s.contains('"') || s.contains('\n') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
        };
        let head = [
            "date", "game", "exe", "mode", "ac", "resolution", "hz", "settings", "measured_s", "frames", "avg_fps", "low1_fps", "low01_fps", "ft_p50_ms", "ft_p99_ms", "stutter_pct",
            "cpu_t_avg", "cpu_t_max", "gpu_t_avg", "gpu_t_max", "cpu_w", "gpu_w", "fan1", "fan2", "fan_unit", "flags",
        ];
        let mut sb = head.join(&sep.to_string());
        sb.push('\n');
        for r in runs {
            let l = r.local();
            let c = vec![
                format!("{:04}-{:02}-{:02} {:02}:{:02}", l.year, l.month, l.day, l.hour, l.minute),
                q(&r.game),
                q(&r.exe),
                r.mode.clone(),
                if r.on_ac { "AC".to_string() } else { "battery".to_string() },
                r.res_long().replace('\u{d7}', "x"),
                r.hz.to_string(),
                q(&r.settings),
                num(r.measured_sec),
                r.frames.to_string(),
                num(r.avg_fps),
                num(r.low1),
                num(r.low01),
                num(r.ft_p50),
                num(r.ft_p99),
                num(r.stutter_pct),
                num(r.cpu_t_avg),
                num(r.cpu_t_max),
                num(r.gpu_t_avg),
                num(r.gpu_t_max),
                num(r.cpu_w_avg),
                num(r.gpu_w_avg),
                num(Self::fan_value(r, r.fan1_avg).round_ties_even()),
                num(Self::fan_value(r, r.fan2_avg).round_ties_even()),
                if r.rpm_per_level > 0 { "rpm".to_string() } else { "%".to_string() },
                q(&r.flags().join("; ")),
            ];
            sb.push_str(&c.join(&sep.to_string()));
            sb.push('\n');
        }
        sb
    }
}
