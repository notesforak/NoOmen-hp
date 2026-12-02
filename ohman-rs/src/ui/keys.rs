// SPDX-License-Identifier: GPL-3.0-or-later
// What the global hotkeys and the OMEN key do (Ui.cs Hook/WM_HOTKEY, OnKey, CycleWithFlash, ToggleMaxWithFlash, RunKeyCommand), item 7a.
// `install` is called once by the app: it hands the engine the OMEN-key handler and starts the hotkey thread (hotkey_host.rs). Every
// action shows the OSD flash first (ui/flash.rs, works while the panel is hidden) and then does the work on the engine's queue, like the
// C# (Flash, then ApplyModeAsync / Bg(ToggleMaxFan)).
// The Benchmark hotkey (Ui.cs ToggleBench) calls ui/bench_ctl.rs.

use crate::engine::settings::{FanMode, KeyAction};
use crate::engine::Engine;
use crate::hotkey_host::HotkeyHost;
use crate::hotkeys::HotkeyAction;
use crate::ui::flash;
use crate::ui::{theme, tray};
use std::sync::Arc;

#[link(name = "shell32")]
unsafe extern "system" {
    #[link_name = "ShellExecuteW"]
    fn ShellExecuteWKeys(hwnd: isize, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Register the OMEN-key handler and start the hotkeys (they are registered only while Settings.hotkeys is on).
pub fn install(engine: &Arc<Engine>, title: &str) {
    {
        let (e, t) = (engine.clone(), title.to_string());
        engine.on_key_pressed(move |a| on_omen_key(&e, &t, a));
    }
    {
        let (e, t) = (engine.clone(), title.to_string());
        if HotkeyHost::start(engine.clone(), move |id| on_hotkey(&e, &t, id)).is_none() {
            crate::log::write("hotkeys: thread not started");
        }
    }
}

/// Ui.cs ApplyModeAsync, with the flash in front of it.
fn mode_with_flash(engine: &Arc<Engine>, i: i32) {
    flash::flash_mode(i);
    let e = engine.clone();
    engine.post(move || e.set_mode(i, false));
}

/// Ui.cs CycleWithFlash.
fn cycle_with_flash(engine: &Arc<Engine>) {
    mode_with_flash(engine, (engine.mode_index() + 1) % 3);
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
    let e = engine.clone();
    engine.post(move || e.toggle_max_fan());
}

/// WM_HOTKEY: id is the HotkeyAction (0..2 = the three modes, then max fan, cycle, benchmark). Runs on the hotkey thread.
fn on_hotkey(engine: &Arc<Engine>, _title: &str, id: usize) {
    if id <= 2 {
        mode_with_flash(engine, id as i32);
    } else if id == HotkeyAction::MaxFan as usize {
        max_fan_with_flash(engine);
    } else if id == HotkeyAction::Cycle as usize {
        cycle_with_flash(engine);
    } else if id == HotkeyAction::Benchmark as usize {
        // Ui.cs ToggleBench: start a run, or stop the one that is running (the controller lives with the window code)
        #[cfg(feature = "gui")]
        crate::ui::bench_ctl::toggle();
        #[cfg(not(feature = "gui"))]
        crate::log::write("hotkey: benchmark pressed (no window code in this build)");
    }
}

/// Ui.cs OnKey.
fn on_omen_key(engine: &Arc<Engine>, title: &str, a: KeyAction) {
    match a {
        KeyAction::Cycle => cycle_with_flash(engine),
        KeyAction::Show => tray::toggle_window(title),
        KeyAction::MaxFan => max_fan_with_flash(engine),
        KeyAction::Run => run_key_command(engine),
        KeyAction::Off => {}
    }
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
    let r = unsafe { ShellExecuteWKeys(0, op.as_ptr(), f.as_ptr(), if args.is_empty() { std::ptr::null() } else { a.as_ptr() }, std::ptr::null(), 1) };
    if r > 32 {
        flash::flash_for("OMEN key", &cmd, engine.mode_index(), theme::mode_color(engine.mode_index()));
    } else {
        engine.fire_toast(&format!("OMEN key command failed: error {r}"), true);
    }
}
