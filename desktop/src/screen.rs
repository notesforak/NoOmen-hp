//! Screen time: which program is in front, counted only while you are active.
//!
//! The tray (or, if the tray is not running, the dashboard while it is open)
//! looks at the front program every 15 seconds and adds those seconds to it,
//! also while you only read or watch. It does not count while the PC is
//! locked or asleep, or once the screen-off time of the power plan has run out
//! with no keyboard or mouse (at most 30 minutes, if the screen never turns off).
//! Nothing is read from inside the programs: only the program's file name
//! (for example `chrome`) is saved. Everything stays in two small files in
//! the app's data folder:
//!
//! * `screen.csv`        day, program, seconds
//! * `screen_hours.csv`  day, hour of the day, seconds
//!
//! Plus small settings files: `screen_time` (on/off), `screen_goal` (minutes)
//! and `categories.txt` (your own category choices).

use crate::recorder::{
    data_dir, enabled as battery_recording_enabled, local_day, local_offset_secs, now_secs,
    tray_is_recording,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

/// How often the front program is looked at.
const TICK: Duration = Duration::from_secs(15);
/// No keyboard or mouse for this long means you walked away. The screen-off
/// time of the power plan is used instead when it is shorter.
const IDLE_LIMIT_SECS: u64 = 30 * 60;
/// How often the screen-off time is read again from the power plan.
const POWER_REFRESH_SECS: u64 = 300;
/// Video players keep counting for longer, because you watch without touching anything.
const MEDIA_IDLE_LIMIT_SECS: u64 = 2 * 3600;
const FLUSH_EVERY_SECS: u64 = 60;
/// A tick never counts for more than this, so a sleeping PC adds almost nothing.
const MAX_STEP_SECS: u64 = 30;
const KEEP_DAYS: u32 = 120;
const KEEP_HOUR_DAYS: u32 = 14;

// ------------------------------------------------------------------ files

fn file(name: &str) -> Option<PathBuf> {
    data_dir().map(|dir| dir.join(name))
}

fn read(name: &str) -> String {
    file(name)
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default()
}

fn write_atomic(name: &str, body: &str) -> Result<(), String> {
    let path = file(name).ok_or("No data folder found")?;
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, body).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ settings

/// Whether screen time is counted. On unless the user turned it off.
pub fn tracking_enabled() -> bool {
    file("screen_time")
        .and_then(|path| fs::read_to_string(path).ok())
        .is_none_or(|text| text.trim() != "0")
}

pub fn set_tracking(on: bool) -> Result<(), String> {
    write_atomic("screen_time", if on { "1" } else { "0" })
}

/// Daily goal in minutes. 0 means no goal.
pub fn goal_minutes() -> u32 {
    read("screen_goal").trim().parse().unwrap_or(0)
}

pub fn set_goal_minutes(minutes: u32) -> Result<(), String> {
    write_atomic("screen_goal", &minutes.to_string())
}

/// Deletes every saved screen-time reading (settings stay).
pub fn clear() {
    for name in ["screen.csv", "screen_hours.csv"] {
        if let Some(path) = file(name) {
            let _ = fs::remove_file(path);
        }
    }
}

// ------------------------------------------------------------------ saved data

#[derive(Clone, Default, PartialEq)]
pub struct Data {
    /// (day, program) -> seconds
    apps: BTreeMap<(u32, String), u32>,
    /// (day, hour of the day) -> seconds
    hours: BTreeMap<(u32, u8), u32>,
}

fn parse_apps(text: &str) -> BTreeMap<(u32, String), u32> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.trim().splitn(3, ',');
        let (Some(day), Some(app), Some(secs)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(day), Ok(secs)) = (day.trim().parse::<u32>(), secs.trim().parse::<u32>()) else {
            continue;
        };
        if app.is_empty() {
            continue;
        }
        *map.entry((day, app.to_string())).or_insert(0) += secs;
    }
    map
}

fn parse_hours(text: &str) -> BTreeMap<(u32, u8), u32> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let mut parts = line.trim().splitn(3, ',');
        let (Some(day), Some(hour), Some(secs)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(day), Ok(hour), Ok(secs)) = (
            day.trim().parse::<u32>(),
            hour.trim().parse::<u8>(),
            secs.trim().parse::<u32>(),
        ) else {
            continue;
        };
        if hour > 23 {
            continue;
        }
        *map.entry((day, hour)).or_insert(0) += secs;
    }
    map
}

/// Reads the saved readings. Missing or broken lines are skipped.
pub fn load() -> Data {
    Data {
        apps: parse_apps(&read("screen.csv")),
        hours: parse_hours(&read("screen_hours.csv")),
    }
}

fn save(data: &Data) -> Result<(), String> {
    let mut apps = String::new();
    for ((day, app), secs) in &data.apps {
        apps.push_str(&format!("{day},{app},{secs}\n"));
    }
    let mut hours = String::new();
    for ((day, hour), secs) in &data.hours {
        hours.push_str(&format!("{day},{hour},{secs}\n"));
    }
    write_atomic("screen.csv", &apps)?;
    write_atomic("screen_hours.csv", &hours)
}

impl Data {
    pub fn has_any(&self) -> bool {
        !self.apps.is_empty()
    }

    /// Seconds of screen time on one day.
    pub fn day_seconds(&self, day: u32) -> u32 {
        self.apps
            .iter()
            .filter(|(key, _)| key.0 == day)
            .map(|(_, secs)| *secs)
            .sum::<u32>()
    }

    /// Programs used on one day, most used first.
    pub fn top_apps(&self, day: u32) -> Vec<(String, u32)> {
        let mut list: Vec<(String, u32)> = self
            .apps
            .iter()
            .filter(|(key, _)| key.0 == day)
            .map(|(key, secs)| (key.1.clone(), *secs))
            .collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list
    }

    /// Seconds in each hour of the day (index 0 = midnight to 1 AM).
    pub fn hour_seconds(&self, day: u32) -> [u32; 24] {
        let mut out = [0u32; 24];
        for (key, secs) in &self.hours {
            if key.0 == day && usize::from(key.1) < 24 {
                out[usize::from(key.1)] += *secs;
            }
        }
        out
    }

    /// Seconds on one day up to the same time of day as now: the full hours
    /// before `hour`, plus the part of that hour that has passed (`into_hour`
    /// seconds, the hour's total scaled down). Used to compare a day that is
    /// still running with an earlier day at the same moment.
    pub fn seconds_until(&self, day: u32, hour: u8, into_hour: u32) -> u32 {
        let hours = self.hour_seconds(day);
        let full: u32 = hours.iter().take(usize::from(hour.min(24))).sum();
        let current = hours.get(usize::from(hour)).copied().unwrap_or(0);
        let part = (u64::from(current) * u64::from(into_hour.min(3600)) / 3600) as u32;
        full + part
    }

    fn prune(&mut self, today: u32) {
        self.apps.retain(|key, _| key.0 + KEEP_DAYS >= today);
        self.hours.retain(|key, _| key.0 + KEEP_HOUR_DAYS >= today);
    }
}

// ------------------------------------------------------------------ categories

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Entertainment,
    Work,
    Neutral,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Entertainment => "Entertainment",
            Category::Work => "Work",
            Category::Neutral => "Neutral",
        }
    }

    /// The next category when the tag is clicked.
    pub fn next(self) -> Self {
        match self {
            Category::Neutral => Category::Work,
            Category::Work => Category::Entertainment,
            Category::Entertainment => Category::Neutral,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Category::Entertainment => 0,
            Category::Work => 1,
            Category::Neutral => 2,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "entertainment" => Some(Category::Entertainment),
            "work" => Some(Category::Work),
            "neutral" => Some(Category::Neutral),
            _ => None,
        }
    }
}

const WORK_APPS: &[&str] = &[
    "code", "cursor", "windsurf", "devenv", "winword", "excel", "powerpnt", "onenote", "outlook",
    "teams", "slack", "zoom", "notion", "obsidian", "windowsterminal", "cmd", "powershell",
    "conhost", "pycharm64", "idea64", "webstorm64", "clion64", "rustrover64", "studio64", "figma",
    "postman", "githubdesktop", "sublime_text", "notepad++", "notepad", "acrobat", "acrord32",
    "wps", "soffice", "claude",
];

const ENTERTAINMENT_APPS: &[&str] = &[
    "steam", "spotify", "vlc", "mpv", "potplayer", "potplayermini64", "wmplayer", "netflix",
    "primevideo", "kodi", "epicgameslauncher", "riotclientservices", "valorant", "minecraft",
    "javaw", "gta5", "cs2", "dota2", "robloxplayerbeta", "battle.net", "eadesktop", "origin",
    "fortniteclient-win64-shipping", "obs64", "video.ui",
];

/// The built-in guess for a program. Browsers and everything unknown are Neutral.
pub fn default_category(app: &str) -> Category {
    if WORK_APPS.iter().any(|name| *name == app) {
        Category::Work
    } else if ENTERTAINMENT_APPS.iter().any(|name| *name == app) {
        Category::Entertainment
    } else {
        Category::Neutral
    }
}

/// The user's own choices, from `categories.txt` (lines like `chrome=Work`).
pub fn load_overrides() -> BTreeMap<String, Category> {
    let mut map = BTreeMap::new();
    for line in read("categories.txt").lines() {
        if let Some((app, category)) = line.split_once('=') {
            if let Some(category) = Category::parse(category) {
                map.insert(app.trim().to_string(), category);
            }
        }
    }
    map
}

pub fn category_of(app: &str, overrides: &BTreeMap<String, Category>) -> Category {
    overrides
        .get(app)
        .copied()
        .unwrap_or_else(|| default_category(app))
}

pub fn set_category(app: &str, category: Category) -> Result<(), String> {
    let mut map = load_overrides();
    map.insert(app.to_string(), category);
    let body: String = map
        .iter()
        .map(|(name, category)| format!("{name}={}\n", category.label()))
        .collect();
    write_atomic("categories.txt", &body)
}

// ------------------------------------------------------------------ names

/// File name of a program, lowercase, without `.exe`, with a few helper
/// processes merged into the program they belong to.
fn app_from_path(path: &str) -> String {
    let name = path
        .rsplit(|c: char| c == '\\' || c == '/')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    let clean: String = stem
        .chars()
        .map(|c| if c == ',' || c == '\n' || c == '\r' { '_' } else { c })
        .collect();
    let merged = match clean.as_str() {
        "steamwebhelper" | "steamservice" => "steam",
        "olk" => "outlook",
        "ms-teams" => "teams",
        "wt" => "windowsterminal",
        "pwsh" => "powershell",
        "msedgewebview2" => "msedge",
        _ => "",
    };
    if merged.is_empty() {
        clean
    } else {
        merged.to_string()
    }
}

/// Windows screens and shell pieces that are not really "using a program".
fn is_ignored(app: &str) -> bool {
    matches!(
        app,
        "lockapp"
            | "logonui"
            | "searchhost"
            | "searchapp"
            | "startmenuexperiencehost"
            | "shellexperiencehost"
            | "textinputhost"
            | "idle"
    )
}

fn is_media(app: &str) -> bool {
    matches!(
        app,
        "vlc" | "mpv" | "potplayer" | "potplayermini64" | "wmplayer" | "kodi" | "video.ui"
    )
}

/// A readable name for a program.
pub fn pretty_name(app: &str) -> String {
    let known = match app {
        "chrome" => "Google Chrome",
        "msedge" => "Microsoft Edge",
        "firefox" => "Firefox",
        "brave" => "Brave",
        "opera" => "Opera",
        "code" => "Visual Studio Code",
        "devenv" => "Visual Studio",
        "explorer" => "File Explorer",
        "steam" => "Steam",
        "spotify" => "Spotify",
        "discord" => "Discord",
        "winword" => "Word",
        "excel" => "Excel",
        "powerpnt" => "PowerPoint",
        "outlook" => "Outlook",
        "windowsterminal" => "Windows Terminal",
        "cmd" => "Command Prompt",
        "powershell" => "PowerShell",
        "applicationframehost" => "Windows apps",
        "hp-charge-limit-gui" => "HP Charge Limit",
        "vlc" => "VLC",
        "whatsapp" => "WhatsApp",
        "teams" => "Teams",
        "javaw" => "Java (Minecraft)",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let mut chars = app.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

// ------------------------------------------------------------------ time and dates

pub fn local_day_now() -> u32 {
    local_day(now_secs())
}

/// Hour of the day now, 0 to 23, in local time.
pub fn hour_now() -> u8 {
    hour_of(now_secs())
}

fn hour_of(t: u64) -> u8 {
    ((t as i64 + local_offset_secs()).rem_euclid(86_400) / 3600) as u8
}

/// Seconds that have passed in the current hour of the day, 0 to 3599.
pub fn secs_into_hour_now() -> u32 {
    (now_secs() as i64 + local_offset_secs()).rem_euclid(3600) as u32
}

pub fn weekday_name(day: u32) -> &'static str {
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][((day + 4) % 7) as usize]
}

pub fn weekday_full(day: u32) -> &'static str {
    [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ][((day + 4) % 7) as usize]
}

pub fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    NAMES[(month.clamp(1, 12) - 1) as usize]
}

/// Year, month (1 to 12) and day of the month for a day number
/// (days since 1 January 1970).
pub fn date_of(day: u32) -> (i32, u32, u32) {
    let z = i64::from(day) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { year + 1 } else { year };
    (year as i32, m as u32, d as u32)
}

/// "4 h 5 m", "12 m", "<1 m" or "0 m".
pub fn fmt_duration(secs: u32) -> String {
    let minutes = (secs + 30) / 60;
    if minutes >= 60 {
        format!("{} h {} m", minutes / 60, minutes % 60)
    } else if minutes > 0 {
        format!("{minutes} m")
    } else if secs > 0 {
        "<1 m".to_string()
    } else {
        "0 m".to_string()
    }
}

/// Shorter form for narrow spaces: "4h 54m", "54m", "0m".
pub fn fmt_compact(secs: u32) -> String {
    let minutes = (secs + 30) / 60;
    if minutes >= 60 {
        format!("{}h {:02}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}

// ------------------------------------------------------------------ the front program

#[cfg(windows)]
mod sys {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    use windows::core::PWSTR;

    /// Seconds since the last key press or mouse move.
    pub fn idle_secs() -> Option<u64> {
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        let _ = unsafe { GetLastInputInfo(&mut info) };
        if info.dwTime == 0 {
            return None;
        }
        let now = unsafe { GetTickCount() };
        Some(u64::from(now.wrapping_sub(info.dwTime)) / 1000)
    }

    /// Full path of the program that owns the front window.
    pub fn foreground_path() -> Option<String> {
        let window = unsafe { GetForegroundWindow() };
        if window.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        let _ = unsafe { GetWindowThreadProcessId(window, Some(&mut pid as *mut u32)) };
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buffer = [0u16; 520];
        let mut length = buffer.len() as u32;
        let _ = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        };
        let _ = unsafe { CloseHandle(handle) };
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        if end == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    /// True on mains power, false on battery, None if unknown.
    pub fn on_ac_power() -> Option<bool> {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
        match status.ACLineStatus {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    }

    /// Screen-off time of the current power plan in seconds: (plugged in, on battery).
    /// 0 means the screen never turns off. Read from `powercfg`, whose last two
    /// numbers are the two settings, so it works in any Windows language.
    pub fn screen_off_settings() -> Option<(u64, u64)> {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("powercfg")
            .args(["/query", "SCHEME_CURRENT", "SUB_VIDEO", "VIDEOIDLE"])
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let values: Vec<u64> = text
            .lines()
            .filter(|line| line.contains("0x"))
            .filter_map(|line| {
                let hex = line.rsplit("0x").next()?;
                u64::from_str_radix(hex.trim(), 16).ok()
            })
            .collect();
        if values.len() < 2 {
            return None;
        }
        Some((values[values.len() - 2], values[values.len() - 1]))
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn idle_secs() -> Option<u64> {
        None
    }

    pub fn foreground_path() -> Option<String> {
        None
    }

    pub fn on_ac_power() -> Option<bool> {
        None
    }

    pub fn screen_off_settings() -> Option<(u64, u64)> {
        None
    }
}

/// How long without keyboard or mouse still counts as being at the PC:
/// until the screen turns off, but never more than 30 minutes.
fn idle_limit(settings: Option<(u64, u64)>) -> u64 {
    let Some((plugged, battery)) = settings else {
        return IDLE_LIMIT_SECS;
    };
    let secs = match sys::on_ac_power() {
        Some(true) => plugged,
        Some(false) => battery,
        None => {
            if plugged == 0 {
                battery
            } else if battery == 0 {
                plugged
            } else {
                plugged.min(battery)
            }
        }
    };
    if secs == 0 {
        IDLE_LIMIT_SECS
    } else {
        secs.min(IDLE_LIMIT_SECS)
    }
}

// ------------------------------------------------------------------ the loop

#[derive(Default)]
struct Pending {
    apps: BTreeMap<(u32, String), u32>,
    hours: BTreeMap<(u32, u8), u32>,
}

impl Pending {
    fn add(&mut self, day: u32, hour: u8, app: &str, secs: u32) {
        *self.apps.entry((day, app.to_string())).or_insert(0) += secs;
        *self.hours.entry((day, hour)).or_insert(0) += secs;
    }

    /// Adds what was gathered to the saved files. The files are read again
    /// first, so the tray and the dashboard can take turns without losing time.
    fn flush(&mut self) {
        if self.apps.is_empty() && self.hours.is_empty() {
            return;
        }
        let mut data = load();
        for (key, secs) in std::mem::take(&mut self.apps) {
            *data.apps.entry(key).or_insert(0) += secs;
        }
        for (key, secs) in std::mem::take(&mut self.hours) {
            *data.hours.entry(key).or_insert(0) += secs;
        }
        data.prune(local_day_now());
        let _ = save(&data);
    }
}

/// Counts screen time until `keep_going` returns false. Meant for its own thread.
///
/// `is_tray` is true in the tray, which counts whenever all-day recording is on.
/// The dashboard passes false and counts only while no tray is recording, so the
/// same seconds are never counted twice.
pub fn run(is_tray: bool, keep_going: impl Fn() -> bool) {
    let mut pending = Pending::default();
    let mut last_tick = now_secs();
    let mut last_flush = last_tick;
    let mut power_settings = sys::screen_off_settings();
    let mut power_read = last_tick;
    while keep_going() {
        std::thread::sleep(TICK);
        let now = now_secs();
        let step = now.saturating_sub(last_tick).min(MAX_STEP_SECS) as u32;
        last_tick = now;
        let allowed = tracking_enabled()
            && if is_tray {
                battery_recording_enabled()
            } else {
                !tray_is_recording()
            };
        if now.saturating_sub(power_read) >= POWER_REFRESH_SECS {
            power_settings = sys::screen_off_settings();
            power_read = now;
        }
        if allowed && step > 0 {
            if let Some(idle) = sys::idle_secs() {
                if let Some(path) = sys::foreground_path() {
                    let app = app_from_path(&path);
                    let limit = if is_media(&app) {
                        MEDIA_IDLE_LIMIT_SECS
                    } else {
                        idle_limit(power_settings)
                    };
                    if idle < limit && !is_ignored(&app) {
                        pending.add(local_day(now), hour_of(now), &app, step);
                    }
                }
            }
        }
        if now.saturating_sub(last_flush) >= FLUSH_EVERY_SECS {
            pending.flush();
            last_flush = now;
        }
    }
    pending.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_names_are_cleaned_and_merged() {
        assert_eq!(app_from_path(r"C:\Program Files\Google\Chrome\Application\chrome.exe"), "chrome");
        assert_eq!(app_from_path(r"C:\Steam\bin\cef\steamwebhelper.exe"), "steam");
        assert_eq!(app_from_path("/usr/bin/Firefox"), "firefox");
        assert_eq!(app_from_path(r"C:\a,b.exe"), "a_b");
    }

    #[test]
    fn dates_and_weekdays_are_right() {
        assert_eq!(date_of(0), (1970, 1, 1));
        assert_eq!(date_of(20_784), (2026, 11, 27));
        assert_eq!(weekday_name(20_784), "Fri");
        assert_eq!(weekday_full(0), "Thursday");
        assert_eq!(month_name(11), "November");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(fmt_duration(0), "0 m");
        assert_eq!(fmt_duration(20), "<1 m");
        assert_eq!(fmt_duration(12 * 60), "12 m");
        assert_eq!(fmt_duration(4 * 3600 + 5 * 60), "4 h 5 m");
        assert_eq!(fmt_compact(54 * 60), "54m");
        assert_eq!(fmt_compact(3600 + 5 * 60), "1h 05m");
    }

    #[test]
    fn saved_lines_round_trip_and_bad_lines_are_skipped() {
        let apps = parse_apps("20784,chrome,300\nnonsense\n20784,chrome,60\n20783,steam,90\n,x,1\n");
        assert_eq!(apps.get(&(20_784, "chrome".to_string())), Some(&360));
        assert_eq!(apps.len(), 2);
        let hours = parse_hours("20784,9,120\n20784,30,5\n20784,9,60\n");
        assert_eq!(hours.get(&(20_784, 9)), Some(&180));
        assert_eq!(hours.len(), 1);
    }

    #[test]
    fn totals_top_apps_and_hours_add_up() {
        let data = Data {
            apps: parse_apps("5,a,100\n5,b,300\n6,a,50\n"),
            hours: parse_hours("5,1,100\n5,2,300\n"),
        };
        assert_eq!(data.day_seconds(5), 400);
        assert_eq!(data.day_seconds(7), 0);
        assert_eq!(data.top_apps(5)[0], ("b".to_string(), 300));
        assert_eq!(data.hour_seconds(5)[2], 300);
        assert!(data.has_any());
    }

    #[test]
    fn categories_have_sensible_defaults_and_cycle() {
        assert_eq!(default_category("code"), Category::Work);
        assert_eq!(default_category("steam"), Category::Entertainment);
        assert_eq!(default_category("chrome"), Category::Neutral);
        assert_eq!(Category::Neutral.next().next().next(), Category::Neutral);
        let mut overrides = BTreeMap::new();
        overrides.insert("chrome".to_string(), Category::Work);
        assert_eq!(category_of("chrome", &overrides), Category::Work);
        assert_eq!(category_of("steam", &overrides), Category::Entertainment);
    }
}
