//! Omen hotkeys, the OMEN key and the OSD flash (stage S14).
//! After ohman-rs\src\ui\keys.rs (which is egui-only and has the tray in it), rebuilt for the combined app:
//!  * ONE registration only: the hotkeys are registered here, inside the dashboard process, never also by ohman.exe (it must be closed
//!    while Omen is on). They are registered only while Omen is ACTIVE (engine armed); read-only / off / kill switch = no keys.
//!  * The limiter's own tray owns Alt+Plus. The hotkey host skips that binding (ohman-rs\src\hotkey_host.rs `taken_by_limiter`).
//!  * Every action does its work on the engine thread through `host::run` (only while Active), after the OSD flash.
//!  * "Show" (OMEN key) asks the dashboard to come to the front on the Omen tab (`take_show`, read by `omen_tick`).
//!  * The Benchmark hotkey starts / stops a run through bench_ctl.rs (S15).
//! The hotkeys live as long as the dashboard window: closing it ends the app (and parks the fans).

use super::host;
use ohman_rs::engine::Engine;
use ohman_rs::engine::settings::{FanMode, KeyAction};
use ohman_rs::hotkey_host::{self, HotkeyHost};
use ohman_rs::hotkeys::HotkeyAction;
use ohman_rs::ui::{flash, theme};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[link(name = "shell32")]
unsafe extern "system" {
    #[link_name = "ShellExecuteW"]
    fn ShellExecuteWOmen(hwnd: isize, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}

/// The engine the keys act on (set by `install`, cleared by `uninstall`).
static CUR: Mutex<Option<Arc<Engine>>> = Mutex::new(None);
/// The OMEN key said "Show": the dashboard should come to the front on the Omen tab.
static SHOW_REQ: AtomicBool = AtomicBool::new(false);

fn current() -> Option<Arc<Engine>> {
    CUR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// True once after the OMEN key asked to show the window.
pub(super) fn take_show() -> bool {
    SHOW_REQ.swap(false, Ordering::SeqCst)
}

/// Ask the dashboard to come to the front (the OMEN key's "Show", or a benchmark that could not start).
pub(super) fn request_show() {
    SHOW_REQ.store(true, Ordering::SeqCst);
}

/// Called by the engine host when an engine with the apply path is up (Take control). Hands the engine the OMEN-key handler and
/// (re)starts the hotkeys for it.
pub(super) fn install(engine: &Arc<Engine>) {
    *CUR.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine.clone());
    hotkey_host::set_engine(Some(engine.clone()));
    engine.on_key_pressed(on_omen_key);
    if HotkeyHost::start(engine.clone(), on_hotkey).is_none() {
        ohman_rs::log::write("omen: hotkeys: thread not started");
        return;
    }
    hotkey_host::set_enabled(true); // registers per Settings.hotkeys
    ohman_rs::log::write("omen: hotkeys and OMEN key ready");
}

/// Kill switch / exit: the keys are unregistered and nothing can act any more.
pub(super) fn uninstall() {
    hotkey_host::set_enabled(false);
    hotkey_host::set_engine(None);
    *CUR.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Window closing: end the hotkey thread (the keys are unregistered by it).
pub(super) fn quit() {
    uninstall();
    if let Some(h) = hotkey_host::global() {
        h.stop();
    }
    flash::stop();
}

/// Ui.cs ApplyModeAsync, with the flash in front of it.
fn mode_with_flash(i: i32) {
    flash::flash_mode(i);
    host::run(move |e| e.set_mode(i, false));
}

/// Ui.cs CycleWithFlash.
fn cycle_with_flash(engine: &Arc<Engine>) {
    mode_with_flash((engine.mode_index() + 1) % 3);
}

/// Ui.cs ToggleMaxWithFlash.
fn max_fan_with_flash(engine: &Arc<Engine>) {
    let on = engine.sg().cur().fan != FanMode::Max;
    flash::flash_for(
        if on { "Max fan" } else { "Fans auto" },
        if on { "Both fans to full speed" } else { "Back to the firmware curve" },
        -1,
        theme::mode_color(engine.mode_index()),
    );
    host::run(move |e| e.toggle_max_fan());
}

/// WM_HOTKEY: id is the HotkeyAction (0..2 = the three modes, then max fan, cycle, benchmark). Runs on the hotkey thread.
fn on_hotkey(id: usize) {
    let Some(engine) = current() else { return };
    if id <= 2 {
        mode_with_flash(id as i32);
    } else if id == HotkeyAction::MaxFan as usize {
        max_fan_with_flash(&engine);
    } else if id == HotkeyAction::Cycle as usize {
        cycle_with_flash(&engine);
    } else if id == HotkeyAction::Benchmark as usize {
        super::bench_ctl::toggle();
    }
}

/// Ui.cs OnKey (the OMEN key).
fn on_omen_key(a: KeyAction) {
    let Some(engine) = current() else { return };
    match a {
        KeyAction::Cycle => cycle_with_flash(&engine),
        KeyAction::Show => SHOW_REQ.store(true, Ordering::SeqCst),
        KeyAction::MaxFan => max_fan_with_flash(&engine),
        KeyAction::Run => run_key_command(&engine),
        KeyAction::Off => {}
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Ui.cs RunKeyCommand: the command line of Settings, started like a shell would ("file args", the file may be quoted).
fn run_key_command(engine: &Arc<Engine>) {
    let cmd = engine.sg().key_command.trim().to_string();
    if cmd.is_empty() {
        engine.fire_toast("OMEN key: no command set (Settings)", true);
        return;
    }
    let (mut file, mut args) = (cmd.clone(), String::new());
    if let Some(rest) = cmd.strip_prefix('"') {
        if let Some(q) = rest.find('"') {
            file = rest[..q].to_string();
            args = rest[q + 1..].trim().to_string();
        }
    } else if let Some(sp) = cmd.find(' ') {
        file = cmd[..sp].to_string();
        args = cmd[sp + 1..].to_string();
    }
    let (op, f, a) = (wide("open"), wide(&file), wide(&args));
    let r = unsafe { ShellExecuteWOmen(0, op.as_ptr(), f.as_ptr(), if args.is_empty() { std::ptr::null() } else { a.as_ptr() }, std::ptr::null(), 1) };
    if r > 32 {
        flash::flash_for("OMEN key", &cmd, engine.mode_index(), theme::mode_color(engine.mode_index()));
    } else {
        engine.fire_toast(&format!("OMEN key command failed: error {r}"), true);
    }
}
