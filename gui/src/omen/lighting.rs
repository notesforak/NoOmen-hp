//! Omen Lighting page (stage S9), made after Ohman's own Keyboard page (ohman-rs\src\ui\keyboard_page.rs): the full-width mode
//! switch (Off / Static / Breathe / Cycle / Wave / Windows), the Select row (Key / Row / Zone / All), the drawn keyboard map
//! (keymap.rs), the colour block (colour chip + typed hex box + hue strip + shade strip), and the speed and brightness sliders.
//!
//! Everything goes through the engine's own calls via host.rs (set_light, set_light_color, set_light_level, set_light_speed).
//! Only works while Omen is Active. Values you set stay on screen for a moment and are sent after a short debounce
//! (colour 120 ms, sliders 200 ms), like Ohman's page does. The effect modes repaint the map from the engine's own frames.

use super::host::{self, Snap, State};
use super::keymap::{self, gcol, white};
use crate::Dashboard;
use crate::insights::{alpha, blue};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::ui::theme::{Choice, LIGHT_NAMES, hsl};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A value you just set stays on screen this long, until the engine has caught up.
const HOLD: Duration = Duration::from_millis(1500);
const SLIDER_GAP: Duration = Duration::from_millis(200);
const FX_NAMES: [&str; 4] = ["static", "breathe", "cycle", "wave"];
/// Brightness steps (5..100) and speed steps (1..5), the same ranges as Ohman's sliders.
static LEVELS: [i32; 20] = [5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100];
static SPEEDS: [i32; 5] = [1, 2, 3, 4, 5];
const HUE_CELLS: usize = 36;
const SHADE_CELLS: usize = 30;

fn recent(t: Option<Instant>) -> bool {
    t.is_some_and(|t| t.elapsed() < HOLD)
}

/// A slider value you just set.
struct Slide {
    v: Option<i32>,
    at: Option<Instant>,
    sent: Option<Instant>,
    pending: bool,
}

impl Slide {
    const fn new() -> Slide {
        Slide { v: None, at: None, sent: None, pending: false }
    }
    fn set(&mut self, v: i32) {
        self.v = Some(v);
        self.at = Some(Instant::now());
        self.pending = true;
    }
    fn get(&self, real: i32) -> i32 {
        match self.v {
            Some(v) if self.pending || recent(self.at) => v,
            _ => real,
        }
    }
    fn due(&mut self, force: bool) -> Option<i32> {
        if self.pending && (force || self.sent.is_none_or(|t| t.elapsed() >= SLIDER_GAP)) {
            self.pending = false;
            self.sent = Some(Instant::now());
            self.v
        } else {
            None
        }
    }
}

struct Ls {
    level: Slide,
    speed: Slide,
    /// The mode you just clicked (index into LIGHT_NAMES).
    choice: Option<(usize, Instant)>,
}

static LS: Mutex<Ls> = Mutex::new(Ls { level: Slide::new(), speed: Slide::new(), choice: None });

fn ls() -> MutexGuard<'static, Ls> {
    LS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy)]
enum LBar {
    Level,
    Speed,
}

fn apply_bar(bar: LBar, v: i32) {
    match bar {
        LBar::Level => ls().level.set(v),
        LBar::Speed => ls().speed.set(v),
    }
}

/// Sends what you changed to the engine thread: colour at most every 120 ms, sliders every 200 ms, or at once with `force`.
fn flush(force: bool) {
    if let Some((zones, c)) = keymap::due_color(force) {
        host::set_light_color(zones, c);
    }
    let (lvl, spd) = {
        let mut l = ls();
        (l.level.due(force), l.speed.due(force))
    };
    if let Some(v) = lvl {
        host::set_light_level(v);
    }
    if let Some(v) = spd {
        host::set_light_speed(v);
    }
}

/// A colour was picked on a strip (hue = the hue the shade strip should keep working on).
fn set_color(c: [u8; 3], hue: Option<f64>) {
    keymap::km().paint(c, hue);
}

// ---------------------------------------------------------------- small controls

fn card(cx: &Context<Dashboard>) -> Div {
    div()
        .v_flex()
        .w_full()
        .gap_4()
        .p_5()
        .rounded_xl()
        .border_1()
        .border_color(cx.theme().border)
        .bg(alpha(cx.theme().muted, 0.3))
}

/// One item of the segmented switch: blue when selected, dimmed when this keyboard cannot do it.
fn pill(label: &'static str, on: bool, dim: bool, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .h_flex()
        .justify_center()
        .items_center()
        .px_3()
        .py_2()
        .rounded_lg()
        .cursor_pointer()
        .flex_1()
        .bg(if on { blue() } else { alpha(blue(), 0.0) })
        .text_color(if on {
            white()
        } else if dim {
            alpha(muted, 0.4)
        } else {
            muted
        })
        .when(on, |this| this.font_weight(FontWeight::SEMIBOLD))
        .child(label)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                if !dim {
                    act();
                }
                cx.notify();
            }),
        )
}

/// One cell of a colour strip. Press or drag across the strip to pick.
fn cell(color: Hsla, on: bool, cx: &Context<Dashboard>, act: impl Fn() + Clone + 'static) -> Div {
    let a1 = act.clone();
    let a2 = act;
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .cursor_pointer()
        .bg(color)
        .when(on, |this| this.border_2().border_color(white()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                a1();
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
            if ev.pressed_button == Some(MouseButton::Left) {
                a2();
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                flush(true);
                cx.notify();
            }),
        )
}

/// A slider: a thin track, the blue part up to the value, and a round thumb. Press or drag anywhere on it.
fn slider(bar: LBar, vals: &'static [i32], cur: i32, cx: &Context<Dashboard>) -> Div {
    let n = vals.len();
    let pos = vals.iter().position(|v| *v >= cur).unwrap_or(n.saturating_sub(1));
    let frac = if n > 1 { pos as f32 / (n - 1) as f32 } else { 0.0 };
    let track = cx.theme().muted_foreground;
    let hits = vals.iter().map(move |&v| {
        div()
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| {
                    apply_bar(bar, v);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    apply_bar(bar, v);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| {
                    flush(true);
                    cx.notify();
                }),
            )
    });
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(24.))
        .mx_2()
        .child(div().absolute().top(px(10.)).left_0().right_0().h(px(4.)).rounded_full().bg(alpha(track, 0.25)))
        .child(
            div().absolute().top_0().left_0().right_0().h(px(24.)).h_flex().child(
                div()
                    .relative()
                    .w(relative(frac))
                    .h(px(24.))
                    .child(div().absolute().top(px(10.)).left_0().right_0().h(px(4.)).rounded_full().bg(blue()))
                    .child(div().absolute().top(px(3.)).right(px(-9.)).w(px(18.)).h(px(18.)).rounded_full().bg(blue())),
            ),
        )
        .child(div().absolute().top_0().left_0().right_0().h(px(24.)).h_flex().children(hits))
}

/// "Name  [slider]  value".
fn slider_row(name: &'static str, value: String, bar: LBar, vals: &'static [i32], cur: i32, cx: &Context<Dashboard>) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_4()
        .child(div().w(px(96.)).flex_shrink_0().child(name))
        .child(slider(bar, vals, cur, cx))
        .child(div().w(px(70.)).flex_shrink_0().text_right().text_color(cx.theme().muted_foreground).child(value))
}

// ---------------------------------------------------------------- the page

impl Dashboard {
    pub(crate) fn omen_lighting(&self, snap: &Snap, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        if snap.state != State::Active {
            return card(cx)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Keyboard lighting"))
                .child(
                    div()
                        .text_color(muted)
                        .whitespace_normal()
                        .child("Lighting needs Omen to be in control. Go to Home and press Take control first."),
                )
                .into_any_element();
        }
        if !snap.light_present {
            return card(cx)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Keyboard lighting"))
                .child(div().text_color(muted).whitespace_normal().child("No keyboard lighting was found on this machine."))
                .into_any_element();
        }
        flush(false);

        let untouched = snap.light_untouched;
        let inert = snap.light_inert;
        let zones = snap.light_zones;

        // what the settings say, or the mode you just clicked
        let mut real_m = snap.light_mode;
        if inert {
            real_m = if snap.light_mode == 2 { 2 } else { 0 };
        }
        let real_fx = snap.light_effect.clamp(0, 3);
        let real_sel = if untouched { None } else { Some(Choice::of_light(real_m, real_fx)) };
        let sel = {
            let l = ls();
            match l.choice {
                Some((c, t)) if t.elapsed() < HOLD => Some(c),
                _ => real_sel,
            }
        };
        let (m, fx) = match sel {
            Some(i) => (Choice::light_mode(i), Choice::light_effect(i)),
            None => (-1, 0),
        };
        let lit = m == 1;
        let pick = lit && (fx == 0 || fx == 1);
        let effect = lit && fx != 0;
        let level_inline = pick && !effect;
        let level_v = ls().level.get(snap.light_level.max(5));
        let speed_v = ls().speed.get(snap.light_speed.clamp(1, 5));

        // the key map's state for this frame (layout, colours, effect frame, flags)
        keymap::sync(snap, pick, effect, m <= 0, m == 2, level_v);

        // ---- header: the title and the status
        let status = if untouched {
            "per-key \u{b7} keyboard's own lighting".to_string()
        } else if inert && m != 2 {
            "per-key \u{b7} no interface we can drive".to_string()
        } else if m == 2 {
            "windows lighting".to_string()
        } else if m == 0 {
            "backlight off".to_string()
        } else if fx >= 2 {
            format!("{} \u{b7} {} \u{b7} own colours", snap.light_desc, FX_NAMES[fx as usize])
        } else {
            format!("{} \u{b7} {}", snap.light_desc, FX_NAMES[fx as usize])
        };
        let header = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Keyboard"))
            .child(div().text_color(muted).whitespace_normal().child(status));

        // ---- the mode switch: full width, blue when selected
        let mut seg = div()
            .h_flex()
            .gap_1()
            .p_1()
            .rounded_xl()
            .w_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.35))
            .when(compact, |this| this.flex_wrap());
        for i in 0..LIGHT_NAMES.len() {
            // a keyboard Ohman cannot drive offers Off and Windows only; Windows cannot drive a Primax keyboard
            let dim = (inert && (1..=4).contains(&i)) || (snap.light_mcu && i == 5);
            seg = seg.child(pill(LIGHT_NAMES[i], sel == Some(i), dim, cx, move || {
                {
                    let mut l = ls();
                    l.choice = Some((i, Instant::now()));
                }
                host::set_light(Choice::light_mode(i), Choice::light_effect(i));
            }));
        }

        // ---- the body
        let mut body = card(cx);
        if pick {
            body = body.child(keymap::select_row(zones, snap.light_per_key, cx));
        }
        if snap.light_keys.is_some() {
            body = body.child(keymap::keymap(cx));
        }
        if pick {
            // the colour block: chip + hex box (+ brightness) on the left, hue and shade strips on the right
            let (one, cur, hue_now) = {
                let k = keymap::km();
                let colors = k.colours();
                (k.one_colour(&colors), k.cur, k.hue)
            };
            keymap::hex_sync(one);
            let shown = if one { Some(cur) } else { None };
            let mut hue_row = div().h_flex().w_full().h(px(30.)).rounded_md().overflow_hidden();
            for i in 0..HUE_CELLS {
                let h = i as f64 * (360.0 / HUE_CELLS as f64);
                let c = hsl(h, 1.0, 0.5);
                let on = one && (hue_now - h).abs() < 360.0 / HUE_CELLS as f64 / 2.0;
                hue_row = hue_row.child(cell(gcol([c.r, c.g, c.b]), on, cx, move || {
                    let c = hsl(h, 1.0, 0.5);
                    set_color([c.r, c.g, c.b], Some(h));
                }));
            }
            let mut shade_row = div().h_flex().w_full().h(px(30.)).rounded_md().overflow_hidden();
            let shade_h = if one { hue_now } else { 210.0 };
            for i in 0..SHADE_CELLS {
                let light = 0.18 + 0.77 * i as f64 / (SHADE_CELLS - 1) as f64;
                let c = hsl(shade_h, 1.0, light);
                shade_row = shade_row.child(cell(gcol([c.r, c.g, c.b]), false, cx, move || {
                    let c = hsl(shade_h, 1.0, light);
                    set_color([c.r, c.g, c.b], Some(shade_h));
                }));
            }
            let mut left = div().v_flex().gap_2().flex_shrink_0().child(keymap::hex_box(shown, cx));
            if level_inline {
                left = left.child(
                    div()
                        .h_flex()
                        .items_center()
                        .w(px(176.))
                        .child(slider(LBar::Level, &LEVELS, level_v, cx))
                        .child(div().w(px(44.)).flex_shrink_0().text_right().text_color(muted).child(format!("{level_v}%"))),
                );
            }
            let strips = div().v_flex().flex_1().min_w_0().gap_2().child(hue_row).child(shade_row);
            body = body.child(
                div()
                    .flex()
                    .gap_4()
                    .w_full()
                    .when(compact, |this| this.flex_col())
                    .when(!compact, |this| this.flex_row().items_center())
                    .child(left)
                    .child(strips),
            );
        }
        if effect {
            body = body
                .child(slider_row("Speed", format!("{speed_v}"), LBar::Speed, &SPEEDS, speed_v, cx))
                .child(slider_row("Brightness", format!("{level_v}%"), LBar::Level, &LEVELS, level_v, cx));
        }
        if !lit {
            let text = if untouched {
                "The keyboard is showing its own lighting; Omen has not written to it. Pick a mode to light it from here."
            } else if inert && m != 2 {
                "Omen cannot light this keyboard. HP's firmware answers for per-key boards but does nothing, and no lighting interface Omen can drive was found."
            } else if m == 0 {
                "The backlight is off. Pick a mode to turn it back on, or press the keyboard backlight key."
            } else {
                "Windows Dynamic Lighting has the keyboard. Its colours and effects come from Windows settings."
            };
            body = body.child(div().text_color(muted).whitespace_normal().child(text));
            if m == 2 {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(blue())
                        .cursor_pointer()
                        .child("Open Windows lighting settings")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                use std::os::windows::process::CommandExt;
                                let _ = std::process::Command::new("cmd")
                                    .args(["/C", "start", "", "ms-settings:personalization-lighting"])
                                    .creation_flags(0x0800_0000)
                                    .spawn();
                                cx.notify();
                            }),
                        ),
                );
            }
        }

        div().v_flex().w_full().gap_4().child(header).child(seg).child(body).into_any_element()
    }
}
