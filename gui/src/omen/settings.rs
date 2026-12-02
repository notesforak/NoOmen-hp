//! Omen Settings page (stage S13), part 1: the shared helpers (rows, switch, button groups, text field), the page frame and the
//! OMEN KEY + HOTKEYS section. Part 2 (settings_more.rs) has POWER, DISPLAY, DRIVER, APP and the footer links.
//! After Ohman's own Settings page (ohman-rs\src\ui\settings_page.rs + settings_page2.rs). Every write goes through
//! `host::run`, which runs the engine's own setter on the engine thread, and only while Omen is Active.
//! Rule kept: nothing here ever deletes the log or the state file (the kill switch is the only reset).

use super::host::{self, Snap, State};
use crate::Dashboard;
use crate::insights::{alpha, amber, blue, green};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::engine::settings::KeyAction;
use ohman_rs::hotkeys::{ALT, CTRL, Hotkey, HotkeyTable, SHIFT};
use ohman_rs::ui::theme;
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A switch you just flipped shows your value until the engine has caught up.
const FLIP_HOLD: Duration = Duration::from_millis(1500);

pub(super) enum Out {
    Diag(String),
    Report { text: String, path: String, url: String },
}

/// Results of the slow jobs (diagnostics, report), picked up by the page.
pub(super) static OUT: Mutex<Vec<Out>> = Mutex::new(Vec::new());

pub(super) struct Ui {
    pub hotkeys_open: bool,
    pub listening: Option<usize>,
    pub guard_off_at: Option<Instant>,
    pub gfx_ask: Option<i32>,
    /// DRIVER row question: 0 none, 1 restart Windows now?, 2 remove the driver?
    pub drv_ask: u8,
    pub cmd: String,
    pub cmd_on: bool,
    pub diag: Option<String>,
    pub report: Option<(String, String)>,
    pub busy_diag: bool,
    pub busy_report: bool,
    pub flips: Vec<(&'static str, bool, Instant)>,
}

static UI: Mutex<Ui> = Mutex::new(Ui {
    hotkeys_open: false,
    listening: None,
    guard_off_at: None,
    gfx_ask: None,
    drv_ask: 0,
    cmd: String::new(),
    cmd_on: false,
    diag: None,
    report: None,
    busy_diag: false,
    busy_report: false,
    flips: Vec::new(),
});

pub(super) fn ui() -> MutexGuard<'static, Ui> {
    UI.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn red() -> Hsla {
    hsla(0.0, 0.72, 0.6, 1.0)
}

// ---------------------------------------------------------------- helpers

fn flip_value(id: &'static str, real: bool) -> bool {
    let u = ui();
    match u.flips.iter().find(|f| f.0 == id) {
        Some(f) if f.2.elapsed() < FLIP_HOLD => f.1,
        _ => real,
    }
}

fn flip_set(id: &'static str, v: bool) {
    let mut u = ui();
    u.flips.retain(|f| f.0 != id);
    u.flips.push((id, v, Instant::now()));
}

pub(super) fn section(title: &'static str, cx: &Context<Dashboard>) -> Div {
    div()
        .v_flex()
        .gap_0()
        .child(div().pt_5().pb_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(cx.theme().muted_foreground).child(title))
}

/// One settings row: a line, the words on the left, the control on the right.
pub(super) fn row(title: &str, sub: Option<String>, right: impl IntoElement, cx: &Context<Dashboard>) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().child(title.to_string()))
                .when_some(sub, |d, s| d.child(div().text_xs().text_color(muted).whitespace_normal().child(s))),
        )
        .child(div().flex_shrink_0().child(right))
}

pub(super) fn switch(id: &'static str, real: bool, enabled: bool, accent: Hsla, cx: &Context<Dashboard>, on_change: impl Fn(bool) + 'static) -> impl IntoElement {
    let on = flip_value(id, real);
    div()
        .id(id)
        .relative()
        .w(px(40.))
        .h(px(22.))
        .flex_shrink_0()
        .rounded_full()
        .bg(if on { accent } else { alpha(cx.theme().muted_foreground, 0.35) })
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.5))
        .child(div().absolute().top(px(2.)).left(px(if on { 20.0 } else { 2.0 })).size(px(18.)).rounded_full().bg(white()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                if enabled {
                    flip_set(id, !on);
                    on_change(!on);
                    cx.notify();
                }
            }),
        )
}

/// A group of buttons, one selected.
pub(super) fn seg(
    prefix: &'static str,
    labels: Vec<String>,
    sel: Option<usize>,
    enabled: bool,
    cx: &Context<Dashboard>,
    on_pick: impl Fn(usize) + Clone + 'static,
) -> Div {
    let mut d = div().h_flex().gap_1().flex_wrap().justify_end();
    for (i, l) in labels.into_iter().enumerate() {
        let id = SharedString::from(format!("{prefix}-{i}"));
        let b = if sel == Some(i) { Button::new(id).primary() } else { Button::new(id).outline() };
        let f = on_pick.clone();
        d = d.child(b.label(l).disabled(!enabled).on_click(cx.listener(move |_, _, _, cx| {
            f(i);
            cx.notify();
        })));
    }
    d
}

/// A small button used as a link.
pub(super) fn link(id: &'static str, label: &str, enabled: bool, cx: &Context<Dashboard>, f: impl Fn() + 'static) -> impl IntoElement {
    Button::new(id).outline().small().label(label.to_string()).disabled(!enabled).on_click(cx.listener(move |_, _, _, cx| {
        f();
        cx.notify();
    }))
}

/// `- value +` for a number the engine clamps itself.
pub(super) fn stepper(prefix: &'static str, value: String, enabled: bool, cx: &Context<Dashboard>, on_step: impl Fn(i32) + Clone + 'static) -> Div {
    let a = on_step.clone();
    let b = on_step;
    div()
        .h_flex()
        .items_center()
        .gap_1()
        .child(Button::new(SharedString::from(format!("{prefix}-m"))).outline().small().label("\u{2212}").disabled(!enabled).on_click(cx.listener(move |_, _, _, cx| {
            a(-1);
            cx.notify();
        })))
        .child(div().min_w(px(52.)).text_center().font_weight(FontWeight::SEMIBOLD).child(value))
        .child(Button::new(SharedString::from(format!("{prefix}-p"))).outline().small().label("+").disabled(!enabled).on_click(cx.listener(move |_, _, _, cx| {
            b(1);
            cx.notify();
        })))
}

// ---------------------------------------------------------------- text field (the key command) and hotkey capture

thread_local! {
    static CMD_FOCUS: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
    static HK_FOCUS: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
}

fn focus_of(slot: &'static std::thread::LocalKey<RefCell<Option<FocusHandle>>>, cx: &App) -> FocusHandle {
    slot.with(|f| f.borrow_mut().get_or_insert_with(|| cx.focus_handle()).clone())
}

/// A plain one-line text box: typed characters, backspace, ctrl+V, enter or escape to leave. Every change goes to `on_change`.
fn text_field(id: &'static str, shown: String, placeholder: &'static str, enabled: bool, cx: &Context<Dashboard>) -> impl IntoElement {
    let handle = focus_of(&CMD_FOCUS, cx);
    let h2 = handle.clone();
    let active = ui().cmd_on;
    let muted = cx.theme().muted_foreground;
    let text = if active { format!("{shown}|") } else if shown.is_empty() { placeholder.to_string() } else { shown };
    div()
        .id(id)
        .track_focus(&handle)
        .w_full()
        .h(px(34.))
        .px_3()
        .flex()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(if active { blue() } else { cx.theme().border })
        .bg(hsla(0.0, 0.0, 0.0, 0.3))
        .text_color(if active || !text.is_empty() { cx.theme().foreground } else { muted })
        .overflow_hidden()
        .when(enabled, |d| d.cursor_text())
        .child(text)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, window, cx| {
                if enabled {
                    ui().cmd_on = true;
                    window.focus(&h2, cx);
                    cx.notify();
                }
            }),
        )
        .on_mouse_down_out(cx.listener(|_, _, _, cx| {
            let mut u = ui();
            if u.cmd_on {
                u.cmd_on = false;
                drop(u);
                cx.notify();
            }
        }))
        .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
            let k = &ev.keystroke;
            let ctrl = k.modifiers.control;
            let mut u = ui();
            if !u.cmd_on {
                return;
            }
            match k.key.as_str() {
                "backspace" => {
                    u.cmd.pop();
                }
                "enter" | "escape" => {
                    u.cmd_on = false;
                }
                "v" if ctrl => {
                    if let Some(p) = cx.read_from_clipboard().and_then(|i| i.text()) {
                        let clean: String = p.chars().filter(|c| !c.is_control()).collect();
                        u.cmd.push_str(&clean);
                    }
                }
                _ => {
                    if !ctrl {
                        if let Some(ch) = &k.key_char {
                            u.cmd.push_str(ch);
                        } else if k.key.chars().count() == 1 {
                            u.cmd.push_str(&k.key);
                        }
                    }
                }
            }
            let c = u.cmd.clone();
            drop(u);
            host::run(move |e| e.set_key_command(&c));
            cx.notify();
        }))
}

fn vk_of(key: &str) -> Option<u32> {
    let k = key.to_ascii_lowercase();
    if k.len() == 1 {
        let c = k.as_bytes()[0];
        if c.is_ascii_lowercase() {
            return Some((c - b'a') as u32 + 0x41);
        }
        if c.is_ascii_digit() {
            return Some(0x30 + (c - b'0') as u32);
        }
    }
    if let Some(n) = k.strip_prefix('f') {
        if let Ok(v) = n.parse::<u32>() {
            if (1..=12).contains(&v) {
                return Some(0x6F + v);
            }
        }
    }
    None
}

fn hotkeys_of(texts: &[Option<String>]) -> (Vec<Hotkey>, bool) {
    let d = HotkeyTable::defaults();
    let custom = texts.iter().any(|t| t.is_some());
    let v = (0..HotkeyTable::COUNT)
        .map(|i| match texts.get(i).cloned().flatten() {
            None => d[i],
            Some(t) if t.is_empty() => Hotkey::NONE,
            Some(t) => Hotkey::try_parse(&t).unwrap_or(d[i]),
        })
        .collect();
    (v, custom)
}

/// Re-register the global keys by the current settings (a no-op until the hotkey host exists, stage S14).
fn hk_apply() {
    if let Some(h) = ohman_rs::hotkey_host::global() {
        h.apply();
    }
}

fn set_hotkey(idx: usize, h: Hotkey) {
    host::run(move |e| {
        let texts = e.sg().hotkey_text.clone();
        let (cur, _) = hotkeys_of(&texts);
        {
            let mut s = e.sg();
            for j in 0..HotkeyTable::COUNT {
                if j != idx && !h.is_empty() && cur[j].same(&h) {
                    s.hotkey_text[j] = Some(String::new()); // taken from the action that had it
                }
            }
            s.hotkey_text[idx] = Some(if h.is_empty() { String::new() } else { h.parts().join("+") });
            s.save();
        }
        let on = e.sg().hotkeys;
        e.set_hotkeys(on); // saves again and tells the engine something changed
        hk_apply();
    });
}

fn reset_hotkeys() {
    host::run(move |e| {
        {
            let mut s = e.sg();
            for t in s.hotkey_text.iter_mut() {
                *t = None;
            }
            s.save();
        }
        let on = e.sg().hotkeys;
        e.set_hotkeys(on);
        hk_apply();
    });
}

fn hotkey_down(ev: &KeyDownEvent) {
    let idx = match ui().listening {
        Some(i) => i,
        None => return,
    };
    let k = &ev.keystroke;
    if k.key == "escape" {
        ui().listening = None;
        return;
    }
    if k.key == "backspace" {
        set_hotkey(idx, Hotkey::NONE);
        ui().listening = None;
        return;
    }
    if let Some(vk) = vk_of(&k.key) {
        let m = &k.modifiers;
        let mods = (if m.alt { ALT } else { 0 }) | (if m.control { CTRL } else { 0 }) | (if m.shift { SHIFT } else { 0 });
        let h = Hotkey::new(mods, vk);
        if h.valid() {
            set_hotkey(idx, h);
            ui().listening = None;
        } else {
            host::run(|e| e.fire_toast("Hold Ctrl, Alt, Shift or Win with it, or use an F-key", true));
        }
    }
}

// ---------------------------------------------------------------- the page

impl Dashboard {
    pub(crate) fn omen_settings(&self, snap: &Snap, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let enabled = snap.state == State::Active;
        let st = snap.status.clone().unwrap_or_default();
        let acc = match snap.mode_index {
            0 => green(),
            2 => hsla(15.0 / 360.0, 0.75, 0.52, 1.0),
            _ => blue(),
        };
        // results of the slow jobs
        {
            let msgs: Vec<Out> = std::mem::take(&mut *OUT.lock().unwrap_or_else(|e| e.into_inner()));
            let mut u = ui();
            for m in msgs {
                match m {
                    Out::Diag(d) => {
                        u.diag = Some(d);
                        u.busy_diag = false;
                    }
                    Out::Report { text, path, url } => {
                        u.diag = Some(text.clone());
                        u.report = Some((text, format!("{path}\n{url}")));
                        u.busy_report = false;
                    }
                }
            }
        }
        // the command box shows what the engine holds until you start typing
        {
            let mut u = ui();
            if !u.cmd_on && u.cmd != snap.set.key_command {
                u.cmd = snap.set.key_command.clone();
            }
        }
        let machine = if st.bios_ok { format!("board {}", st.board) } else { "firmware unavailable".to_string() };

        let note = (!enabled).then(|| {
            div()
                .w_full()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(amber())
                .bg(alpha(amber(), 0.12))
                .text_xs()
                .whitespace_normal()
                .child("Read-only: these are the values Omen has saved. Press Take control on the Home tab to change them.")
        });

        div()
            .v_flex()
            .w_full()
            .gap_0()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pb_2()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Settings"))
                    .child(div().text_sm().text_color(muted).child(machine)),
            )
            .when_some(note, |d, n| d.child(n))
            .child(self.settings_key(snap, enabled, acc, compact, cx))
            .child(self.settings_power(snap, enabled, acc, cx))
            .child(self.settings_display(snap, enabled, acc, cx))
            .child(self.settings_driver(snap, enabled, acc, cx))
            .child(self.settings_app(snap, enabled, acc, cx))
            .child(self.settings_footer(snap, acc, cx))
    }

    fn settings_key(&self, snap: &Snap, enabled: bool, acc: Hsla, _compact: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sv = &snap.set;
        let key = KeyAction::from_int(sv.key);
        let sel = theme::Choice::of_key(key);
        let names: Vec<String> = theme::KEY_NAMES.iter().map(|s| s.to_string()).collect();
        let (dot, status) = if sv.learning {
            (amber(), "press the OMEN key now\u{2026} (10 s)")
        } else if sv.key_id != 0 {
            (green(), "OMEN key learned")
        } else if sv.key_seen {
            (green(), "OMEN key auto-detected")
        } else {
            (amber(), "OMEN key not detected")
        };
        let learn_label = if sv.key_id != 0 || sv.key_seen { "Relearn" } else { "Learn" };

        let mut s = section("OMEN KEY", cx)
            .child(
                div().h_flex().items_center().justify_between().gap_3().flex_wrap().py_2().child(div().child("The OMEN key")).child(seg(
                    "omen-key",
                    names,
                    Some(sel),
                    enabled,
                    cx,
                    |i| {
                        host::run(move |e| e.set_key(theme::KEY_ACTIONS[i]));
                    },
                )),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .pb_2()
                    .child(div().h_flex().items_center().gap_2().child(div().size_2().rounded_full().bg(dot)).child(div().text_xs().text_color(muted).child(status)))
                    .child(link("omen-learn", learn_label, enabled, cx, || {
                        host::run(|e| {
                            e.learning.store(true, Ordering::SeqCst);
                            let e2 = e.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_secs(10));
                                e2.learning.store(false, Ordering::SeqCst);
                            });
                        });
                    })),
            );
        if key == KeyAction::Run {
            let shown = ui().cmd.clone();
            s = s.child(div().pb_2().child(text_field("omen-keycmd", shown, "Command line, e.g. steam://open/bigpicture", enabled, cx)));
        }
        s = s.child(row(
            "Take over the OMEN key",
            Some("Stops the vendor key handler and its logon task".to_string()),
            switch("sw-suppress", sv.suppress_ogh, enabled, acc, cx, |on| host::run(move |e| e.set_ogh_suppression(on))),
            cx,
        ));
        s.child(self.settings_hotkeys(snap, enabled, acc, cx))
    }

    fn settings_hotkeys(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sv = &snap.set;
        let (keys, custom) = hotkeys_of(&sv.hotkey_text);
        let omen = match KeyAction::from_int(sv.key) {
            KeyAction::Show => Some("Omen"),
            KeyAction::Cycle => Some("cycles"),
            KeyAction::MaxFan => Some("max fan"),
            KeyAction::Run => Some("runs a command"),
            _ => None,
        };
        let summary = HotkeyTable::summary(&keys, omen);
        let (open, listening) = {
            let u = ui();
            (u.hotkeys_open, u.listening)
        };
        if listening.is_some() {
            // S14: while a key capture runs the global keys step aside, so the keys being typed reach this window (the lease runs out by itself)
            if let Some(h) = ohman_rs::hotkey_host::global() {
                h.pause_for(1500);
            }
        }
        let head = row(
            "Hotkeys",
            if open { None } else { Some(summary) },
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .child(link("omen-hk-edit", if open { "Done" } else { "Edit" }, true, cx, move || {
                    let mut u = ui();
                    u.hotkeys_open = !u.hotkeys_open;
                    if !u.hotkeys_open {
                        u.listening = None;
                    }
                }))
                .child(switch("sw-hotkeys", sv.hotkeys, enabled, acc, cx, |on| {
                    host::run(move |e| {
                        e.set_hotkeys(on);
                        hk_apply(); // register or unregister the keys now, per the switch
                    });
                    ui().listening = None;
                })),
            cx,
        );
        let mut d = div().v_flex().child(head);
        if open {
            let handle = focus_of(&HK_FOCUS, cx);
            let h2 = handle.clone();
            let mut list = div()
                .id("omen-hk-list")
                .track_focus(&handle)
                .v_flex()
                .gap_1()
                .pb_2()
                .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                    hotkey_down(ev);
                    cx.notify();
                }));
            for i in 0..HotkeyTable::COUNT {
                let text = if listening == Some(i) {
                    "Press keys\u{2026}".to_string()
                } else if keys[i].is_empty() {
                    "none".to_string()
                } else {
                    keys[i].parts().join("+")
                };
                let on = listening == Some(i);
                let h3 = h2.clone();
                list = list.child(
                    div()
                        .id(("omen-hk", i))
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .h(px(30.))
                        .px_2()
                        .rounded_md()
                        .when(enabled, |d| d.cursor_pointer())
                        .child(div().child(HotkeyTable::NAMES[i]))
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .border_1()
                                .border_color(if on { acc } else { cx.theme().border })
                                .text_xs()
                                .text_color(if on { acc } else { muted })
                                .child(text),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, window, cx| {
                                if enabled {
                                    ui().listening = Some(i);
                                    window.focus(&h3, cx);
                                    cx.notify();
                                }
                            }),
                        ),
                );
            }
            list = list.child(div().text_xs().text_color(muted).child("Click a shortcut, then press the keys you want. Esc keeps the old one, Backspace removes it."));
            if custom {
                list = list.child(div().h_flex().justify_end().child(link("omen-hk-reset", "Reset all", enabled, cx, || {
                    ui().listening = None;
                    reset_hotkeys();
                })));
            }
            d = d.child(list);
        }
        d
    }
}

#[allow(dead_code)]
fn _unused(_: &Snap) {
    let _ = red();
}
