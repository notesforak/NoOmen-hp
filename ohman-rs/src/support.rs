// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Support.cs: the support report, everything needed to add or fix a laptop, gathered in one go; plus Engine.Diagnostics
// (Engine.cs 2380+), which the report ends with.
//
// Everything read here is read-only, and every line is scrubbed of the user name, profile path and machine name before it goes out:
// this text exists to be pasted into a public issue.
//
// PORT-NOTE: the C# report reads ACPI thermal zones and the Windows clock counter through PerformanceCounter. Here both go through
// the WMI formatted-performance classes, like sensors.rs does (same queries). WMI hands back one cooked value, so the "read twice
// with a pause" priming the C# needs is not repeated.
// PORT-NOTE: `Program.FanProbe` and `Engine.EcPairFound` are the statics FAN_PROBE and EC_PAIR_FOUND below. The caller that wants
// the pair recorded (main.rs, like Program.WriteReport) writes engine::driver::ec_pair_path() when EC_PAIR_FOUND is 1 or 2.
// PORT-NOTE: OrdinalIgnoreCase searches in `scrub` fold ASCII only (so byte offsets stay valid); a non-ASCII user name is matched
// in the case it is written in.
// PORT-NOTE: Engine.Diagnostics printed "last key event: id/data at HH:mm:ss"; the Rust engine keeps no time for it, so the line
// prints id/data only. The heartbeat time is worked out from the time since it.
// PORT-NOTE: C# `RegDword` said "no key" or "not set"; driver::hklm_dword cannot tell them apart, both read "not set" here.

use crate::cpu::CpuRegisters;
use crate::engine::{Engine, EcFans, FanRoute, GPU_MODE_NAMES};
use crate::lighting::Lighting;
use crate::meta;
use crate::platform::DriverFor;
use crate::wmi::Namespace;
use crate::{display, driver as pawnio, hid, lighting, log, platforms, sensors};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// `--fantest` with `--driver`: also find which EC register drives the fans (C# `Program.FanProbe`).
pub static FAN_PROBE: AtomicBool = AtomicBool::new(false);
/// C# `Engine.EcPairFound`: 0 nothing moved the fans, 1 the rpm pair did, 2 the percent pair did.
pub static EC_PAIR_FOUND: AtomicI32 = AtomicI32::new(0);

const NL: &str = "\r\n";

fn ln(sb: &mut String, s: &str) {
    sb.push_str(s);
    sb.push_str(NL);
}

fn tf(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

// ---------------------------------------------------------------- clock (no chrono: GetLocalTime)

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Sys {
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
    #[link_name = "GetLocalTime"]
    fn GetLocalTimeSup(t: *mut Sys);
    #[link_name = "GetSystemTime"]
    fn GetSystemTimeSup(t: *mut Sys);
}

fn local_now() -> Sys {
    let mut t = Sys::default();
    unsafe { GetLocalTimeSup(&mut t) };
    t
}

fn utc_now() -> Sys {
    let mut t = Sys::default();
    unsafe { GetSystemTimeSup(&mut t) };
    t
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn sys_secs(t: &Sys) -> i64 {
    days_from_civil(t.year as i64, t.month as i64, t.day as i64) * 86400 + t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64
}

/// Local time minus UTC, in seconds, to the minute.
fn local_offset_secs() -> i64 {
    let d = sys_secs(&local_now()) - sys_secs(&utc_now());
    ((d as f64 / 60.0).round() as i64) * 60
}

/// "yyyy-MM-dd HH:mm"
pub fn stamp() -> String {
    let t = local_now();
    format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute)
}

fn stamp_seconds() -> String {
    let t = local_now();
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// "HH:mm:ss" of `ago_secs` seconds before now.
fn clock_ago(ago_secs: u64) -> String {
    let t = local_now();
    let now = t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64;
    let s = (now - ago_secs as i64).rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn date_of(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) + local_offset_secs();
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    format!("{y:04}-{m:02}-{d:02}")
}

// ---------------------------------------------------------------- scrubbing

const PRODUCT_WORDS: [&str; 10] = ["HP", "OMEN", "Victus", "HyperX", "Transcend", "Pavilion", "Gaming", "Laptop", "Envy", "Spectre"];

/// Takes out anything that identifies the machine or its owner. The report is meant to be pasted into a public issue, and paths under
/// C:\Users carry a real name.
pub fn scrub(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let mut s = s.to_string();
    if let Ok(prof) = std::env::var("USERPROFILE") {
        if !prof.is_empty() {
            s = replace_ci(&s, &prof, "<userprofile>");
        }
    }
    if let Ok(user) = std::env::var("USERNAME") {
        if user.chars().count() > 2 {
            // A user named after the laptop ("Victus", "Omen") would otherwise turn the model name into "<user> by HP Gaming Laptop"
            // everywhere in the report. Then only the name as a folder in a path is replaced.
            if PRODUCT_WORDS.iter().any(|w| w.eq_ignore_ascii_case(&user)) {
                s = replace_segment(&s, &user);
            } else {
                s = replace_ci(&s, &user, "<user>");
            }
        }
    }
    if let Ok(host) = std::env::var("COMPUTERNAME") {
        if host.chars().count() > 2 {
            s = replace_ci(&s, &host, "<host>");
        }
    }
    s
}

fn replace_ci(hay: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return hay.to_string();
    }
    let hl = hay.to_ascii_lowercase();
    let nl = needle.to_ascii_lowercase();
    let mut out = String::new();
    let mut from = 0;
    while let Some(i) = hl[from..].find(&nl) {
        let at = from + i;
        out.push_str(&hay[from..at]);
        out.push_str(with);
        from = at + needle.len();
    }
    out.push_str(&hay[from..]);
    out
}

/// The username only where it is a whole path segment (after \ or /, before \, /, ~, a quote, whitespace or the end), so
/// "HP\OMEN Gaming Hub" survives a user called Omen.
fn replace_segment(s: &str, user: &str) -> String {
    let sl = s.to_ascii_lowercase();
    let ul = user.to_ascii_lowercase();
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        match sl[i..].find(&ul) {
            None => {
                out.push_str(&s[i..]);
                break;
            }
            Some(rel) => {
                let at = i + rel;
                let end = at + user.len();
                let before = at > 0 && matches!(b[at - 1], b'\\' | b'/');
                let after = end >= s.len() || matches!(b[end], b'\\' | b'/' | b'~' | b'"' | b' ' | b'\t' | b'\r' | b'\n');
                out.push_str(&s[i..at]);
                if before && after {
                    out.push_str("<user>");
                } else {
                    out.push_str(&s[at..end]);
                }
                i = end;
            }
        }
    }
    out
}

/// An OGH log line is "timestamp [INF] [PID: n] [TID: n] the interesting part". Drop the timestamp, then every bracketed field that
/// follows, and keep what is left.
fn strip(line: &str) -> String {
    let mut v = match line.find("[INF]") {
        Some(at) => line[at + 5..].trim_start(),
        None => line.trim_start(),
    };
    while v.starts_with('[') {
        match v.find(']') {
            Some(c) => v = v[c + 1..].trim_start(),
            None => break,
        }
    }
    v.trim().to_string()
}

fn ogh_log_dir() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Packages");
    for d in std::fs::read_dir(&root).ok()?.flatten() {
        if d.file_name().to_string_lossy().starts_with("AD2F1837.OMENCommandCenter") {
            let c = d.path().join("LocalCache").join("Local").join("HPOMEN");
            if c.is_dir() {
                return Some(c);
            }
        }
    }
    None
}

/// HPOMEN*.log, newest first.
fn ogh_logs(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("hpomen") && lower.ends_with(".log") {
                let t = f.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
                files.push((f.path(), t));
            }
        }
    }
    files.sort_by(|a, b| b.1.cmp(&a.1));
    files
}

fn hex_bytes(d: &[u8], max: usize) -> String {
    d.iter().take(max).map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

/// Lines of a file another program is still writing. OMEN Gaming Hub keeps today's log open, so it is opened shared.
fn read_shared(path: &Path) -> Vec<String> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::OpenOptions::new().read(true).share_mode(7).open(path) {
        let _ = f.read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).lines().map(|l| l.to_string()).collect()
}

/// One read-only BIOS query, reported whether it answers or not. A refusal is data: it is how we learned that board 8574
/// implements 0x20009 and none of 0x20008.
fn probe(sb: &mut String, e: &Engine, label: &str, cmd: u32, op: u32, data: &[u8], out: usize, show: usize) -> Option<Vec<u8>> {
    match e.hw.call_cmd(cmd, op, data, out) {
        Ok(d) => {
            ln(sb, &format!("  {label:<22}ok   {}", hex_bytes(&d, show)));
            Some(d)
        }
        Err(ex) => {
            ln(sb, &format!("  {label:<22}NO   {}", scrub(&format!("{ex:#}"))));
            None
        }
    }
}

/// WMI rows of root\cimv2, or the error text.
fn cimv2(wql: &str) -> Result<Vec<crate::wmi::Object>, String> {
    let ns = Namespace::connect(r"root\cimv2").map_err(|e| format!("{e:#}"))?;
    ns.query(wql).map_err(|e| format!("{e:#}"))
}

fn num(v: f64, unit: &str) -> String {
    if v.is_nan() { "--".to_string() } else { format!("{v:.0}{unit}") }
}

/// `Math.Round(x, 1).ToString()`: no trailing ".0".
fn trim1(x: f64) -> String {
    let s = format!("{:.1}", (x * 10.0).round_ties_even() / 10.0);
    s.strip_suffix(".0").map(|t| t.to_string()).unwrap_or(s)
}

fn driver_for_text(d: DriverFor) -> String {
    if d == DriverFor::NONE {
        return "None".to_string();
    }
    let mut v = Vec::new();
    if d.contains(DriverFor::FAN_LEVELS) {
        v.push("FanLevels");
    }
    if d.contains(DriverFor::MAX_FAN) {
        v.push("MaxFan");
    }
    v.join(", ")
}

fn route_text(r: FanRoute) -> &'static str {
    if r == FanRoute::Ec { "Ec" } else { "Mailbox" }
}

fn mi_of(path: &str) -> Option<String> {
    let l = path.to_ascii_lowercase();
    let at = l.find("&mi_")?;
    let hex = l.get(at + 4..at + 6)?;
    if hex.chars().all(|c| c.is_ascii_hexdigit()) { Some(hex.to_ascii_uppercase()) } else { None }
}

/// Names of the processes running right now, lower case, without ".exe".
fn running_processes() -> Vec<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("tasklist").args(["/FO", "CSV", "/NH"]).creation_flags(0x0800_0000).output();
    let Ok(o) = out else { return Vec::new() };
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| {
            let first = l.split("\",\"").next()?.trim_start_matches('"').to_ascii_lowercase();
            Some(first.strip_suffix(".exe").map(|s| s.to_string()).unwrap_or(first))
        })
        .collect()
}

// ---------------------------------------------------------------- what the engine knows, copied out under its lock

/// The facts the report needs from the engine, copied so no engine lock is held while the firmware or WMI is asked things.
struct Snap {
    board: String,
    supported: bool,
    generic: bool,
    pname: String,
    notes: String,
    mode_eco: u8,
    mode_balanced: u8,
    mode_performance: u8,
    mode_cool: u8,
    thermal_policy: i32,
    has_power_gain: bool,
    has_gpu_power: bool,
    driver_for: DriverFor,
    has_ec_map: bool,
    cpu_hot: i32,
    fan_count: i32,
    bios_ok: bool,
    last_error: String,
    gpu_mode: i32,
    light: Option<Arc<dyn Lighting>>,
    light_hidden: Option<String>,
    cpu: Option<Arc<dyn CpuRegisters>>,
    ec: Option<Arc<dyn EcFans>>,
    driver_why: String,
    route: FanRoute,
    ec_verified: bool,
    ec_proof: String,
}

fn snap(e: &Engine) -> Snap {
    let st = e.lock();
    Snap {
        board: st.board.clone(),
        supported: st.supported,
        generic: st.generic,
        pname: st.p.name.clone(),
        notes: st.p.notes.clone(),
        mode_eco: st.p.mode_eco,
        mode_balanced: st.p.mode_balanced,
        mode_performance: st.p.mode_performance,
        mode_cool: st.p.mode_cool,
        thermal_policy: st.p.thermal_policy,
        has_power_gain: st.p.has_power_gain,
        has_gpu_power: st.p.has_gpu_power,
        driver_for: st.p.driver_for,
        has_ec_map: st.p.ec.is_some(),
        cpu_hot: st.p.guard.cpu_hot,
        fan_count: st.fan_count,
        bios_ok: st.bios_ok,
        last_error: st.last_error.clone(),
        gpu_mode: st.gpu_mode,
        light: st.light.clone(),
        light_hidden: st.light_hidden.clone(),
        cpu: st.cpu.clone(),
        ec: st.ec.clone(),
        driver_why: st.driver_why.clone(),
        route: st.route,
        ec_verified: st.ec_verified,
        ec_proof: st.ec_proof.clone(),
    }
}

// ---------------------------------------------------------------- the issue link

/// Measured against the real endpoint: a new-issue URL up to about 6,100 characters answers 200, from roughly 7,000 it answers 500,
/// and past 8,300 it answers 414. This is that ceiling with room to spare.
const URL_BUDGET: usize = 5900;

/// `Uri.EscapeDataString`: everything but the RFC 3986 unreserved characters is percent-encoded.
fn escape(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// The handful of facts that decide whether a board can be driven, short enough to travel in a URL. The full report cannot: squeezed
/// and escaped it is over 8,000 characters, and GitHub answers 500 from about 7,000 and 414 past 8,300. So the issue opens already
/// saying what this machine is and what its firmware refused, and the report itself arrives with one Ctrl+V from the clipboard.
fn summary(e: &Engine) -> String {
    let s = snap(e);
    let desktop = e.lock().desktop;
    let mut sb = String::new();
    ln(&mut sb, &format!("(filled in by NoOmen {} - the full report is on your clipboard, paste it in the box below)", meta::VERSION));
    ln(&mut sb, "");
    ln(
        &mut sb,
        &format!(
            "Board {}, {}{}",
            s.board,
            if s.supported { if s.generic { "driven from the firmware's own answers" } else { "verified profile" } } else { "NOT DRIVEN - read-only" },
            if desktop { " (desktop)" } else { "" }
        ),
    );
    if s.supported {
        // an unsupported board's profile is a placeholder; its bytes are never sent
        ln(
            &mut sb,
            &format!(
                "Mode bytes: eco 0x{:02X} balanced 0x{:02X} performance 0x{:02X} (v{}){}",
                s.mode_eco,
                s.mode_balanced,
                s.mode_performance,
                s.thermal_policy,
                if s.mode_eco == s.mode_balanced { "  [eco and balanced are the same byte on this firmware]" } else { "" }
            ),
        );
    }
    let lighting_text = match &s.light {
        None => {
            if s.light_hidden.is_some() { "hidden in Settings".to_string() } else { "none detected".to_string() }
        }
        Some(l) => l.describe(),
    };
    ln(&mut sb, &format!("Fans: {}   Lighting: {}", if s.fan_count > 0 { s.fan_count.to_string() } else { "not reported".to_string() }, lighting_text));
    ln(
        &mut sb,
        &format!(
            "Power gain: {}   GPU power: {}",
            if s.supported && s.has_power_gain { "yes" } else { "no" },
            if s.supported && s.has_gpu_power { "yes" } else { "no" }
        ),
    );
    if !s.last_error.is_empty() {
        ln(&mut sb, &format!("Last BIOS error: {}", scrub(&s.last_error)));
    }
    ln(&mut sb, "");
    ln(&mut sb, "What went wrong:");
    sb
}

/// A prefilled "New laptop support" form. The report rides along only when it fits, because GitHub's failure past the limit is not
/// graceful: a reporter landed in the 500 band and watched the form throw his data away and fall back to the blank template, which
/// is what "the template is corrupted" turned out to mean. The clipboard and the saved file carry the report the rest of the time.
pub fn issue_url(e: &Engine, report: Option<&str>) -> String {
    let model = cimv2("SELECT Model FROM Win32_ComputerSystem").ok().and_then(|r| r.into_iter().next()).and_then(|o| o.string("Model")).unwrap_or_default();
    let board = e.lock().board.clone();
    const BASE: &str = "https://github.com/P4R1H/ohman/issues/new?template=new-laptop-support.yml";
    let title = format!("Support: {} (board {})", if model.is_empty() { format!("board {board}") } else { model.clone() }, board);
    let url = format!("{BASE}&title={}&model={}&board={}&wrong={}", escape(&title), escape(&model), escape(&board), escape(&summary(e)));
    // Column padding is a quarter of the report and escapes to %20 three times over, so squeeze it for the URL only. The clipboard and
    // the file keep the aligned version, which is the readable one. Escaping never shrinks a string, so if the raw report already
    // overflows the budget the squeezed and escaped one certainly will.
    let Some(report) = report else { return url };
    if url.len() + report.len() > URL_BUDGET {
        return url;
    }
    let mut tight = String::new();
    for line in report.replace("\r\n", "\n").split('\n') {
        let mut s = line.to_string();
        while s.contains("  ") {
            s = s.replace("  ", " ");
        }
        tight.push_str(s.trim_end());
        tight.push('\n');
    }
    let with = format!("{url}&supportinfo={}", escape(&tight));
    if with.len() <= URL_BUDGET { with } else { url } // almost always the latter; the clipboard carries it
}

// ---------------------------------------------------------------- the driver

/// --driver and the Troubleshoot link: the driver alone, in enough detail to say why it is not working from a pasted text. Every line
/// is read-only and scrubbed like the rest of the report.
pub fn driver_report(e: &Engine) -> String {
    let mut sb = String::new();
    ln(&mut sb, &format!("NoOmen driver check  {}", stamp()));
    let board = e.lock().board.clone();
    ln(
        &mut sb,
        &format!(
            "NoOmen {}{}   board {}   {}",
            meta::VERSION,
            if e.hw.is_demo() { "  (SIMULATED HARDWARE - not a real reading)" } else { "" },
            board,
            scrub(&platforms::read_model())
        ),
    );
    if let Ok(rows) = cimv2("SELECT Name FROM Win32_Processor") {
        for o in rows {
            ln(&mut sb, &format!("CPU:       {}", o.string("Name").unwrap_or_default()));
        }
    }
    if let Ok(rows) = cimv2("SELECT Caption, Version FROM Win32_OperatingSystem") {
        for o in rows {
            ln(&mut sb, &format!("Windows:   {} {}", o.string("Caption").unwrap_or_default(), o.string("Version").unwrap_or_default()));
        }
    }
    ln(&mut sb, "----------------------------------------");
    driver_section(&mut sb, e);
    sb
}

fn reg_dword(subkey: &str, value: &str) -> &'static str {
    match pawnio::hklm_dword(subkey, value) {
        None => "not set",
        Some(0) => "off",
        Some(_) => "on",
    }
}

/// The driver section shared by the support report and the driver check.
fn driver_section(sb: &mut String, e: &Engine) {
    let s = snap(e);
    ln(sb, "Driver (PawnIO, optional)");
    if e.hw.is_demo() {
        ln(sb, "  (simulated hardware: a pretend driver with pretend registers)");
    } else {
        let (driver_use, restart_pending, by_ohman) = {
            let g = e.sg();
            (g.driver_use, g.driver_restart_pending, g.driver_installed_by_ohman)
        };
        let installed = match pawnio::installed_version() {
            Some(v) => format!(
                "{}  at {}{}",
                crate::engine::driver::version_text(v),
                scrub(&pawnio::install_folder().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| "?".to_string())),
                if pawnio::outdated() { format!("   <- older than {}, update it", crate::engine::driver::version_text(pawnio::MIN_VERSION)) } else { String::new() }
            ),
            None => "no".to_string(),
        };
        ln(sb, &format!("  installed:   {installed}"));
        ln(sb, &format!("  service:     {}", pawnio::service_state()));
        ln(sb, &format!("  setting:     {}   restart pending: {}   installed by NoOmen: {}", if driver_use { "on" } else { "off" }, if restart_pending { "yes" } else { "no" }, if by_ohman { "yes" } else { "no" }));
        // The two Windows features that decide whether a driver loads at all. PawnIO is signed and HVCI-compatible, so both should
        // read "on" without trouble; they are here because "on" plus a driver that will not load is a different bug from "off".
        ln(
            sb,
            &format!(
                "  Secure Boot: {}   Memory Integrity: {}",
                reg_dword(r"SYSTEM\CurrentControlSet\Control\SecureBoot\State", "UEFISecureBootEnabled"),
                reg_dword(r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity", "Enabled")
            ),
        );
        let running = running_processes();
        let others: Vec<&str> = ["OmenMon", "FanControl", "LibreHardwareMonitor", "HWiNFO64", "HWiNFO32", "OmenCore", "OmenCommandCenterBackground", "ThrottleStop", "XTU"]
            .into_iter()
            .filter(|n| running.iter().any(|r| r.eq_ignore_ascii_case(n)))
            .collect();
        ln(sb, &format!("  other EC/MSR users running: {}", if others.is_empty() { "none seen".to_string() } else { others.join(", ") }));
    }
    ln(sb, &format!("  cpu module:  {}", match &s.cpu { Some(c) => c.describe(), None => format!("unavailable ({})", scrub(&s.driver_why)) }));
    let ec_text = match &s.ec {
        Some(ec) => format!("{}{}", ec.map_name(), if ec.resting() { format!("   (resting after {} timeouts)", ec.timeouts()) } else { String::new() }),
        None => {
            if s.has_ec_map {
                format!("have one, not open ({})", scrub(&s.driver_why))
            } else {
                format!("none for board {} - EC is never touched here", s.board)
            }
        }
    };
    ln(sb, &format!("  ec map:      {ec_text}"));
    // Whether the map was believed, and on what evidence. Nothing is written to a controller that has not recognised its own registers
    // here, so this line is the difference between a board the EC route can rescue and one where it would have been writing into the dark.
    if s.ec.is_some() {
        ln(sb, &format!("  ec proof:    {}{}", if s.ec_verified { "fits: " } else { "REJECTED: " }, scrub(&s.ec_proof)));
    }
    ln(
        sb,
        &format!(
            "  needs:       {}   fan route: {}",
            if s.driver_for != DriverFor::NONE { driver_for_text(s.driver_for) } else { "nothing the mailbox cannot do".to_string() },
            route_text(s.route)
        ),
    );
    if s.cpu.is_none() && s.ec.is_none() {
        return;
    }
    ln(sb, "");
    ln(sb, "Readings (driver on the left, what NoOmen had without it on the right)");
    if let Some(c) = &s.cpu {
        match c.poll() {
            Err(ex) => ln(sb, &format!("  cpu poll failed: {}", scrub(&format!("{ex:#}")))),
            Ok(mut t) => {
                // The die answers in microseconds and the panel shows one reading every two seconds, so "why does it jump around" is
                // the first thing anybody will ask. Sample it properly, once, and let the spread answer: a single glance at this
                // sensor is one draw from the distribution below.
                let mut series: Vec<i32> = Vec::new();
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until {
                    match c.poll_light() {
                        Ok(s2) => {
                            if !s2.die_temp.is_nan() {
                                series.push(s2.die_temp.round_ties_even() as i32);
                            }
                        }
                        Err(_) => break,
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                std::thread::sleep(Duration::from_millis(600)); // the energy counter needs a window it can divide by
                if let Ok(t2) = c.poll() {
                    if !t2.watts.is_nan() {
                        t.watts = t2.watts;
                    }
                    if !t2.die_temp.is_nan() {
                        t.die_temp = t2.die_temp;
                    }
                    if !t2.mhz.is_nan() {
                        t.mhz = t2.mhz;
                    }
                }
                if series.len() > 2 {
                    let mut sorted = series.clone();
                    sorted.sort();
                    let hot = s.cpu_hot;
                    let over = series.iter().filter(|x| **x >= hot).count();
                    ln(
                        sb,
                        &format!(
                            "  die over 2 s:    {} samples \u{b7} min {} \u{b7} median {} \u{b7} max {} \u{b7} spread {} degrees   at or above {}: {} of {}",
                            series.len(),
                            sorted[0],
                            sorted[sorted.len() / 2],
                            sorted[sorted.len() - 1],
                            sorted[sorted.len() - 1] - sorted[0],
                            hot,
                            over,
                            series.len()
                        ),
                    );
                    ln(sb, &format!("  first 40:        {}", series.iter().take(40).map(|x| x.to_string()).collect::<Vec<_>>().join(" ")));
                    ln(sb, "  The spread is the sensor answering faster than anything can be shown: any work on the");
                    ln(sb, "  machine lifts it tens of degrees for a few milliseconds. The panel, the fan curve and");
                    ln(sb, "  the thermal guard all follow the median of three readings, so a lone spike drives nothing.");
                }
                let acpi = sensors::Sensors::acpi_zone_once();
                let mailbox = e.hw.get_temperature().unwrap_or(-1);
                ln(
                    sb,
                    &format!(
                        "  die temperature: {:<10} ACPI zone: {:<10} mailbox 0x23 (ambient): {}{}",
                        num(t.die_temp, " C"),
                        num(acpi, " C"),
                        if mailbox >= 0 { format!("{mailbox} C") } else { "--".to_string() },
                        if t.tj_max > 0 { format!("   TjMax {}", t.tj_max) } else { String::new() }
                    ),
                );
                ln(
                    sb,
                    &format!(
                        "  power limits:    PL1 {}{}   PL2 {}{}{}   package {}",
                        num(t.pl1, " W"),
                        if t.pl1_on { "" } else { " (off)" },
                        num(t.pl2, " W"),
                        if t.pl2_on { "" } else { " (off)" },
                        if t.pl_locked { "   locked by firmware" } else { "" },
                        num(t.watts, " W")
                    ),
                );
                ln(sb, &format!("  throttling:      {}", if t.throttle.is_empty() { "no" } else { t.throttle.as_str() }));
                // Both numbers, because the counter one is what got reported as wrong and a report that shows only the replacement
                // cannot settle whether it is better.
                let mut counter_mhz = f64::NAN;
                if let Ok(rows) = cimv2("SELECT PercentProcessorPerformance, ProcessorFrequency FROM Win32_PerfFormattedData_Counters_ProcessorInformation WHERE Name='_Total'") {
                    if let Some(r) = rows.into_iter().next() {
                        let f = r.string("ProcessorFrequency").and_then(|v| v.trim().parse::<f64>().ok());
                        let p = r.string("PercentProcessorPerformance").and_then(|v| v.trim().parse::<f64>().ok());
                        if let (Some(f), Some(p)) = (f, p) {
                            if p > 1.0 && p < 500.0 {
                                counter_mhz = f * p / 100.0;
                            }
                        }
                    }
                }
                ln(sb, &format!("  clock:           {:<12} Windows counter: {}", num(t.mhz, " MHz"), num(counter_mhz, " MHz")));
            }
        }
    }
    if let Some(ec) = &s.ec {
        let r = ec.read_all();
        let f = e.hw.get_fan_levels().ok();
        if !r.any() {
            ln(sb, &format!("  ec: no answer ({})", scrub(&ec.last_error())));
        } else {
            let c_text = |v: i32| if v >= 0 { format!("{v} C") } else { "--".to_string() };
            ln(sb, &format!("  ec temperatures: CPU {}   GPU {}", c_text(r.cpu), c_text(r.gpu)));
            let mb = |i: usize| match f {
                Some(a) if a[i] >= 0 => (a[i] * 100).to_string(),
                _ => "--".to_string(),
            };
            let rp = |v: i32| if v >= 0 { v.to_string() } else { "--".to_string() };
            ln(sb, &format!("  ec fan rpm:      {} / {}   mailbox 0x2D: {} / {}", rp(r.rpm1), rp(r.rpm2), mb(0), mb(1)));
            let status = |i: usize, rpm: i32| -> String {
                match f {
                    Some(a) if a[i] >= 0 && rpm >= 0 => {
                        let want = a[i] * 100;
                        let slack = 500.max(want / 4);
                        let diff = (rpm - want).abs();
                        if diff <= slack {
                            format!("PASS (diff {diff} <= {slack})")
                        } else {
                            format!("FAIL (ec {rpm} vs mb {want}, diff {diff} > slack {slack})")
                        }
                    }
                    _ => "unverified (no mailbox reading)".to_string(),
                }
            };
            ln(sb, &format!("  tach verification: fan1 {} \u{b7} fan2 {}", status(0, r.rpm1), status(1, r.rpm2)));
            ln(
                sb,
                &format!(
                    "  ec control:      manual 0x{}   countdown {}   mode 0x{}   charge {}",
                    if r.manual >= 0 { format!("{:02X}", r.manual) } else { "??".to_string() },
                    if r.countdown >= 0 { format!("{} s", r.countdown) } else { "--".to_string() },
                    if r.mode >= 0 { format!("{:02X}", r.mode) } else { "??".to_string() },
                    if r.charge >= 0 { r.charge.to_string() } else { "--".to_string() }
                ),
            );
        }
        // The one thing about this controller that reading it cannot answer. Only when asked for, because everything else in this
        // report is read-only and that is what it is advertised as.
        let wanted = e.ec_fan_route_wanted();
        let probe_on = FAN_PROBE.load(Ordering::SeqCst);
        if probe_on && s.ec_verified && !wanted {
            ln(sb, "");
            ln(sb, "Which register drives the fans: not run.");
            ln(sb, "  The firmware's own fan channel works on this board, so NoOmen never writes these registers");
            ln(sb, "  here and the answer would not be used anywhere. Writing them regardless is what stopped both");
            ln(sb, "  fans on an 8C58 in 1.1: the firmware reads the same control byte, and a tool that changes it");
            ln(sb, "  behind the firmware's back leaves it refusing every level afterwards.");
        } else if probe_on && s.ec_verified {
            ln(sb, "");
            ln(sb, "Which register drives the fans (writes, briefly; only ever asks for more air than is already moving)");
            let (fallback, ceiling) = {
                let st = e.lock();
                (st.p.curve.fallback, st.p.curve.ceiling)
            };
            let (text, pair) = ec.probe_fan_write(fallback, ceiling);
            sb.push_str(&text);
            EC_PAIR_FOUND.store(pair, Ordering::SeqCst);
        } else if s.ec_verified && wanted {
            ln(sb, "  Run tools\\drivertest.cmd and answer yes to the fan test to find which register actually drives them.");
        }
    }
}

// support_diag.rs (Engine.Diagnostics) and support_report.rs (Support.Report) are `include!`d after this file by lib.rs: same module, so they
// share the imports and private helpers above. Nothing more to port from Support.cs / Engine.Diagnostics.
