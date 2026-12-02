//! All-day battery recording, done by the tray process.
//!
//! The tray saves one reading a minute into the same files the dashboard uses
//! (`history.csv` and `daily.csv`), so the dashboard shows the whole day even
//! when its window was closed. A switch file turns this on or off, and a
//! heartbeat file tells the dashboard the tray is recording, so the two never
//! both write the same minute.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const READ_EVERY: Duration = Duration::from_secs(15);
const SAMPLE_EVERY: u64 = 60;
const WINDOW_SECS: u64 = 24 * 3600;
const MAX_SAMPLES: usize = 24 * 60;
const MAX_DAYS: usize = 400;
/// The tray counts as "recording" if it wrote its heartbeat this recently.
const ALIVE_SECS: u64 = 150;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("hp-charge-limit-desktop"))
}

fn file(name: &str) -> Option<PathBuf> {
    data_dir().map(|dir| dir.join(name))
}

// ------------------------------------------------------------------ the switch

/// Whether all-day recording is on. On unless the user turned it off.
pub fn enabled() -> bool {
    file("record_all_day")
        .and_then(|path| fs::read_to_string(path).ok())
        .is_none_or(|text| text.trim() != "0")
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    let path = file("record_all_day").ok_or("No data folder found")?;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(path, if on { "1" } else { "0" }).map_err(|e| e.to_string())
}

/// True while a tray is recording right now (switch on and heartbeat fresh).
pub fn tray_is_recording() -> bool {
    if !enabled() {
        return false;
    }
    file("tray_alive")
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|t| now_secs().saturating_sub(t) <= ALIVE_SECS)
}

fn beat() {
    if let Some(path) = file("tray_alive") {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, now_secs().to_string());
    }
}

// ------------------------------------------------------------------ local day

/// Offset of local time from UTC in seconds, found once. UTC if not found.
pub fn local_offset_secs() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| detect_offset().unwrap_or(0))
}

fn detect_offset() -> Option<i64> {
    #[cfg(windows)]
    let output = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "echo %time%"])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?
    };
    #[cfg(not(windows))]
    let output = std::process::Command::new("date")
        .arg("+%H:%M:%S")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut parts = text.trim().split(|c: char| c == ':' || c == '.' || c == ',');
    let h: i64 = parts.next()?.trim().parse().ok()?;
    let m: i64 = parts.next()?.trim().parse().ok()?;
    let s: i64 = parts.next()?.trim().parse().ok()?;
    let local = h * 3600 + m * 60 + s;
    let utc = (now_secs() % 86_400) as i64;
    let mut diff = local - utc;
    while diff > 14 * 3600 {
        diff -= 86_400;
    }
    while diff <= -12 * 3600 {
        diff += 86_400;
    }
    Some((diff as f64 / 900.0).round() as i64 * 900)
}

pub fn local_day(t: u64) -> u32 {
    ((t as i64 + local_offset_secs()) / 86_400).max(0) as u32
}

/// How many minutes a new reading stands for: the real time since the last
/// one, but at least 1 and at most 3. After a longer gap (sleep, app closed)
/// it counts as 1, so the time while nothing was recorded is not invented.
pub fn minutes_since(previous: Option<u64>, now: u64) -> u32 {
    match previous {
        Some(p) if now > p && now - p <= 180 => (((now - p) + 30) / 60).clamp(1, 3) as u32,
        _ => 1,
    }
}

// ------------------------------------------------------------------ one reading

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    Charging,
    Holding,
    Battery,
}

fn flow_of(on_ac: bool, status: &str, watts: f64) -> Flow {
    if !on_ac || status.to_ascii_lowercase().contains("discharg") {
        Flow::Battery
    } else if watts >= 0.5 {
        Flow::Charging
    } else {
        Flow::Holding
    }
}

fn flow_char(flow: Flow) -> char {
    match flow {
        Flow::Charging => 'c',
        Flow::Holding => 'h',
        Flow::Battery => 'b',
    }
}

#[derive(Default)]
struct Acc {
    sum: f64,
    n: u32,
    peak: f64,
}

/// What the last saved line of history.csv says.
fn last_sample() -> Option<(u64, char)> {
    let text = fs::read_to_string(file("history.csv")?).ok()?;
    let line = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let mut p = line.split(',');
    let t = p.next()?.parse().ok()?;
    p.next()?;
    p.next()?;
    let flow = p.next()?.chars().next()?;
    Some((t, flow))
}

/// Keeps only the last 24 hours in history.csv.
fn trim_history() {
    let Some(path) = file("history.csv") else {
        return;
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let cutoff = now_secs().saturating_sub(WINDOW_SECS);
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.split(',')
                .next()
                .and_then(|t| t.parse::<u64>().ok())
                .is_some_and(|t| t >= cutoff)
        })
        .collect();
    if lines.len() > MAX_SAMPLES {
        lines.drain(..lines.len() - MAX_SAMPLES);
    }
    let mut body = lines.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    let _ = fs::write(path, body);
}

fn append_history(line: &str) {
    let Some(path) = file("history.csv") else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

#[derive(Clone, Copy, Default)]
struct Day {
    day: u32,
    health: f32,
    charge_min: u32,
    hold_min: u32,
    batt_min: u32,
    wh_in: f32,
    wh_out: f32,
    sessions: u32,
    high_min: u32,
    deep_min: u32,
}

fn parse_day(line: &str) -> Option<Day> {
    let mut p = line.trim().split(',');
    Some(Day {
        day: p.next()?.parse().ok()?,
        health: p.next()?.parse().ok()?,
        charge_min: p.next()?.parse().ok()?,
        hold_min: p.next()?.parse().ok()?,
        batt_min: p.next()?.parse().ok()?,
        wh_in: p.next()?.parse().ok()?,
        wh_out: p.next()?.parse().ok()?,
        sessions: p.next()?.parse().ok()?,
        high_min: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        deep_min: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}

fn format_day(d: &Day) -> String {
    format!(
        "{},{:.1},{},{},{},{:.1},{:.1},{},{},{}",
        d.day,
        d.health,
        d.charge_min,
        d.hold_min,
        d.batt_min,
        d.wh_in,
        d.wh_out,
        d.sessions,
        d.high_min,
        d.deep_min
    )
}

fn add_to_day(
    flow: Flow,
    previous_flow: Option<char>,
    watts: f32,
    pct: u8,
    health: Option<f64>,
    t: u64,
    minutes: u32,
) {
    let Some(path) = file("daily.csv") else {
        return;
    };
    let mut days: Vec<Day> = fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter_map(parse_day)
        .collect();
    days.sort_by_key(|d| d.day);
    let day = local_day(t);
    if days.last().is_none_or(|d| d.day != day) {
        days.push(Day {
            day,
            ..Day::default()
        });
        if days.len() > MAX_DAYS {
            days.drain(..days.len() - MAX_DAYS);
        }
    }
    let Some(today) = days.last_mut() else {
        return;
    };
    let hours = minutes as f32 / 60.0;
    match flow {
        Flow::Charging => {
            today.charge_min += minutes;
            today.wh_in += watts * hours;
            if previous_flow != Some('c') {
                today.sessions += 1;
            }
        }
        Flow::Holding => today.hold_min += minutes,
        Flow::Battery => {
            today.batt_min += minutes;
            today.wh_out += watts * hours;
        }
    }
    if pct > 90 {
        today.high_min += minutes;
    }
    if pct <= 20 {
        today.deep_min += minutes;
    }
    if let Some(h) = health {
        today.health = h as f32;
    }
    let body: String = days.iter().map(|d| format_day(d) + "\n").collect();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, body);
}

// ------------------------------------------------------------------ the loop

/// Runs until `keep_going` returns false. Meant for its own thread.
pub fn run(keep_going: impl Fn() -> bool) {
    let mut acc = Acc::default();
    let mut last_trim = 0u64;
    let mut was_enabled = false;
    while keep_going() {
        if enabled() {
            if !was_enabled {
                acc = Acc::default();
                was_enabled = true;
            }
            beat();
            if now_secs().saturating_sub(last_trim) > 6 * 3600 {
                trim_history();
                last_trim = now_secs();
            }
            take_reading(&mut acc);
        } else {
            was_enabled = false;
            acc = Acc::default();
        }
        std::thread::sleep(READ_EVERY);
    }
}

fn take_reading(acc: &mut Acc) {
    let Ok(status) = crate::status_snapshot() else {
        return;
    };
    let battery = status.battery;
    let (Some(pct), Some(watts)) = (battery.capacity, battery.power_watts) else {
        return;
    };
    // Same rule as the dashboard: 0 W on battery is usually "not reported yet".
    if !battery.on_ac && watts < 0.5 {
        return;
    }
    acc.sum += watts;
    acc.n += 1;
    acc.peak = acc.peak.max(watts);

    let now = now_secs();
    let last = last_sample();
    if last.is_some_and(|(t, _)| now < t + SAMPLE_EVERY) {
        return;
    }
    let flow = flow_of(
        battery.on_ac,
        battery.status.as_deref().unwrap_or(""),
        watts,
    );
    let avg = (acc.sum / f64::from(acc.n.max(1))) as f32;
    let peak = acc.peak as f32;
    *acc = Acc::default();
    append_history(&format!(
        "{},{:.1},{},{},{:.1}",
        now,
        avg,
        pct,
        flow_char(flow),
        peak
    ));
    add_to_day(
        flow,
        last.map(|(_, f)| f),
        avg,
        pct,
        battery.health,
        now,
        minutes_since(last.map(|(t, _)| t), now),
    );
}
