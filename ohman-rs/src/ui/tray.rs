// SPDX-License-Identifier: GPL-3.0-or-later
// The tray icon of Ui.cs (item 7a): BuildTray, RefreshTray, TrayTip, UpdateTrayTemp, HideToTray/ShowPanel/TogglePanel/ExitApp (the window
// part) and the tray's SwitchGraphics. Only built with `--features gui` (tray-icon crate, pinned in Cargo.toml).
//
// PORT-NOTE (deviations, same behaviour as far as the crates allow):
//  * tray-icon has no "menu opening" event, so the check marks are refreshed from the window's frame loop (`Tray::refresh`, called every
//    frame, cheap: it only touches the menu when something changed) and right after every click on the menu.
//  * the window is hidden / shown with plain Win32 calls (FindWindowW by title + ShowWindow) from the tray's own event threads, so the
//    tray works even while egui is not drawing a hidden window. Exit posts WM_CLOSE to the window; eframe returns from run_native and
//    main.rs parks the engine, exactly like ExitApp in the C#.
//  * the graphics switch asks with a Win32 MessageBox (Yes = restart now, No = later, Cancel = leave it), like the C# MessageBox.
//  * the benchmark half of TrayTip and the balloon tips are not ported (the pill and the OSD flash report the benchmark instead).

use crate::engine::{Engine, GPU_MODE_NAMES, MODE_NAMES};
use crate::meta;
use crate::ui::mark;
use crate::ui::theme::{self, FAN_MODES, FAN_NAMES};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn ShowWindow(h: isize, cmd: i32) -> i32;
    fn SetForegroundWindow(h: isize) -> i32;
    fn IsWindowVisible(h: isize) -> i32;
    fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
    fn MessageBoxW(h: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

const SW_HIDE: i32 = 0;
const SW_RESTORE: i32 = 9; // shows, restores from minimised, activates
const WM_CLOSE: u32 = 0x0010;
const MB_YESNOCANCEL: u32 = 0x0003;
const MB_ICONQUESTION: u32 = 0x0020;
const MB_SETFOREGROUND: u32 = 0x0001_0000;
const MB_TOPMOST: u32 = 0x0004_0000;
const IDYES: i32 = 6;
const IDCANCEL: i32 = 2;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const TIP_MAX: usize = 63; // a Windows tooltip holds 63 characters
const NO_TEMP: i32 = i32::MIN;

/// Set by every click on the menu: the next `refresh` re-ticks the menu even if the engine reported no change.
static NEED_REFRESH: AtomicBool = AtomicBool::new(true);
static EXITING: AtomicBool = AtomicBool::new(false);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find(title: &str) -> isize {
    let t = wide(title);
    unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) }
}

// ---------------------------------------------------------------- the window (HideToTray / ShowPanel / TogglePanel / ExitApp)
/// HideToTray: the panel goes away, the process keeps running. (The settings are saved by the caller.)
pub fn hide_window(title: &str) {
    let h = find(title);
    if h != 0 {
        unsafe {
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// ShowPanel.
pub fn show_window(title: &str) {
    let h = find(title);
    if h != 0 {
        unsafe {
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
    }
}

pub fn window_visible(title: &str) -> bool {
    let h = find(title);
    h != 0 && unsafe { IsWindowVisible(h) } != 0
}

/// TogglePanel.
pub fn toggle_window(title: &str) {
    if window_visible(title) {
        hide_window(title);
    } else {
        show_window(title);
    }
}

pub fn exiting() -> bool {
    EXITING.load(Ordering::SeqCst)
}

/// ExitApp from the tray: ask the window to close; eframe returns from run_native and main.rs parks and disposes the engine.
pub fn exit_app(engine: &Arc<Engine>, title: &str) {
    if EXITING.swap(true, Ordering::SeqCst) {
        return;
    }
    // ExitApp: unregister the hotkeys and close the OSD before the window goes
    if let Some(h) = crate::hotkey_host::global() {
        h.stop();
    }
    crate::ui::flash::stop();
    #[cfg(feature = "gui")]
    crate::ui::bench_pill::stop(); // the benchmark pill, if a run ever showed it
    let h = find(title);
    if h != 0 {
        unsafe {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    } else {
        // no window to close (should not happen): hand the fans back ourselves, then leave
        engine.park_quiet(false);
        std::process::exit(0);
    }
}

// ---------------------------------------------------------------- the menu actions
/// Ui.cs SwitchGraphics, for the tray: write the mode and offer the restart it needs.
fn switch_graphics(engine: &Arc<Engine>, m: i32) {
    let current = {
        let st = engine.lock();
        if st.gpu_mode_pending >= 0 { st.gpu_mode_pending } else { st.gpu_mode }
    };
    if m == current {
        return;
    }
    let name = GPU_MODE_NAMES[m as usize];
    let text = format!(
        "Switch graphics to {name}?\n\nThe change is written now and takes effect after a restart, the same way OMEN Gaming Hub does it.\n\nRestart now?"
    );
    let (t, c) = (wide(&text), wide(meta::APP_NAME));
    let answer = unsafe { MessageBoxW(0, t.as_ptr(), c.as_ptr(), MB_YESNOCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST) };
    if answer == IDCANCEL {
        engine.changed();
        return;
    }
    if !engine.set_gpu_mode(m) {
        engine.changed();
        return;
    }
    if answer == IDYES {
        let msg = format!("{}: graphics mode change", meta::APP_NAME);
        let r = std::process::Command::new("shutdown.exe").args(["/r", "/t", "5", "/c", msg.as_str()]).creation_flags(CREATE_NO_WINDOW).spawn();
        if let Err(e) = r {
            engine.fire_toast(&format!("Restart failed: {e}"), true);
        }
    } else {
        engine.fire_toast(&format!("{name} after the next restart"), false);
    }
    engine.changed();
}

/// One click on the menu. Runs on the tray's event thread; anything that touches the firmware goes through the engine's ordered queue.
fn on_menu(engine: &Arc<Engine>, ctx: &eframe::egui::Context, title: &str, id: &str) {
    NEED_REFRESH.store(true, Ordering::SeqCst);
    let e = engine.clone();
    if let Some(n) = id.strip_prefix("mode") {
        if let Ok(i) = n.parse::<i32>() {
            engine.post(move || e.set_mode(i, false));
        }
    } else if let Some(n) = id.strip_prefix("fan") {
        if let Ok(i) = n.parse::<usize>() {
            if i < FAN_MODES.len() {
                let m = FAN_MODES[i];
                engine.post(move || {
                    let (f1, f2) = {
                        let s = e.sg();
                        (s.cur().fan1, s.cur().fan2)
                    };
                    e.set_fan(m, f1, f2, false);
                });
            }
        }
    } else if let Some(n) = id.strip_prefix("hz") {
        if let Ok(h) = n.parse::<i32>() {
            engine.post(move || e.set_refresh_rate(h));
        }
    } else if let Some(n) = id.strip_prefix("gfx") {
        if let Ok(m) = n.parse::<i32>() {
            if (0..=3).contains(&m) {
                // a modal box must not block the tray's event thread or the engine's queue
                let _ = std::thread::Builder::new().name("tray-gfx".into()).spawn(move || switch_graphics(&e, m));
            }
        }
    } else if id == "light" {
        let (fx, cur) = {
            let s = engine.sg();
            (s.light_effect, s.light)
        };
        let m = if cur == 0 { 1 } else { 0 }; // back on in whatever mode it was last in
        engine.post(move || e.set_light(m, fx, false));
    } else if id == "show" {
        show_window(title);
    } else if id == "exit" {
        exit_app(engine, title);
    }
    ctx.request_repaint();
}

// ---------------------------------------------------------------- the tray
pub struct Tray {
    icon: TrayIcon,
    modes: Vec<CheckMenuItem>,
    fans: Vec<CheckMenuItem>,
    hz: Vec<(i32, CheckMenuItem)>,
    gfx: Vec<(i32, CheckMenuItem)>,
    light: Option<CheckMenuItem>,
    shown_icon: Option<(i32, i32)>, // (mode, temperature or NO_TEMP) the icon on screen was drawn for
    shown_tip: String,
}

fn make_icon(mode: i32, label: Option<&str>) -> Option<Icon> {
    let rgba = mark::mark_rgba(theme::mode_color(mode), 32, label);
    Icon::from_rgba(rgba, 32, 32).ok()
}

fn check(id: &str, text: &str) -> CheckMenuItem {
    CheckMenuItem::with_id(id, text, true, false, None)
}

impl Tray {
    /// BuildTray. The click handlers are installed here; they live as long as the process.
    pub fn new(engine: &Arc<Engine>, ctx: &eframe::egui::Context, title: &str) -> Result<Tray, String> {
        let menu = Menu::new();
        let name = meta::APP_NAME;
        let head = MenuItem::new(format!("{name}   {}", meta::VERSION), false, None);
        let _ = menu.append(&head);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let mut modes = Vec::new();
        for (i, n) in MODE_NAMES.iter().enumerate() {
            let it = check(&format!("mode{i}"), n);
            let _ = menu.append(&it);
            modes.push(it);
        }
        let _ = menu.append(&PredefinedMenuItem::separator());

        // Fan
        let fan_menu = Submenu::new("Fan", true);
        let mut fans = Vec::new();
        for (i, n) in FAN_NAMES.iter().enumerate() {
            let it = check(&format!("fan{i}"), n);
            let _ = fan_menu.append(&it);
            fans.push(it);
        }
        let _ = menu.append(&fan_menu);

        // Screen: the refresh rate, and the graphics mode for anyone who switches between hybrid and the MUX
        let screen = Submenu::new("Screen", true);
        let mut hz = Vec::new();
        let mut any = false;
        for h in crate::display::choices() {
            let it = check(&format!("hz{h}"), &format!("{h} Hz refresh rate"));
            let _ = screen.append(&it);
            hz.push((h, it));
            any = true;
        }
        let modes_offered: Vec<i32> = [0, 1, 3].into_iter().filter(|m| engine.gpu_mode_offered(*m)).collect();
        let mut gfx = Vec::new();
        if modes_offered.len() >= 2 {
            let _ = screen.append(&PredefinedMenuItem::separator());
            for m in modes_offered {
                let it = check(&format!("gfx{m}"), &format!("{} graphics", GPU_MODE_NAMES[m as usize]));
                let _ = screen.append(&it);
                gfx.push((m, it));
                any = true;
            }
        }
        if any {
            let _ = menu.append(&screen);
        }

        // Keyboard: on or off. Which effect and what colour is a decision you make once, looking at it.
        let light = if engine.lock().light.is_some() {
            let it = check("light", "Keyboard lighting");
            let _ = menu.append(&it);
            Some(it)
        } else {
            None
        };

        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("show", format!("Show {name}"), true, None));
        let _ = menu.append(&MenuItem::with_id("exit", "Exit", true, None));

        let mode = engine.mode_index();
        let first = make_icon(mode, None).ok_or_else(|| "tray icon: bad icon data".to_string())?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false) // the left click toggles the panel (tray.MouseClick in the C#)
            .with_tooltip(name)
            .with_icon(first)
            .build()
            .map_err(|e| format!("tray icon: {e}"))?;

        {
            let (e, c, t) = (engine.clone(), ctx.clone(), title.to_string());
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                on_menu(&e, &c, &t, ev.id.0.as_str());
            }));
        }
        {
            let (c, t) = (ctx.clone(), title.to_string());
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                    toggle_window(&t);
                    c.request_repaint();
                }
            }));
        }
        Ok(Tray { icon, modes, fans, hz, gfx, light, shown_icon: Some((mode, NO_TEMP)), shown_tip: String::new() })
    }

    /// RefreshTray + TrayTip + UpdateTrayTemp in one cheap call, once per frame. `changed`: the engine reported a state change.
    pub fn refresh(&mut self, engine: &Engine, cpu_temp: f64, changed: bool) {
        let mode = engine.mode_index();
        let (fan, tray_temp, light_on) = {
            let s = engine.sg();
            (s.cur().fan, s.tray_temp, s.light != 0)
        };

        // UpdateTrayTemp: the number inside the mark, or the plain mark when it is off or no temperature is known
        let want = if tray_temp && !cpu_temp.is_nan() { cpu_temp.round_ties_even() as i32 } else { NO_TEMP };
        if self.shown_icon != Some((mode, want)) {
            let label = if want == NO_TEMP { None } else { Some(want.to_string()) };
            if let Some(ic) = make_icon(mode, label.as_deref()) {
                let _ = self.icon.set_icon(Some(ic));
                self.shown_icon = Some((mode, want));
            } else {
                crate::log::write("tray temp icon: bad icon data");
                self.shown_icon = Some((mode, want));
            }
        }

        // TrayTip (the benchmark half comes with item 8b)
        let tip = self.tip(engine, mode);
        if tip != self.shown_tip {
            let _ = self.icon.set_tooltip(Some(tip.as_str()));
            self.shown_tip = tip;
        }

        // RefreshTray: tick what is currently true
        if changed || NEED_REFRESH.swap(false, Ordering::SeqCst) {
            for (i, it) in self.modes.iter().enumerate() {
                it.set_checked(i as i32 == mode);
            }
            for (i, it) in self.fans.iter().enumerate() {
                it.set_checked(fan == FAN_MODES[i]);
            }
            let hz_now = crate::display::current_hz();
            for (h, it) in &self.hz {
                it.set_checked(*h == hz_now);
            }
            let gfx_now = {
                let st = engine.lock();
                if st.gpu_mode_pending >= 0 { st.gpu_mode_pending } else { st.gpu_mode }
            };
            for (m, it) in &self.gfx {
                it.set_checked(*m == gfx_now);
            }
            if let Some(it) = &self.light {
                it.set_checked(light_on);
            }
        }
    }

    fn tip(&self, engine: &Engine, mode: i32) -> String {
        let guard = engine.guard_active.load(Ordering::SeqCst);
        let max = engine.sg().cur().fan == crate::engine::settings::FanMode::Max;
        let mut tip = format!(
            "{} · {} · {} W budget{}",
            meta::APP_NAME,
            MODE_NAMES[mode as usize],
            engine.current_tdp(),
            if guard { " · thermal guard" } else if max { " · max fan" } else { "" }
        );
        if tip.chars().count() > TIP_MAX {
            tip = tip.chars().take(TIP_MAX).collect();
        }
        tip
    }
}
