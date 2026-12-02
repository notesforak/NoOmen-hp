// SPDX-License-Identifier: GPL-3.0-or-later
// Part 2 of the Settings page (`include!`d by settings_page.rs, same module, so the imports there are in scope): DRIVER, APP, footer
// links, the hotkey panel, the thermal guard sentence and the confirm dialogs. C# sources: Ui.cs UpdateDriverRow, DriverAction,
// BuildHotkeyPanel/OnHotkeyCapture, BuildGuardLine/SyncGuardLine, SetAutostart, the btnReset/btnDiag/btnSupport handlers.
//
// PORT-NOTE:
//  * the pencil glyph of the hotkey and guard rows is the word "Edit" / "Done" (same click, same behaviour).
//  * hotkeys are stored in `Settings.hotkey_text` directly (the Engine get/set of Engine.cs 1743-1770 is not ported yet) and taking a
//    key away from another action is done here. Every edit, the switch and Reset all call `hotkey_host::global().apply()`; a capture
//    pauses the global keys (`pause_for` lease, self-lifting); a binding Windows refused shows "in use" (`HotkeyHost::busy`).
//    Capture handles letters, digits and F1-F12.
//  * Reset: runs Engine::factory_reset, deletes the state file and log, then exits the process (C# set `resetting` so ExitApp deleted
//    the settings; there is no tray yet to shut down).
//  * the update row shows the version only (self-update is not ported on purpose).
//  * the autostart task is written from the same XML as C# TaskXml, the user as DOMAIN\USER (C# used the SID).

use crate::engine::driver::version_text;
use crate::ui::controls_paint::value_link;
use crate::engine::FanRoute;
use crate::hotkeys::{Hotkey, HotkeyTable, ALT, CTRL, SHIFT};
use crate::platform::DriverFor;
use std::process::Command;
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000; // background tools must not flash a console window
use std::sync::atomic::{AtomicBool, AtomicI32};
use std::sync::Mutex;

static AUTOSTART: AtomicI32 = AtomicI32::new(-1); // -1 not read yet, 0 off, 1 on
static CAPTURING: AtomicBool = AtomicBool::new(false); // this page has paused the global hotkeys for a key capture
static INBOX: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static DRIVER_CACHE: Mutex<Option<(Instant, bool, Option<(u32, u32, u32, u32)>)>> = Mutex::new(None);

enum Msg {
    Diag(String),
    Report { text: String, path: String, url: String },
    DriverCheck(String),
}

fn inbox(m: Msg) {
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).push(m);
}

/// Work that is slow and touches no firmware: off the engine's ordered queue.
fn slow(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("settings-slow".into()).spawn(f);
}

/// RegisterHotkeys by the current settings: after the switch or any binding changed (the hotkey thread reads the settings itself).
fn hk_apply() {
    if let Some(h) = crate::hotkey_host::global() {
        h.apply();
    }
}

fn word(ui: &mut egui::Ui, t: &str) {
    ui.label(egui::RichText::new(t).size(12.5).color(c32(theme::DESC)));
}

fn hold_text(s: i32) -> String {
    if s % 60 == 0 && s >= 60 { format!("{} min", s / 60) } else { format!("{s} s") }
}

fn restart_windows(why: &str) -> std::io::Result<std::process::Child> {
    Command::new(crate::net::system32_tool("shutdown.exe", "shutdown.exe")).args(["/r", "/t", "5", "/c", &format!("NoOmen: {why}")]).creation_flags(CREATE_NO_WINDOW).spawn()
}

fn key_to_vk(k: egui::Key) -> Option<u32> {
    let n = format!("{k:?}");
    if n.len() == 1 && n.as_bytes()[0].is_ascii_uppercase() {
        return Some(n.as_bytes()[0] as u32);
    }
    if let Some(d) = n.strip_prefix("Num") {
        if let Ok(v) = d.parse::<u32>() {
            return Some(0x30 + v);
        }
    }
    if let Some(d) = n.strip_prefix('F') {
        if let Ok(v) = d.parse::<u32>() {
            if (1..=12).contains(&v) {
                return Some(0x6F + v);
            }
        }
    }
    None
}

impl SettingsPage {
    // ------------------------------------------------------------ DRIVER
    fn driver_facts(engine: &Arc<Engine>) -> (bool, Option<(u32, u32, u32, u32)>) {
        if engine.hw.is_demo() {
            return (engine.driver_ready(), None);
        }
        let mut c = DRIVER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, i, v)) = *c {
            if t.elapsed() < Duration::from_secs(2) {
                return (i, v);
            }
        }
        let v = crate::driver::installed_version();
        let inst = crate::driver::installed();
        *c = Some((Instant::now(), inst, v));
        (inst, v)
    }

    fn section_driver(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let demo = engine.hw.is_demo();
        let (installed, version) = Self::driver_facts(engine);
        let busy = engine.driver_busy.load(Ordering::SeqCst);
        let (use_driver, pending, by_ohman) = {
            let s = engine.sg();
            (s.driver_use, s.driver_restart_pending, s.driver_installed_by_ohman)
        };
        let ready = engine.driver_ready();
        let (fan_levels, route_ec, has_cpu, why) = {
            let st = engine.lock();
            (st.p.driver_for.contains(DriverFor::FAN_LEVELS), st.route == FanRoute::Ec, st.cpu.is_some(), st.driver_why.clone())
        };
        let intel = demo || crate::cpu::is_intel();
        let outdated = !demo && installed && version.map_or(false, |v| v < crate::driver::MIN_VERSION);
        let gains = format!(
            "{}{}",
            if intel { "more accurate CPU temperature, power limits & throttle reasons" } else { "a more accurate CPU temperature" },
            if fan_levels { ", and fan levels on this board" } else { "" }
        );
        #[derive(PartialEq, Clone, Copy)]
        enum St { Busy, Restart, NotInstalled, Off, Outdated, Ready, Broken }
        let mut title = "Hardware driver";
        let (mut name, mut link): (Option<String>, Option<&str>) = (None, None);
        let sub: String;
        let state;
        if busy {
            sub = engine.driver_progress_text();
            state = St::Busy;
        } else if pending && !ready {
            sub = "Installed · restart Windows to finish".into();
            link = Some("Restart now");
            state = St::Restart;
        } else if !installed {
            sub = format!("Adds {gains}");
            link = Some("Install");
            state = St::NotInstalled;
        } else if !use_driver {
            sub = format!("Off · adds {gains}");
            state = St::Off;
        } else if outdated {
            name = Some(format!("PawnIO{}", version.map_or(String::new(), |v| format!(" {}", version_text(v)))));
            sub = format!(" · needs {} or newer", version_text(crate::driver::MIN_VERSION));
            link = Some("Update");
            state = St::Outdated;
        } else if ready {
            name = Some(format!("PawnIO{}", version.map_or(String::new(), |v| format!(" {}", version_text(v)))));
            let mut does = if route_ec { Some("fan levels".to_string()) } else { None };
            if has_cpu {
                let c = if intel { "CPU temperature and power limits" } else { "CPU temperature" };
                does = Some(match does { Some(d) => format!("{d} and {c}"), None => c.to_string() });
            }
            sub = format!(" · {}", if demo { "simulated".to_string() } else { does.unwrap_or_else(|| "open".to_string()) });
            if !demo && by_ohman {
                link = Some("Remove");
            }
            state = St::Ready;
        } else {
            title = "Hardware driver not detected";
            sub = why;
            link = Some("Troubleshoot");
            state = St::Broken;
        }
        let show_switch = installed && !busy;
        Self::section(ui, "DRIVER", 26.0, 6.0);
        let mut clicked_link = false;
        let mut sw = demo || use_driver;
        let mut flipped = false;
        line2(ui);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 130.0).max(60.0));
                widgets::row(ui, title);
                ui.add_space(3.0);
                if let Some(n) = &name {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if widgets::link(ui, n, accent).on_hover_text(crate::driver::SOURCE_URL).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(crate::driver::SOURCE_URL));
                        }
                        word(ui, &sub);
                    });
                } else {
                    ui.label(egui::RichText::new(&sub).size(12.0).color(c32(theme::DESC)));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if show_switch {
                    sw = self.flip_value("driver", sw);
                    let (f, r) = widgets::switch_resp(ui, &mut sw, false, accent);
                    r.on_hover_text("Read the CPU's own temperature and power limits through the driver, and drive the fans through it where the firmware refuses");
                    flipped = f;
                    ui.add_space(18.0);
                }
                if let Some(l) = link {
                    let r = widgets::link(ui, l, accent);
                    let r = match state {
                        St::NotInstalled | St::Outdated => r.on_hover_text("Same driver FanControl, LibreHardwareMonitor and a dozen other hardware tools install. Removable any time."),
                        St::Ready => r.on_hover_text("Safe, NoOmen falls back to the temperature Windows reports."),
                        _ => r,
                    };
                    clicked_link = r.clicked();
                }
            });
        });
        ui.add_space(14.0);
        if flipped {
            self.flips.insert("driver", Flip { v: sw, at: Instant::now() });
            let e = engine.clone();
            engine.post(move || e.set_driver_use(sw));
        }
        if clicked_link {
            let e = engine.clone();
            match state {
                St::NotInstalled | St::Outdated => {
                    if demo {
                        engine.fire_toast("Simulated hardware: nothing to install", true);
                    } else if !busy {
                        slow(move || e.install_driver());
                    }
                }
                St::Restart => self.confirm = Some(Confirm::RestartWindows),
                St::Broken => {
                    slow(move || {
                        let d = crate::support::driver_report(&e);
                        crate::log::write(&d);
                        inbox(Msg::DriverCheck(d));
                    });
                }
                St::Ready => slow(move || {
                    e.remove_driver(true);
                }),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------ APP
    fn section_app(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let (tray, pill, hide_light, poll) = {
            let s = engine.sg();
            (s.tray_temp, s.bench_pill, s.hide_light, s.poll_ms)
        };
        let has_light = engine.lock().light.is_some();
        Self::section(ui, "APP", 26.0, 6.0);
        if let Some(on) = self.switch_row(ui, "tray", "Temperature in the tray", "CPU temperature drawn on the tray icon", tray, accent) {
            let e = engine.clone();
            engine.post(move || e.set_tray_temp(on));
        }
        if let Some(on) = self.switch_row(ui, "pill", "Benchmark overlay", "Warm-up, countdown and result over the game", pill, accent) {
            let e = engine.clone();
            engine.post(move || e.set_bench_pill(on));
        }
        if has_light || hide_light {
            let sub = if !hide_light && !has_light { "Back when NoOmen next starts" } else { "Turn off for a white-only backlight. Fn still switches it" };
            if let Some(on) = self.switch_row(ui, "light_page", "Keyboard lighting controls", sub, !hide_light, accent) {
                let e = engine.clone();
                engine.post(move || e.set_hide_light(!on));
                if on && !has_light {
                    engine.fire_toast("The keyboard page comes back when NoOmen next starts", false);
                }
            }
        }
        // Start with Windows
        if AUTOSTART.load(Ordering::Relaxed) < 0 {
            AUTOSTART.store(-2, Ordering::Relaxed); // read in flight
            slow(|| {
                let on = Command::new(crate::net::system32_tool("schtasks.exe", "schtasks")).args(["/Query", "/TN", crate::meta::APP_NAME]).creation_flags(CREATE_NO_WINDOW).output().map_or(false, |o| o.status.success());
                AUTOSTART.store(on as i32, Ordering::Relaxed);
            });
        }
        let real = AUTOSTART.load(Ordering::Relaxed) == 1;
        if let Some(on) = self.switch_row(ui, "autostart", "Start with Windows", "Scheduled task, no prompt at logon", real, accent) {
            let e = engine.clone();
            slow(move || set_autostart(&e, on));
        }
        // Sensor refresh
        let want = if poll <= 500 { 0 } else if poll <= 1000 { 1 } else { 2 };
        {
            let s = self.poll_seg_mut();
            if s.selected() != Some(want) {
                let first = s.selected().is_none();
                s.select(want, !first);
            }
        }
        let mut picked = None;
        Self::row_with(ui, "Sensor refresh", Some("While the window is open. Faster costs a little battery"), 130.0, |ui| {
            picked = seg(ui, self.poll_seg_mut(), accent);
        });
        if let Some(i) = picked {
            let ms = Self::poll_ms_values()[i];
            let mut s = engine.sg();
            s.poll_ms = ms;
            s.save();
        }
        // Uninstall
        let mut reset = false;
        Self::row_with(ui, "Uninstall", Some("Resets to default then quits"), 50.0, |ui| {
            reset = widgets::link(ui, "Reset", accent).clicked();
        });
        if reset {
            self.confirm = Some(Confirm::Reset);
        }
        // Version only: self-update is not ported
        Self::row_with(ui, "Version", Some(crate::meta::VERSION), 10.0, |_ui| {});
    }

    // ------------------------------------------------------------ footer
    fn footer(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        // results of the slow jobs
        let msgs: Vec<Msg> = std::mem::take(&mut *INBOX.lock().unwrap_or_else(|e| e.into_inner()));
        for m in msgs {
            match m {
                Msg::Diag(d) => self.diag = Some(d),
                Msg::DriverCheck(d) => {
                    ui.ctx().copy_text(d.clone());
                    self.diag = Some(d);
                    engine.fire_toast("Copied - paste it into a GitHub issue or Discord", false);
                }
                Msg::Report { text, path, url } => {
                    ui.ctx().copy_text(text.clone());
                    self.diag = Some(text);
                    engine.fire_toast("Copied. Paste it into the issue, or drag support-info.txt in", false);
                    // Explorer first, browser second, so the issue form is the window left in front
                    if !path.is_empty() {
                        let _ = Command::new("explorer.exe").arg(format!("/select,{path}")).spawn();
                    }
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
            self.busy_label.clear();
        }
        ui.add_space(10.0);
        widgets::divider(ui);
        ui.add_space(14.0);
        let grey = theme::SEG_TEXT;
        ui.horizontal(|ui| {
            let diag_busy = self.busy_label.contains_key("diag");
            if widgets::link(ui, "Diagnostics", grey).clicked() {
                if self.diag.is_some() {
                    self.diag = None;
                } else if !diag_busy {
                    self.diag = Some("running…".into());
                    self.busy_label.insert("diag", Instant::now());
                    let e = engine.clone();
                    slow(move || {
                        let d = crate::support::diagnostics(&e);
                        crate::log::write(&d);
                        inbox(Msg::Diag(d));
                    });
                }
            }
            ui.add_space(22.0);
            let rep_busy = self.busy_label.contains_key("report");
            let label = if rep_busy { "collecting…" } else { "Report Issue" };
            if widgets::link(ui, label, grey).on_hover_text("Collects everything needed to add or fix this laptop, copies it, and opens a prefilled GitHub issue").clicked() && !rep_busy {
                self.busy_label.insert("report", Instant::now());
                let e = engine.clone();
                slow(move || {
                    let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::support::report(&e))).unwrap_or_else(|_| "support report failed".into());
                    let path = crate::log::path().parent().map(|p| p.join("support-info.txt")).and_then(|p| std::fs::write(&p, &text).ok().map(|_| p.to_string_lossy().to_string())).unwrap_or_default();
                    let url = crate::support::issue_url(&e, Some(&text));
                    inbox(Msg::Report { text, path, url });
                });
            }
            ui.add_space(22.0);
            if widgets::link(ui, "Log", grey).clicked() {
                let _ = Command::new("explorer.exe").arg(crate::log::path()).spawn();
            }
            ui.add_space(22.0);
            if widgets::link(ui, "Exit NoOmen", accent).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        if !self.busy_label.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    // ------------------------------------------------------------ hotkeys
    fn get_hotkeys(engine: &Arc<Engine>) -> (Vec<Hotkey>, bool) {
        let d = HotkeyTable::defaults();
        let s = engine.sg();
        let custom = s.hotkey_text.iter().any(|t| t.is_some());
        let v = (0..HotkeyTable::COUNT)
            .map(|i| match s.hotkey_text.get(i).cloned().flatten() {
                None => d[i],
                Some(t) if t.is_empty() => Hotkey::NONE,
                Some(t) => Hotkey::try_parse(&t).unwrap_or(d[i]),
            })
            .collect();
        (v, custom)
    }

    fn set_hotkey(engine: &Arc<Engine>, idx: usize, h: Hotkey) {
        let (cur, _) = Self::get_hotkeys(engine);
        let mut s = engine.sg();
        for j in 0..HotkeyTable::COUNT {
            if j != idx && !h.is_empty() && cur[j].same(&h) {
                s.hotkey_text[j] = Some(String::new()); // taken from the action that had it
            }
        }
        s.hotkey_text[idx] = Some(if h.is_empty() { String::new() } else { h.parts().join("+") });
        s.save();
        drop(s);
        engine.changed();
        hk_apply();
    }

    fn hotkeys_row(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, on_real: bool, accent: Rgb) {
        let (keys, custom) = Self::get_hotkeys(engine);
        let key = engine.sg().key;
        let omen = match key {
            KeyAction::Show => Some("NoOmen"),
            KeyAction::Cycle => Some("cycles"),
            KeyAction::MaxFan => Some("max fan"),
            KeyAction::Run => Some("runs a command"),
            _ => None,
        };
        let summary = HotkeyTable::summary(&keys, omen);
        let mut on = self.flip_value("hotkeys", on_real);
        let mut flipped = false;
        line2(ui);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 110.0).max(60.0));
                widgets::row(ui, "Hotkeys");
                if !self.hotkeys_open {
                    ui.add_space(3.0);
                    ui.label(egui::RichText::new(&summary).font(egui::FontId::new(11.0, egui::FontFamily::Monospace)).color(c32(theme::DESC)));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                flipped = widgets::switch(ui, &mut on, false, accent);
                ui.add_space(12.0);
                let t = if self.hotkeys_open { "Done" } else { "Edit" };
                if widgets::link(ui, t, accent).on_hover_text("Change the shortcuts: click one, then press the keys you want. Esc keeps the old one, Backspace removes it.").clicked() {
                    self.hotkeys_open = !self.hotkeys_open;
                    if !self.hotkeys_open {
                        self.listening = None;
                    }
                }
            });
        });
        if flipped {
            self.flips.insert("hotkeys", Flip { v: on, at: Instant::now() });
            self.listening = None;
            let e = engine.clone();
            engine.post(move || {
                e.set_hotkeys(on);
                hk_apply(); // register or unregister the keys now, per the switch
            });
        }
        if self.hotkeys_open {
            ui.add_space(8.0);
            let host = crate::hotkey_host::global();
            // capture: the next key press while a cap is waiting
            if let Some(idx) = self.listening {
                let evs = ui.input(|i| i.events.clone());
                for ev in evs {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                        if key == egui::Key::Escape {
                            self.listening = None;
                        } else if key == egui::Key::Backspace {
                            Self::set_hotkey(engine, idx, Hotkey::NONE);
                            self.listening = None;
                        } else if let Some(vk) = key_to_vk(key) {
                            let mods = (if modifiers.alt { ALT } else { 0 }) | (if modifiers.ctrl { CTRL } else { 0 }) | (if modifiers.shift { SHIFT } else { 0 });
                            let h = Hotkey::new(mods, vk);
                            if h.valid() {
                                Self::set_hotkey(engine, idx, h);
                                self.listening = None;
                            } else {
                                engine.fire_toast("Hold Ctrl, Alt, Shift or Win with it, or use an F-key", true);
                            }
                        }
                    }
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            for i in 0..HotkeyTable::COUNT {
                ui.horizontal(|ui| {
                    ui.set_height(26.0);
                    let r = ui.add(egui::Label::new(egui::RichText::new(HotkeyTable::NAMES[i]).size(13.0).color(c32(theme::TEXT))).sense(Sense::click()));
                    let mut hit = r.clicked();
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Windows refused this binding at registration: another program holds it (hotkey_host::busy)
                        let taken = on_real && host.as_ref().map_or(false, |h| h.busy(i));
                        let (text, col) = if self.listening == Some(i) {
                            ("Press keys…".to_string(), accent)
                        } else if keys[i].is_empty() {
                            ("none".to_string(), theme::DESC)
                        } else if taken {
                            (format!("{} · in use", keys[i].parts().join("+")), theme::WARN)
                        } else {
                            (keys[i].parts().join("+"), theme::TEXT)
                        };
                        let cap = egui::Frame::new().fill(c32(theme::PILL)).stroke(egui::Stroke::new(1.0, c32(theme::LINE))).corner_radius(4.0).inner_margin(egui::Margin::symmetric(6, 2))
                            .show(ui, |ui| ui.label(egui::RichText::new(text).font(egui::FontId::new(11.0, egui::FontFamily::Monospace)).color(c32(col))));
                        hit |= cap.response.interact(Sense::click()).clicked();
                        if taken {
                            let _ = cap.response.clone().on_hover_text("Another program already uses this key. Pick another one, or close that program.");
                        }
                    });
                    if hit {
                        self.listening = Some(i);
                    }
                });
            }
            if custom {
                ui.horizontal(|ui| {
                    ui.set_height(26.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::link(ui, "Reset all", accent).clicked() {
                            self.listening = None;
                            let mut s = engine.sg();
                            for t in s.hotkey_text.iter_mut() {
                                *t = None;
                            }
                            s.save();
                            drop(s);
                            engine.changed();
                            hk_apply();
                        }
                    });
                });
            }
        }
        // Ui.cs StartListening / StopListening: the global keys step aside while a capture waits for a key, so the keys being typed reach
        // this window and do not fire what they are bound to. The lease lifts itself if the page is left or the window hidden mid-capture.
        if self.hotkeys_open && self.listening.is_some() {
            CAPTURING.store(true, Ordering::Relaxed);
            if let Some(h) = crate::hotkey_host::global() {
                h.pause_for(1500);
            }
        } else if CAPTURING.swap(false, Ordering::Relaxed) {
            if let Some(h) = crate::hotkey_host::global() {
                h.pause(false);
            }
        }
        ui.add_space(14.0);
    }

    // ------------------------------------------------------------ thermal guard
    /// BuildGuardLine / SyncGuardLine: every list holds the value the engine is running, so the words never say one rule while the
    /// guard runs another.
    fn ensure_chips(&mut self, engine: &Arc<Engine>) {
        let (cpu_hot, ch_hot, lvl, hold) = (engine.guard_cpu_hot(), engine.guard_chassis_hot(), engine.guard_level(), engine.guard_hold_seconds());
        let stale = match &self.chips {
            None => true,
            Some(c) => {
                cpu_hot < c.cpu_lo || cpu_hot >= c.cpu_lo + c.cpu.items.len() as i32
                    || ch_hot < c.chassis_lo || ch_hot >= c.chassis_lo + c.chassis.items.len() as i32
                    || !c.levels.contains(&lvl) || !c.holds.contains(&hold)
            }
        };
        if stale {
            let ceiling = engine.lock().p.curve.ceiling;
            let (cpu_lo, ch_lo) = (cpu_hot.min(70), ch_hot.min(40));
            let degrees = |lo: i32, hi: i32| -> Vec<String> { (lo..=hi).map(|d| format!("{d}°")).collect() };
            let mut cpu = ValueLink::new(&[]);
            cpu.items = degrees(cpu_lo, 90.max(95).max(cpu_hot));
            let mut chassis = ValueLink::new(&[]);
            chassis.items = degrees(ch_lo, 75.max(ch_hot));
            let mut levels = vec![0];
            let mut pct = 90;
            while pct >= 50 {
                let l = (ceiling as f64 * pct as f64 / 100.0).round_ties_even() as i32;
                if !levels.contains(&l) {
                    levels.push(l);
                }
                pct -= 10;
            }
            if lvl > 0 && !levels.contains(&lvl) {
                levels.push(lvl);
                levels.sort();
                levels.reverse();
                levels.retain(|l| *l != 0);
                levels.insert(0, 0);
            }
            let mut fans = ValueLink::new(&[]);
            fans.items = levels.iter().map(|l| if *l == 0 { "max".to_string() } else { engine.rpm(*l) }).collect();
            let mut holds = vec![30, 60, 120, 180, 300];
            if !holds.contains(&hold) {
                holds.push(hold);
                holds.sort();
            }
            let mut hv = ValueLink::new(&[]);
            hv.items = holds.iter().map(|s| hold_text(*s)).collect();
            self.chips = Some(GuardChips { cpu, chassis, fans, hold: hv, cpu_lo, chassis_lo: ch_lo, levels, holds });
        }
        let editable = self.guard_open;
        if let Some(c) = self.chips.as_mut() {
            if self.guard_at.is_none() {
                c.cpu.set_index((cpu_hot - c.cpu_lo).max(0) as usize);
                c.chassis.set_index((ch_hot - c.chassis_lo).max(0) as usize);
                c.fans.set_index(c.levels.iter().position(|l| *l == lvl).unwrap_or(0));
                c.hold.set_index(c.holds.iter().position(|s| *s == hold).unwrap_or(0));
            }
            for v in [&mut c.cpu, &mut c.chassis, &mut c.fans, &mut c.hold] {
                v.editable = editable;
            }
        }
    }

    fn guard_row(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, real: bool, accent: Rgb) {
        self.ensure_chips(engine);
        let mut on = self.flip_value("guard", real);
        let mut flipped = false;
        let mut changed = false;
        line2(ui);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 100.0).max(60.0));
                widgets::row(ui, "Thermal guard");
                ui.add_space(4.0);
                if let Some(c) = self.chips.as_mut() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for w in ["When", "CPU"] {
                            word(ui, w);
                        }
                        changed |= value_link(ui, &mut c.cpu).is_some();
                        for w in ["or", "chassis"] {
                            word(ui, w);
                        }
                        changed |= value_link(ui, &mut c.chassis).is_some();
                        for w in ["turn", "fans"] {
                            word(ui, w);
                        }
                        changed |= value_link(ui, &mut c.fans).is_some();
                        word(ui, "for");
                        changed |= value_link(ui, &mut c.hold).is_some();
                    });
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                flipped = widgets::switch(ui, &mut on, false, accent);
                ui.add_space(10.0);
                let t = if self.guard_open { "Done" } else { "Edit" };
                if widgets::link(ui, t, accent).on_hover_text("Change the rule").clicked() {
                    self.guard_open = !self.guard_open;
                }
            });
        });
        ui.add_space(14.0);
        if changed {
            self.guard_at = Some(Instant::now());
        }
        if let Some(t) = self.guard_at {
            if t.elapsed() >= Duration::from_millis(250) {
                self.guard_at = None;
                if let Some(c) = &self.chips {
                    let (cpu, ch) = (c.cpu_lo + c.cpu.index() as i32, c.chassis_lo + c.chassis.index() as i32);
                    let (lv, hd) = (c.levels[c.fans.index()], c.holds[c.hold.index()]);
                    let e = engine.clone();
                    engine.post(move || e.set_guard_limits(cpu, ch, lv, hd));
                }
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(60));
            }
        }
        if flipped {
            if on {
                self.flips.insert("guard", Flip { v: true, at: Instant::now() });
                let e = engine.clone();
                engine.post(move || e.set_guard(true));
            } else {
                self.confirm = Some(Confirm::GuardOff); // switching the safety net off asks twice, wherever it is done from
            }
        }
    }

    // ------------------------------------------------------------ the questions
    fn confirm_window(&mut self, ctx: &egui::Context, engine: &Arc<Engine>, accent: Rgb) {
        let Some(c) = self.confirm.clone() else { return };
        let (text, buttons): (String, &[&str]) = match &c {
            Confirm::Graphics(m) => (
                format!("Switch graphics to {}?\n\nThe change is written now and takes effect after a restart, the same way OMEN Gaming Hub does it.\n\nRestart now?", GPU_MODE_NAMES[*m as usize]),
                &["Yes", "No", "Cancel"],
            ),
            Confirm::GuardOff => {
                let (cpu, ch) = { let st = engine.lock(); (st.p.guard.cpu_hot, st.p.guard.chassis_hot) };
                (
                    format!("Turn the thermal guard off?\n\nThe guard forces both fans to maximum when the CPU passes {cpu}°, the chassis sensor passes {ch}°, or the fans read stalled while the machine is warm. With it off, nothing in NoOmen will step in.\n\nTurn it off?"),
                    &["Yes", "No"],
                )
            }
            Confirm::Reset => (
                "Undo everything NoOmen changed, then quit?\n\nIt re-enables OMEN Gaming Hub's tasks, gives the keyboard back to Windows, puts the refresh rate back, sets the mode to balanced, hands the fans back to the firmware, turns the backlight on, and deletes its own settings and log.\n\nThe graphics mode is left as you set it, because changing that needs a restart.\n\nAfterwards its settings and log are gone and nothing else of the Omen page is left behind.".to_string(),
                &["Yes", "No"],
            ),
            Confirm::ResetDriver => ("Also remove the driver NoOmen installed?\n\nSay No if another program (FanControl, LibreHardwareMonitor) uses it.".to_string(), &["Yes", "No"]),
            Confirm::RestartWindows => ("Restart Windows now to finish installing the driver?".to_string(), &["Yes", "No"]),
        };
        let mut answer: Option<usize> = None;
        egui::Window::new("NoOmen").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).fixed_size([310.0, 0.0]).show(ctx, |ui| {
            ui.label(egui::RichText::new(&text).size(12.5).color(c32(theme::TEXT)));
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                for (i, b) in buttons.iter().enumerate() {
                    if ui.button(egui::RichText::new(*b).color(c32(if i == 0 { accent } else { theme::TEXT }))).clicked() {
                        answer = Some(i);
                    }
                }
            });
        });
        let Some(a) = answer else { return };
        self.confirm = None;
        let e = engine.clone();
        match (c, a) {
            (Confirm::Graphics(m), 0) | (Confirm::Graphics(m), 1) => {
                let restart = a == 0;
                engine.post(move || {
                    if e.set_gpu_mode(m) {
                        if restart {
                            if restart_windows("graphics mode change").is_err() {
                                e.fire_toast("Restart failed", true);
                            }
                        } else {
                            e.fire_toast(&format!("{} after the next restart", GPU_MODE_NAMES[m as usize]), false);
                        }
                    }
                });
            }
            (Confirm::GuardOff, 0) => {
                self.flips.insert("guard", Flip { v: false, at: Instant::now() });
                engine.post(move || e.set_guard(false));
            }
            (Confirm::Reset, 0) => {
                let by_ohman = engine.sg().driver_installed_by_ohman;
                if by_ohman && !engine.hw.is_demo() && engine.driver_ready() {
                    self.confirm = Some(Confirm::ResetDriver);
                } else {
                    do_reset(engine.clone(), false);
                }
            }
            (Confirm::ResetDriver, a) => do_reset(e, a == 0),
            (Confirm::RestartWindows, 0) => {
                if restart_windows("finishing the driver install").is_err() {
                    engine.fire_toast("Restart failed", true);
                }
            }
            _ => {}
        }
    }
}

/// The Reset link's work: undo everything, delete the state file and log, quit. Off the UI thread.
fn do_reset(e: Arc<Engine>, also_driver: bool) {
    slow(move || {
        let mut what = e.factory_reset();
        if also_driver && e.remove_driver(false) {
            what.push_str("  - removed the driver\n");
        }
        set_autostart(&e, false);
        e.fire_toast(if what.is_empty() { "Done. NoOmen closes now." } else { "Done. NoOmen closes now. Its Omen settings and log are removed." }, false);
        crate::log::write(&format!("reset done:\n{what}"));
        std::thread::sleep(Duration::from_millis(2500));
        let _ = std::fs::remove_file(crate::engine::settings::file_path());
        crate::log::delete();
        if let Some(dir) = crate::log::path().parent() {
            let _ = Command::new("explorer.exe").arg(dir).spawn();
        }
        std::process::exit(0);
    });
}

fn task_xml(exe: &str) -> String {
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n  <RegistrationInfo><Description>{app} starts with Windows</Description></RegistrationInfo>\n  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>\n  <Principals><Principal id=\"Author\"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>\n  <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>false</AllowHardTerminate><StartWhenAvailable>true</StartWhenAvailable><RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable><IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings><AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled><Hidden>false</Hidden><RunOnlyIfIdle>false</RunOnlyIfIdle><WakeToRun>false</WakeToRun><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>4</Priority></Settings>\n  <Actions Context=\"Author\"><Exec><Command>{exe}</Command></Exec></Actions>\n</Task>",
        app = crate::meta::APP_NAME
    )
}

/// SetAutostart: the logon task, registered from XML (a plain `schtasks /Create` stops the app on battery).
fn set_autostart(e: &Arc<Engine>, on: bool) {
    if e.hw.is_demo() {
        e.fire_toast("Autostart needs the administrator build", true);
        return;
    }
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let ok = if on {
        let tmp = std::env::temp_dir().join(format!("{}-task.xml", crate::meta::FILE_STEM));
        let mut bytes: Vec<u8> = vec![0xFF, 0xFE]; // UTF-16 LE with BOM, as the C# wrote it
        for u in task_xml(&exe).encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let _ = std::fs::write(&tmp, bytes);
        let rc = Command::new(crate::net::system32_tool("schtasks.exe", "schtasks")).args(["/Create", "/TN", crate::meta::APP_NAME, "/XML"]).arg(&tmp).arg("/F").creation_flags(CREATE_NO_WINDOW).output().map_or(false, |o| o.status.success());
        let _ = std::fs::remove_file(&tmp);
        rc
    } else {
        Command::new(crate::net::system32_tool("schtasks.exe", "schtasks")).args(["/Delete", "/TN", crate::meta::APP_NAME, "/F"]).creation_flags(CREATE_NO_WINDOW).output().map_or(false, |o| o.status.success())
    };
    crate::log::write(&format!("autostart {on} ok={ok}"));
    AUTOSTART.store((on && ok) as i32, Ordering::Relaxed);
    if on && ok {
        let mut s = e.sg();
        s.autostart_exe = exe;
        s.save();
    }
    e.fire_toast(if ok { if on { "Starts with Windows" } else { "Autostart removed" } } else { "schtasks failed" }, !ok);
}
