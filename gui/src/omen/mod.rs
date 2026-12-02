// Omen tab (HP OMEN / Victus control).
// S2: engine library links and builds. S3: page shell (page.rs). S4: engine host thread (host.rs).
// S5: kill switch. S6: Home page, read-only (home.rs). S7: modes + power gain. S8: Fans page (fans.rs).
// S9: Lighting page (lighting.rs), sub-tab next to Home / Fans in page.rs.
// S12: Home extras. S13: Settings page (settings.rs + settings_more.rs), fourth sub-tab.
// S14: hotkeys, OMEN key, OSD flash (keys.rs).
// S15: Benchmark page (bench_ctl.rs controller + pill, bench_state.rs state, bench_ui.rs drawing pieces, bench_page.rs page, bench_views.rs Runs + Share).
// S16: the tray's Omen menu talks to the dashboard through omen.cmd / omen.status (tray_cmd.rs).
#![allow(dead_code)]

mod bench_ctl;
mod bench_page;
mod bench_state;
mod bench_ui;
mod bench_views;
mod background;
mod elevate;
mod fans;
mod headless;
pub(crate) mod host;
mod home;
mod keymap;
mod keys;
mod lighting;
mod page;
mod settings;
mod settings_more;
mod tray_cmd;

/// Not an administrator: starts an elevated copy (UAC question). True = the caller must end this process.
pub(crate) fn relaunch_as_admin_if_needed() -> bool {
    elevate::relaunch_if_needed()
}

/// Stop the engine thread (parks the fans if anything was written) and remove the status files.
pub(crate) fn shutdown() {
    host::shutdown();
    tray_cmd::clear();
    background::clear_alive();
}

/// Set by a real exit ("Exit Omen"): the window then ends without handing Omen to a new background host.
static NO_HANDOFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// "Exit Omen": everything stops, nothing is started afterwards.
pub(crate) fn exit_all() {
    NO_HANDOFF.store(true, std::sync::atomic::Ordering::SeqCst);
    shutdown();
}

/// Omen should go on without the window: it is in control, or the background switch is on.
pub(crate) fn keep_running_on_close() -> bool {
    background::enabled() || host::snapshot().state == host::State::Active
}

/// The window is closed: the engine stops (fans back to the firmware), and when Omen should go on, a window-less host starts and
/// takes control again with the saved settings. This process then ends, so the window's memory is freed.
pub(crate) fn close_all() {
    let keep = keep_running_on_close() && !NO_HANDOFF.load(std::sync::atomic::Ordering::SeqCst);
    shutdown();
    if keep {
        background::start_headless();
    }
}

pub(crate) fn hide_window() {
    background::hide();
}

// ---------------------------------------------------------------- "Reset everything" (About page, gui\src\reset.rs)

/// The laptop side of the reset: the kill switch's work without the two clicks (fans, lighting, mode, refresh rate, OMEN Gaming Hub
/// tasks), the engine stopped, and no omen.off left behind (a reset leaves Omen on, like a first install). Blocking: worker thread only.
pub(crate) fn reset_laptop_side(also_driver: bool) -> (Result<String, String>, Option<Result<String, String>>) {
    let laptop = host::reset_blocking(also_driver);
    (laptop, if also_driver { host::take_driver_result() } else { None })
}

/// True when the PawnIO driver is installed AND this app put it there (Ohman's rule: only then is removing it offered, because
/// FanControl or LibreHardwareMonitor may use the same driver). Cached for 5 s: the About page asks on every redraw.
pub(crate) fn driver_ours() -> bool {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = *c {
        if t.elapsed() < Duration::from_secs(5) {
            return v;
        }
    }
    let v = ohman_rs::driver::installed_version().is_some() && ohman_rs::engine::settings::Settings::load().driver_installed_by_ohman;
    *c = Some((Instant::now(), v));
    v
}

/// Removes the two scheduled tasks and the omen.bg flag ("Run Omen in the background").
pub(crate) fn remove_background_tasks() -> Result<(), String> {
    background::set_task(false)
}

/// Deletes the small files Omen keeps beside the exes: its settings (ohman.state), the flag and note files. The LOG IS NEVER DELETED
/// (the kill-switch rule). Returns how many files went and what could not be deleted.
pub(crate) fn remove_omen_files() -> (usize, Vec<String>) {
    let dir = ohman_rs::meta::exe_dir();
    let state = ohman_rs::engine::settings::file_path();
    let mut paths = vec![state.clone()];
    let mut tmp = state.into_os_string();
    tmp.push(".tmp");
    paths.push(std::path::PathBuf::from(tmp));
    for name in ["omen.off", "omen.bg", "omen.cmd", "omen.status", "gui.alive", "open.page", "tray.quit"] {
        paths.push(dir.join(name));
    }
    let mut removed = 0usize;
    let mut errors = Vec::new();
    for path in paths {
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => errors.push(format!("{}: {e}", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())),
        }
    }
    (removed, errors)
}

/// `--hidden`: run as the window-less Omen host and return when it ends.
pub(crate) fn run_headless() {
    headless::run();
}

/// Before the window opens. Returns false when this start must end: another dashboard window is already open (it was asked to come
/// to the front). A running host is asked to let go of the engine first, and this window then takes over (and takes control itself).
pub(crate) fn prepare_window_start() -> bool {
    let has = |flag: &str| std::env::args().any(|a| a == flag);
    if has("--omen") {
        background::set_start_on_omen();
    }
    if has("--resume") {
        background::set_resume();
        return true; // started by a hand-over: the other side is already gone
    }
    match background::alive_role() {
        Some(background::Role::Window) => {
            background::send_command("show");
            false
        }
        Some(background::Role::Host) => {
            background::send_command("release");
            background::set_resume();
            background::wait_host_gone(10);
            true
        }
        None => true,
    }
}
