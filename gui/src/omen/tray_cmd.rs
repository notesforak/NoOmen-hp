//! Omen entries of the limiter's tray menu (stage S16), the dashboard's half.
//! The tray is a separate, normal (non-admin) program, and Omen lives inside the dashboard (admin). They talk through two small files
//! beside the exes (the same folder, so no extra permissions are needed):
//!  * `omen.cmd`    written by the tray ("<unix seconds>\n<command>\n"): `mode 0|1|2`, `fan 0|1|2` (Auto, Max, Curve), `light 0|1|2`
//!                  (off, Omen, Windows), `gfx 0|1|3` (Hybrid, Discrete, iGPU only), `show`. Read and deleted here once a second
//!                  (`poll`). A command older than 20 s is ignored (the dashboard was not running when it was sent).
//!  * `omen.status` written here ("<unix seconds>\n<one line>\n") for the tray's menu line; the tray treats it as stale after 20 s.
//! Safety: every write still goes through the engine thread and only while Omen is ACTIVE (host.rs). The graphics mode needs a restart,
//! so the tray only OPENS the confirmation card on the Settings page; nothing changes until the owner confirms there.

use super::host::{self, State};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FRESH_SECS: u64 = 20;
static LAST: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn deg(x: f64) -> String {
    if x.is_nan() { "--".to_string() } else { format!("{x:.0}\u{b0}") }
}

/// The tray asked for something that needs Omen in control: show the Omen tab on Home, where Take control is.
fn not_active(cmd: &str) -> bool {
    ohman_rs::log::write(&format!("tray: {cmd} ignored, Omen is not in control; showing the Omen tab"));
    super::page::SUB.store(0, Ordering::Relaxed);
    super::background::set_landing(true);
    true
}

/// The tray's Alt + + also switches the screen rate (60 / 144 Hz), but Omen keeps its own saved rate and puts it back whenever it
/// takes control (when the dashboard opens). So a moment after a mode change, whatever rate the screen really has is saved as
/// Omen's rate. Skipped on battery, where Omen's own low-Hz-on-battery rule decides.
fn remember_screen_rate() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(2500));
        host::run(|e| {
            if e.on_battery.load(Ordering::Relaxed) {
                return;
            }
            let hz = ohman_rs::display::current_hz();
            if hz > 0 {
                let mut s = e.sg();
                if s.refresh_hz != hz {
                    s.refresh_hz = hz;
                    s.save();
                }
            }
        });
    });
}

/// Reads the tray's command file once. Returns true when the dashboard should come to the front on the Omen tab.
pub(super) fn poll() -> bool {
    let path = ohman_rs::meta::exe_dir().join("omen.cmd");
    let Ok(text) = std::fs::read_to_string(&path) else { return false };
    let _ = std::fs::remove_file(&path);
    let mut lines = text.lines();
    let ts: u64 = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    let cmd = lines.next().unwrap_or("").trim().to_string();
    if cmd.is_empty() {
        return false;
    }
    if now().saturating_sub(ts) > FRESH_SECS {
        ohman_rs::log::write(&format!("tray: old command ignored: {cmd}"));
        return false;
    }
    ohman_rs::log::write(&format!("tray: command {cmd}"));
    let mut parts = cmd.split_whitespace();
    let verb = parts.next().unwrap_or("");
    let arg: i32 = parts.next().and_then(|a| a.parse().ok()).unwrap_or(-1);
    let snap = host::snapshot();
    let active = snap.state == State::Active;
    match verb {
        "show" => {
            // the tray's "Open dashboard": opens on Battery
            super::background::set_landing(false);
            true
        }
        "show-omen" => {
            // the tray's Omen menu "Open Omen tab"
            super::background::set_landing(true);
            true
        }
        "quit" => {
            super::background::request_quit();
            false
        }
        "release" => {
            // a new dashboard window wants the engine: only the window-less host acts on this (headless.rs)
            super::background::request_release();
            false
        }
        "mode" if (0..=2).contains(&arg) => {
            if !active {
                return not_active(&cmd);
            }
            ohman_rs::ui::flash::flash_mode(arg);
            host::run(move |e| e.set_mode(arg, false));
            remember_screen_rate();
            false
        }
        "fan" if (0..=2).contains(&arg) => {
            if !active {
                return not_active(&cmd);
            }
            host::set_fan_choice(arg);
            false
        }
        "light" if (0..=2).contains(&arg) => {
            if !active || !snap.light_present {
                return not_active(&cmd);
            }
            host::set_light(arg, snap.light_effect);
            false
        }
        "gfx" if matches!(arg, 0 | 1 | 3) => {
            // never changed from the tray: the Settings page asks first (it needs a restart)
            super::settings::ui().gfx_ask = Some(arg);
            super::page::SUB.store(3, Ordering::Relaxed);
            super::background::set_landing(true);
            true
        }
        _ => {
            ohman_rs::log::write(&format!("tray: unknown command {cmd}"));
            false
        }
    }
}

/// The line the tray shows in its Omen submenu; written when it changes and at least every 5 s.
pub(super) fn write_status() {
    let snap = host::snapshot();
    let text = match snap.state {
        State::Active | State::ReadOnly => {
            let mut t = format!("Omen {} \u{b7} {}", if snap.state == State::Active { "active" } else { "read-only" }, snap.mode_name);
            if let Some(s) = &snap.sensors {
                t.push_str(&format!(" \u{b7} CPU {} \u{b7} GPU {}", deg(s.cpu_temp), deg(s.gpu_temp)));
            }
            if let Some(f) = snap.fans {
                t.push_str(&format!(" \u{b7} fans {} / {} rpm", f[0] * 100, f[1] * 100));
            }
            t
        }
        _ => "Omen is off".to_string(),
    };
    // third line for the tray: what is current (tick boxes) and the CPU temperature for the icon
    let info = match snap.state {
        State::Active | State::ReadOnly => format!(
            "m={} f={} l={} g={} t={} tt={}",
            snap.mode_index,
            if snap.state == State::Active { snap.fan_choice } else { -1 },
            if snap.light_present { snap.light_mode } else { -1 },
            snap.extra.gpu_mode,
            snap.sensors.as_ref().map(|s| if s.cpu_temp.is_nan() { -1 } else { s.cpu_temp.round() as i32 }).unwrap_or(-1),
            snap.set.tray_temp as i32
        ),
        _ => "m=-1 f=-1 l=-1 g=-1 t=-1 tt=0".to_string(),
    };
    let full = format!("{text}\n{info}");
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref().is_some_and(|(t, at)| *t == full && at.elapsed() < Duration::from_secs(5)) {
            return;
        }
        *last = Some((full, Instant::now()));
    }
    let _ = std::fs::write(ohman_rs::meta::exe_dir().join("omen.status"), format!("{}\n{}\n{}\n", now(), text, info));
}

/// Window closing: the status line goes (the tray also treats an old one as "not running").
pub(super) fn clear() {
    let _ = std::fs::remove_file(ohman_rs::meta::exe_dir().join("omen.status"));
}
