// SPDX-License-Identifier: GPL-3.0-or-later
// The Settings page (item 7c): Ui.xaml PageSettings + Ui.cs BuildSettings, BuildRefreshRates, BuildGraphicsModes, UpdateKeyStatus,
// the Settings half of Refresh. Only built with `--features gui`. Part 1 (this file): page frame, OMEN KEY, POWER, DISPLAY.
// Part 2 (settings_page2.rs, `include!`d at the end of this file, same module): DRIVER, APP, footer links, hotkey panel, guard
// sentence, confirm dialogs.
//
// PORT-NOTE (deviations, same behaviour as far as egui allows):
//  * immediate mode, no `syncing` flag: a switch shows what the user just set for 700 ms (`Flip`) so the engine's asynchronous write
//    cannot snap it back; after that it follows the settings again.
//  * the key-command field has no placeholder drawn inside it (a grey caption under it says it while empty), and it is saved 600 ms
//    after typing stops or on Enter, because egui gives the field no LostFocus event the way WPF did.
//  * the page scrolls inside a fixed 640 px page like the C#; the wheel moves with egui's own smooth scrolling, not the 54 px easing.
//  * the "known" test of the OMEN key line leaves out `P.Verified && KeyId != 0` (field name not checked yet): learned or seen only.

use crate::engine::settings::{GpuLevel, KeyAction};
use crate::engine::{Engine, GPU_MODE_NAMES};
use crate::lighting::Rgb;
use crate::ui::controls::{Seg, SegKind, ValueLink};
use crate::ui::controls_paint::{seg, tracked};
use crate::ui::skin::c32;
use crate::ui::theme;
use crate::ui::widgets;
use eframe::egui::{self, vec2, Align, Layout, Sense};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(700);
const CMD_DEBOUNCE: Duration = Duration::from_millis(600);
const LEARN_SECS: u64 = 10;
const POLL_MS: [i32; 3] = [500, 1000, 2000];
const HZ_REFRESH: Duration = Duration::from_secs(2);
const PAGE_BODY_H: f32 = 500.0; // the scrolling part: 640 page - 24 top - 20 bottom - header - footer bar

/// A switch value the user just set.
#[derive(Clone, Copy)]
pub(crate) struct Flip {
    v: bool,
    at: Instant,
}

/// A question the page asks before it acts (the C# MessageBox calls). Drawn by `confirm_window` in part 2.
#[derive(Clone, Debug)]
pub enum Confirm {
    /// Graphics mode switch: Yes = write and restart, No = write only, Cancel = nothing.
    Graphics(i32),
    GuardOff,
    Reset,
    /// After Reset said yes and the driver was put there by Ohman: also remove it?
    ResetDriver,
    RestartWindows,
}

pub struct SettingsPage {
    pub(crate) flips: HashMap<&'static str, Flip>,
    key_seg: Seg,
    gpu_seg: Seg,
    poll_seg: Seg,
    hz_seg: Option<Seg>,
    hz_rates: Vec<i32>,
    hz_now: i32,
    hz_at: Instant,
    gfx_seg: Option<Seg>,
    gfx_modes: Vec<i32>,
    key_cmd: String,
    cmd_at: Option<Instant>,
    learn_until: Option<Instant>,
    // ---- part 2 state
    pub(crate) confirm: Option<Confirm>,
    pub(crate) hotkeys_open: bool,
    pub(crate) listening: Option<usize>,
    pub(crate) guard_open: bool,
    pub(crate) chips: Option<GuardChips>,
    pub(crate) guard_at: Option<Instant>,
    pub(crate) diag: Option<String>,
    pub(crate) busy_label: HashMap<&'static str, Instant>,
}

/// The four values of the thermal guard sentence (C# chipCpu, chipChassis, chipFans, chipHold) and the ranges behind them.
pub struct GuardChips {
    pub cpu: ValueLink,
    pub chassis: ValueLink,
    pub fans: ValueLink,
    pub hold: ValueLink,
    pub cpu_lo: i32,
    pub chassis_lo: i32,
    pub levels: Vec<i32>,
    pub holds: Vec<i32>,
}

impl SettingsPage {
    pub fn new(engine: &Arc<Engine>) -> SettingsPage {
        let key_tips: [Option<&str>; 5] = [
            Some("Next mode"),
            Some("Open this window"),
            Some("Toggle max fan"),
            Some("Start a command of your choice"),
            None,
        ];
        let key_seg = Seg::new(&theme::KEY_NAMES, &key_tips, SegKind::Compact);
        let gpu_seg = Seg::new(
            &["Base", "Boost", "Max", "Auto"],
            &[
                Some("The GPU's standard power limit"),
                Some("Lets the GPU borrow power from the CPU when it needs it"),
                Some("A raised power limit as well as the borrowing"),
                Some("Base in Eco, Boost in Balanced, Max in Performance"),
            ],
            SegKind::Row,
        );
        let poll_seg = Seg::new(
            &["0.5s", "1s", "2s"],
            &[Some("Updates twice a second"), Some("Updates every second"), Some("The default")],
            SegKind::Row,
        );
        // BuildRefreshRates: only when the panel offers a choice
        let rates = crate::display::choices();
        let (hz_seg, hz_rates) = if rates.len() < 2 {
            (None, Vec::new())
        } else {
            let names: Vec<String> = rates.iter().enumerate().map(|(i, r)| if i == rates.len() - 1 { format!("{r} Hz") } else { r.to_string() }).collect();
            let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            let mut s = Seg::new(&refs, &[], SegKind::Row);
            s.mono = Some(11.5);
            (Some(s), rates)
        };
        // BuildGraphicsModes: Hybrid, Discrete (the MUX), iGPU only, if the firmware offers at least two
        let (gfx_seg, gfx_modes) = {
            let ok = engine.lock().bios_ok || engine.hw.is_demo();
            let mut modes = Vec::new();
            if ok {
                for m in [0, 1, 3] {
                    if engine.gpu_mode_offered(m) {
                        modes.push(m);
                    }
                }
            }
            if modes.len() < 2 {
                (None, Vec::new())
            } else {
                let names: Vec<&str> = modes.iter().map(|m| GPU_MODE_NAMES[*m as usize]).collect();
                (Some(Seg::new(&names, &[], SegKind::Row)), modes)
            }
        };
        SettingsPage {
            flips: HashMap::new(),
            key_seg,
            gpu_seg,
            poll_seg,
            hz_seg,
            hz_rates,
            hz_now: crate::display::current_hz(),
            hz_at: Instant::now(),
            gfx_seg,
            gfx_modes,
            key_cmd: engine.sg().key_command.clone(),
            cmd_at: None,
            learn_until: None,
            confirm: None,
            hotkeys_open: false,
            listening: None,
            guard_open: false,
            chips: None,
            guard_at: None,
            diag: None,
            busy_label: HashMap::new(),
        }
    }

    // ------------------------------------------------------------ row helpers
    /// The value a switch shows: what the user just set, else the setting.
    pub(crate) fn flip_value(&mut self, id: &'static str, real: bool) -> bool {
        match self.flips.get(id) {
            Some(f) if f.at.elapsed() < HOLD => f.v,
            _ => {
                self.flips.remove(id);
                real
            }
        }
    }

    /// One settings row: a 1 px line, 14 px above and below, the words on the left and the control on the right. `rw` = the width the
    /// control needs, so the words wrap before it.
    pub(crate) fn row_with(ui: &mut egui::Ui, title: &str, sub: Option<&str>, rw: f32, right: impl FnOnce(&mut egui::Ui)) {
        line2(ui);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - rw - 18.0).max(60.0));
                widgets::row(ui, title);
                if let Some(s) = sub {
                    widgets::row_sub(ui, s);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), right);
        });
        ui.add_space(14.0);
    }

    /// A row with a switch. Some(new) when the user flipped it.
    pub(crate) fn switch_row(&mut self, ui: &mut egui::Ui, id: &'static str, title: &str, sub: &str, real: bool, accent: Rgb) -> Option<bool> {
        let mut on = self.flip_value(id, real);
        let mut flipped = false;
        Self::row_with(ui, title, Some(sub), 44.0, |ui| {
            flipped = widgets::switch(ui, &mut on, false, accent);
        });
        if flipped {
            self.flips.insert(id, Flip { v: on, at: Instant::now() });
            Some(on)
        } else {
            None
        }
    }

    pub(crate) fn section(ui: &mut egui::Ui, text: &str, top: f32, bottom: f32) {
        ui.add_space(top);
        tracked(ui, text, 10.5, 1.6, theme::SECTION);
        ui.add_space(bottom);
    }

    // ------------------------------------------------------------ the page
    pub fn show(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let ctx = ui.ctx().clone();
        // header: "Settings" and the board
        let machine = if engine.hw.is_demo() {
            "simulated hardware".to_string()
        } else {
            let st = engine.lock();
            if st.bios_ok { format!("board {}", st.board) } else { "firmware unavailable".to_string() }
        };
        ui.horizontal(|ui| {
            widgets::title(ui, "Settings");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::mono(ui, &machine);
            });
        });
        ui.add_space(16.0);

        // timers: the learn window, the refresh rate read
        if let Some(t) = self.learn_until {
            if Instant::now() >= t {
                self.learn_until = None;
                engine.learning.store(false, Ordering::SeqCst);
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if self.hz_at.elapsed() >= HZ_REFRESH && self.hz_seg.is_some() {
            self.hz_at = Instant::now();
            self.hz_now = crate::display::current_hz();
        }

        egui::ScrollArea::vertical().max_height(PAGE_BODY_H).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 14.0);
            self.section_key(ui, engine, accent);
            self.section_power(ui, engine, accent);
            self.section_display(ui, engine, accent);
            self.section_driver(ui, engine, accent);
            self.section_app(ui, engine, accent);
            if let Some(d) = &self.diag {
                ui.add_space(14.0);
                widgets::mono(ui, d.trim_end());
            }
            ui.add_space(8.0);
        });
        self.footer(ui, engine, accent);
        self.confirm_window(&ctx, engine, accent);
    }

    // ------------------------------------------------------------ OMEN KEY
    fn section_key(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let (key, key_id, cmd_s, suppress, hotkeys) = {
            let s = engine.sg();
            (s.key, s.key_id, s.key_command.clone(), s.suppress_ogh, s.hotkeys)
        };
        Self::section(ui, "OMEN KEY", 0.0, 12.0);
        widgets::row(ui, "The OMEN key");
        ui.add_space(8.0);
        let want = theme::Choice::of_key(key);
        if self.key_seg.selected() != Some(want) {
            let first = self.key_seg.selected().is_none();
            self.key_seg.select(want, !first);
        }
        if let Some(i) = seg(ui, &mut self.key_seg, accent) {
            let a: KeyAction = theme::KEY_ACTIONS[i];
            let e = engine.clone();
            engine.post(move || e.set_key(a));
            self.cmd_at = None;
        }
        // UpdateKeyStatus: green when the key is known, amber when it has never been seen
        ui.add_space(8.0);
        let learning = engine.learning.load(Ordering::SeqCst);
        let learned = key_id != 0;
        let seen = engine.last_event_id.load(Ordering::Relaxed) != 0;
        let known = learned || seen;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
            let (dot, text) = if learning {
                (theme::WARN, "press the OMEN key now… (10 s)")
            } else if learned {
                (theme::OK, "OMEN key learned")
            } else if known {
                (theme::OK, "OMEN key auto-detected")
            } else {
                (theme::WARN, "OMEN key not detected")
            };
            ui.painter().circle_filled(r.center(), 3.0, c32(dot));
            ui.add_space(8.0);
            widgets::cap(ui, text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let t = if known { "Relearn" } else { "Learn" };
                if widgets::link(ui, t, accent).on_hover_text("Click, then press the key you want to bind").clicked() {
                    engine.learning.store(true, Ordering::SeqCst);
                    self.learn_until = Some(Instant::now() + Duration::from_secs(LEARN_SECS));
                }
            });
        });
        // the command line, only for "Run"
        if key == KeyAction::Run {
            ui.add_space(10.0);
            if self.cmd_at.is_none() && self.key_cmd != cmd_s {
                self.key_cmd = cmd_s.clone();
            }
            let w = ui.available_width();
            if widgets::field_tip(ui, &mut self.key_cmd, w, Some("Command line the OMEN key starts, e.g. a game launcher or a script")) {
                self.cmd_at = Some(Instant::now());
            }
            if self.key_cmd.is_empty() {
                widgets::cap(ui, "Command line, e.g. steam://open/bigpicture");
            }
            if let Some(t) = self.cmd_at {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter || t.elapsed() >= CMD_DEBOUNCE {
                    self.cmd_at = None;
                    let c = self.key_cmd.clone();
                    let e = engine.clone();
                    engine.post(move || e.set_key_command(&c));
                } else {
                    ui.ctx().request_repaint_after(Duration::from_millis(120));
                }
            }
        }
        ui.add_space(12.0);
        if let Some(on) = self.switch_row(ui, "suppress", "Take over the OMEN key", "Stops the vendor key handler and its logon task", suppress, accent) {
            let e = engine.clone();
            engine.post(move || e.set_ogh_suppression(on));
        }
        self.hotkeys_row(ui, engine, hotkeys, accent);
    }

    // ------------------------------------------------------------ POWER
    fn section_power(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let (eco_batt, sync_pow, guard) = {
            let s = engine.sg();
            (s.eco_on_battery, s.sync_win_power, s.guard)
        };
        let (has_gpu, auto, lvl) = {
            let has = engine.lock().p.has_gpu_power;
            let s = engine.sg();
            let c = s.cur();
            (has, c.gpu_auto, c.gpu)
        };
        Self::section(ui, "POWER", 26.0, 6.0);
        if has_gpu {
            let g: GpuLevel = engine.effective_gpu();
            let sub = if auto {
                "Follows the mode"
            } else if g == GpuLevel::Max {
                "Custom TGP + PPAB"
            } else if g == GpuLevel::Boost {
                "PPAB"
            } else {
                "Base TGP"
            };
            let want = if auto { 3 } else { g as usize };
            if self.gpu_seg.selected() != Some(want) {
                let first = self.gpu_seg.selected().is_none();
                self.gpu_seg.select(want, !first);
            }
            let mut picked = None;
            Self::row_with(ui, "GPU power", Some(sub), 190.0, |ui| {
                picked = seg(ui, &mut self.gpu_seg, accent);
            });
            if let Some(i) = picked {
                let e = engine.clone();
                if i == 3 {
                    engine.post(move || e.set_gpu(lvl, true, false));
                } else {
                    let g = GpuLevel::from_int(i as i32);
                    engine.post(move || e.set_gpu(g, false, false));
                }
            }
        }
        if let Some(on) = self.switch_row(ui, "eco_batt", "Eco on battery", "Restores your mode when plugged in", eco_batt, accent) {
            let e = engine.clone();
            engine.post(move || e.set_eco_on_battery(on));
        }
        if let Some(on) = self.switch_row(ui, "sync_pow", "Sync Windows power mode", "Efficiency · Balanced · Best performance", sync_pow, accent) {
            let e = engine.clone();
            engine.post(move || e.set_sync_win_power(on));
        }
        self.guard_row(ui, engine, guard, accent);
    }

    // ------------------------------------------------------------ DISPLAY
    fn section_display(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let low_hz = engine.sg().low_hz_on_battery;
        let (gfx_now, gfx_pending) = {
            let st = engine.lock();
            (st.gpu_mode, st.gpu_mode_pending)
        };
        if self.gfx_seg.is_none() && self.hz_seg.is_none() {
            return;
        }
        Self::section(ui, "DISPLAY", 26.0, 6.0);
        if let Some(gs) = self.gfx_seg.as_mut() {
            let shown = if gfx_pending >= 0 { gfx_pending } else { gfx_now };
            if let Some(i) = self.gfx_modes.iter().position(|m| *m == shown) {
                if gs.selected() != Some(i) {
                    let first = gs.selected().is_none();
                    gs.select(i, !first);
                }
            }
            let sub = if gfx_pending >= 0 && gfx_pending != gfx_now {
                format!("{} after the next restart", GPU_MODE_NAMES[gfx_pending as usize])
            } else {
                "Takes effect after a restart".to_string()
            };
            let mut picked = None;
            Self::row_with(ui, "Graphics", Some(&sub), 200.0, |ui| {
                picked = seg(ui, gs, accent);
            });
            if let Some(i) = picked {
                let m = self.gfx_modes[i];
                if m != shown {
                    self.confirm = Some(Confirm::Graphics(m)); // SwitchGraphics asks first
                }
                // the pill goes back to the setting next frame unless the answer is yes
                if let Some(back) = self.gfx_modes.iter().position(|x| *x == shown) {
                    gs.select(back, true);
                }
            }
        }
        if self.hz_seg.is_some() {
            let hz_now = self.hz_now;
            let idx = self.hz_rates.iter().position(|r| *r == hz_now);
            let mut picked = None;
            if let Some(hs) = self.hz_seg.as_mut() {
                if let Some(i) = idx {
                    if hs.selected() != Some(i) {
                        let first = hs.selected().is_none();
                        hs.select(i, !first);
                    }
                }
                Self::row_with(ui, "Refresh rate", Some("Built-in display"), 150.0, |ui| {
                    picked = seg(ui, hs, accent);
                });
            }
            if let Some(i) = picked {
                let h = self.hz_rates[i];
                self.hz_now = h; // shown at once; the read above confirms it
                self.hz_at = Instant::now();
                let e = engine.clone();
                engine.post(move || e.set_refresh_rate(h));
            }
            if let Some(on) = self.switch_row(ui, "low_hz", "Lowest refresh rate on battery", "Back to your choice when plugged in", low_hz, accent) {
                let e = engine.clone();
                engine.post(move || e.set_low_hz_on_battery(on));
            }
        }
    }

    // ------------------------------------------------------------ what part 2 needs from here
    pub(crate) fn poll_seg_mut(&mut self) -> &mut Seg {
        &mut self.poll_seg
    }
    pub(crate) fn poll_ms_values() -> [i32; 3] {
        POLL_MS
    }
}

/// A 1 px Line2 divider across the available width.
pub(crate) fn line2(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, c32(widgets::LINE2));
}

include!("settings_page2.rs");
