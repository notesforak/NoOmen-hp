//! Omen Fans page (stage S8), made to look and work like Ohman's own Fans page
//! (docs\fans.png in the Ohman folder): a full-width blue mode switch, a graph
//! with seven draggable points joined by a line, grid, live dashed line with a
//! "57° -> 61%" tag, switches, sliders and a footer with blue links.
//!
//! Everything goes through the engine's own calls via host.rs. The engine keeps
//! its safety rules: levels 1..17 are never written, the thermal guard and the
//! keep-alive keep running. The drag rules are Ohman's own (`CurveModel`).
//! Only works while Omen is Active.
//!
//! Dragging works without any pixel maths: every point has a column of thin
//! invisible bands, one per fan level, and the band under the pointer is the
//! level. While you drag, the page shows its own copy of the values (the engine
//! thread answers a moment later) and sends them at most every 250 ms, plus once
//! when you let go. Sliders work the same way.

use super::host::{self, Snap, State};
use crate::Dashboard;
use crate::insights::{alpha, amber, blue};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::engine::CURVE_TEMPS;
use ohman_rs::ui::curve::CurveModel;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Height in px of the plotting area. Ohman's own graph is about 2:1 (400 x 196 px in its small window); in this wide
/// page 300 px keeps the look close to that instead of a flat strip.
const PLOT_H: f32 = 300.0;
/// Width in px of the left column with the labels.
const AXIS_W: f32 = 40.0;
/// Room above the plot for the live tag, and to the right for the last point.
const PAD_TOP: f32 = 32.0;
const PAD_R: f32 = 14.0;
/// Thin columns per segment of the line; together they draw it.
const SUB: usize = 24;
/// A value you just set stays on screen this long, until the engine has caught up.
const HOLD: Duration = Duration::from_millis(1500);
/// While dragging, at most one write to the engine thread per this long.
const SEND_GAP: Duration = Duration::from_millis(250);
/// Stop-after choices of Max fan, in minutes (0 = never).
const STOP_AFTER: [i32; 4] = [15, 30, 60, 0];
const STOP_NAMES: [&str; 4] = ["15m", "30m", "60m", "Never"];
const MODE_NAMES: [&str; 4] = ["Auto", "Max", "Curve", "Manual"];

// ---------------------------------------------------------------- what the page is holding while you touch it

fn recent(t: Option<Instant>) -> bool {
    t.is_some_and(|t| t.elapsed() < HOLD)
}

/// A value you just set: shown instead of the engine's until the engine has caught up; sent after a short debounce.
struct Held {
    v: Option<i32>,
    at: Option<Instant>,
    sent: Option<Instant>,
    pending: bool,
}

impl Held {
    const fn new() -> Held {
        Held { v: None, at: None, sent: None, pending: false }
    }
    /// Changed; goes out on the next `due`.
    fn set(&mut self, v: i32) {
        self.v = Some(v);
        self.at = Some(Instant::now());
        self.pending = true;
    }
    /// Changed and sent at once by the caller.
    fn set_sent(&mut self, v: i32) {
        self.v = Some(v);
        self.at = Some(Instant::now());
        self.pending = false;
    }
    fn get(&self, real: i32) -> i32 {
        match self.v {
            Some(v) if self.pending || recent(self.at) => v,
            _ => real,
        }
    }
    fn due(&mut self, force: bool) -> Option<i32> {
        if self.pending && (force || self.sent.is_none_or(|t| t.elapsed() >= SEND_GAP)) {
            self.pending = false;
            self.sent = Some(Instant::now());
            self.v
        } else {
            None
        }
    }
}

struct Ed {
    /// Curve levels as you dragged them, and which fan's curve they are (false CPU / linked, true GPU).
    levels: Option<[i32; 7]>,
    lv_gpu: bool,
    lv_at: Option<Instant>,
    lv_sent: Option<Instant>,
    lv_pending: bool,
    /// The point being dragged.
    drag: Option<usize>,
    /// The CPU / GPU switch above the graph (only when the curves are not linked).
    gpu: bool,
    /// Manual levels as you set them.
    man: Option<[i32; 2]>,
    man_at: Option<Instant>,
    man_sent: Option<Instant>,
    man_pending: bool,
    /// Manual: move both fans together.
    man_linked: bool,
    floor: Held,
    ramp: Held,
    gain: Held,
    linked_h: Held,
    eco_h: Held,
    mcool_h: Held,
    mstop_h: Held,
    /// The mode you just clicked.
    choice: Option<(i32, Instant)>,
}

impl Ed {
    const fn new() -> Ed {
        Ed {
            levels: None,
            lv_gpu: false,
            lv_at: None,
            lv_sent: None,
            lv_pending: false,
            drag: None,
            gpu: false,
            man: None,
            man_at: None,
            man_sent: None,
            man_pending: false,
            man_linked: true,
            floor: Held::new(),
            ramp: Held::new(),
            gain: Held::new(),
            linked_h: Held::new(),
            eco_h: Held::new(),
            mcool_h: Held::new(),
            mstop_h: Held::new(),
            choice: None,
        }
    }
}

static ED: Mutex<Ed> = Mutex::new(Ed::new());

/// The last 8 CPU readings, one per 2 s, behind Ohman's "CPU \u{b7} rising / falling / steady" caption on the Max block.
static TRAIL: Mutex<(Vec<f64>, Option<Instant>)> = Mutex::new((Vec::new(), None));

fn trend(cpu_t: f64) -> &'static str {
    let mut t = TRAIL.lock().unwrap_or_else(|e| e.into_inner());
    if !cpu_t.is_nan() && t.1.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
        t.1 = Some(Instant::now());
        t.0.push(cpu_t);
        if t.0.len() > 8 {
            t.0.remove(0);
        }
    }
    if t.0.len() < 4 {
        return "steady";
    }
    let half = t.0.len() / 2;
    let a: f64 = t.0[..half].iter().sum::<f64>() / half as f64;
    let b: f64 = t.0[half..].iter().sum::<f64>() / (t.0.len() - half) as f64;
    let d = b - a;
    if d > 0.8 {
        "rising"
    } else if d < -0.8 {
        "falling"
    } else {
        "steady"
    }
}

fn ed() -> MutexGuard<'static, Ed> {
    ED.lock().unwrap_or_else(|e| e.into_inner())
}

fn arr7(v: &[i32]) -> Option<[i32; 7]> {
    if v.len() == 7 { Some([v[0], v[1], v[2], v[3], v[4], v[5], v[6]]) } else { None }
}

fn choice_now(snap: &Snap) -> usize {
    let e = ed();
    match e.choice {
        Some((c, t)) if t.elapsed() < HOLD => c.clamp(0, 3) as usize,
        _ => snap.fan_choice.clamp(0, 3) as usize,
    }
}

fn linked_now(snap: &Snap) -> bool {
    ed().linked_h.get(snap.curve_linked as i32) != 0
}

/// True while the graph shows the GPU fan's own curve.
fn gpu_view(snap: &Snap) -> bool {
    ed().gpu && !linked_now(snap)
}

fn curve_now(snap: &Snap) -> Option<[i32; 7]> {
    let gpu = gpu_view(snap);
    {
        let e = ed();
        if let Some(l) = e.levels {
            if e.lv_gpu == gpu && (e.lv_pending || e.drag.is_some() || recent(e.lv_at)) {
                return Some(l);
            }
        }
    }
    if gpu { arr7(&snap.gpu_curve).or_else(|| arr7(&snap.curve)) } else { arr7(&snap.curve) }
}

fn man_now(snap: &Snap) -> [i32; 2] {
    {
        let e = ed();
        if let Some(m) = e.man {
            if e.man_pending || recent(e.man_at) {
                return m;
            }
        }
    }
    [snap.fan_manual, snap.fan_manual2]
}

/// A point went to `lvl`. The rules are Ohman's own (ui/curve.rs `CurveModel::drag_to`): levels 1..floor-1 become the floor,
/// the curve never falls as it gets hotter (the neighbours follow), and shift moves the whole curve.
fn edit_point(i: usize, lvl: i32, top: i32, shift: bool) {
    let snap = host::snapshot();
    let gpu = gpu_view(&snap);
    let Some(v) = curve_now(&snap) else { return };
    let floor = snap.status.as_ref().map_or(18, |s| s.floor).max(1);
    let mut m = CurveModel { levels: v, floor, ceiling: top.max(1), ..CurveModel::default() };
    m.drag = Some(i);
    if !m.drag_to(m.y(lvl as f64), shift) {
        return;
    }
    let mut e = ed();
    e.levels = Some(m.levels);
    e.lv_gpu = gpu;
    e.lv_at = Some(Instant::now());
    e.lv_pending = true;
}

/// Manual level of one fan (or both when they move together). 18 or more.
fn set_man(fan: usize, lvl: i32, top: i32) {
    let l = lvl.clamp(18, top.max(18));
    let linked = ed().man_linked;
    let mut m = man_now(&host::snapshot());
    if linked {
        m = [l, l];
    } else {
        m[fan.min(1)] = l;
    }
    let mut e = ed();
    e.man = Some(m);
    e.man_at = Some(Instant::now());
    e.man_pending = true;
}

#[derive(Clone, Copy)]
enum Bar {
    Man(usize),
    Floor,
    Ramp,
    /// The Home page's power gain slider (steps of 5 W, like Ohman's).
    Gain,
}

fn apply_bar(bar: Bar, v: i32, top: i32) {
    match bar {
        Bar::Man(f) => set_man(f, v, top),
        Bar::Floor => ed().floor.set(v),
        Bar::Ramp => ed().ramp.set(v),
        Bar::Gain => ed().gain.set(((v as f32 / 5.0).round() as i32 * 5).clamp(0, top.max(0))),
    }
}

/// Home's power gain: "Power gain  [slider]  +N W", 0 to `gmax` in steps of 5 W. Sends like the Fans sliders (at most every 250 ms, and on release).
pub(super) fn gain_slider(gain: i32, gmax: i32, cx: &Context<Dashboard>) -> Div {
    flush(false);
    let now = ed().gain.get(gain).clamp(0, gmax.max(0));
    slider_row("Power gain", format!("+{now} W"), Bar::Gain, 0, gmax.max(1), now, gmax.max(0), cx)
}

/// Sends what you changed to the engine thread: at most every 250 ms, or at once with `force`.
fn flush(force: bool) {
    let (curve, man, floor, ramp, gain) = {
        let mut e = ed();
        let curve = if e.lv_pending && (force || e.lv_sent.is_none_or(|t| t.elapsed() >= SEND_GAP)) {
            e.lv_pending = false;
            e.lv_sent = Some(Instant::now());
            e.levels.map(|l| (l, e.lv_gpu))
        } else {
            None
        };
        let man = if e.man_pending && (force || e.man_sent.is_none_or(|t| t.elapsed() >= SEND_GAP)) {
            e.man_pending = false;
            e.man_sent = Some(Instant::now());
            e.man
        } else {
            None
        };
        (curve, man, e.floor.due(force), e.ramp.due(force), e.gain.due(force))
    };
    if let Some((l, gpu)) = curve {
        if gpu {
            host::set_curve_gpu(l.to_vec());
        } else {
            host::set_curve(l.to_vec());
        }
    }
    if let Some(m) = man {
        host::set_manual2(m[0], m[1]);
    }
    if let Some(f) = floor {
        host::set_floor(f);
    }
    if let Some(r) = ramp {
        host::set_ramp(r);
    }
    if let Some(g) = gain {
        host::set_gain(g);
    }
}

// ---------------------------------------------------------------- small controls

fn white() -> Hsla {
    hsla(0.0, 0.0, 1.0, 1.0)
}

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

fn h_of(level: i32, top: i32) -> f32 {
    (level as f32 / top.max(1) as f32 * PLOT_H).clamp(0.0, PLOT_H)
}

fn rpm_text(level: i32) -> String {
    if level <= 0 { "Off".to_string() } else { format!("{} rpm", level * 100) }
}

fn temp_text(t: f64) -> String {
    if t.is_nan() { "\u{2014}".to_string() } else { format!("{t:.0}\u{b0}") }
}

/// One item of a segmented switch: blue when selected. `grow`: shares the row equally (the mode switch).
fn pill(label: &'static str, on: bool, grow: bool, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    div()
        .h_flex()
        .justify_center()
        .items_center()
        .px_4()
        .py_2()
        .rounded_lg()
        .cursor_pointer()
        .when(grow, |this| this.flex_1())
        .bg(if on { blue() } else { alpha(blue(), 0.0) })
        .text_color(if on { white() } else { cx.theme().muted_foreground })
        .when(on, |this| this.font_weight(FontWeight::SEMIBOLD))
        .child(label)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act();
                cx.notify();
            }),
        )
}

/// The dark tray a segmented switch sits in.
fn tray(grow: bool) -> Div {
    div()
        .h_flex()
        .gap_1()
        .p_1()
        .rounded_xl()
        .bg(hsla(0.0, 0.0, 0.0, 0.35))
        .when(grow, |this| this.w_full())
}

/// A round-cornered on/off switch like Ohman's.
fn switch(on: bool, cx: &Context<Dashboard>, act: impl Fn(bool) + 'static) -> Div {
    div()
        .w(px(44.))
        .h(px(24.))
        .p(px(3.))
        .rounded_full()
        .cursor_pointer()
        .h_flex()
        .items_center()
        .when(on, |this| this.justify_end())
        .bg(if on { blue() } else { alpha(cx.theme().muted_foreground, 0.3) })
        .child(div().w(px(18.)).h(px(18.)).rounded_full().bg(white()))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act(!on);
                cx.notify();
            }),
        )
}

/// "Label ........ [switch]", with an optional grey line under the label.
fn switch_row(label: &'static str, sub: Option<String>, on: bool, cx: &Context<Dashboard>, act: impl Fn(bool) + 'static) -> Div {
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(div().child(label))
                .when_some(sub, |this, s| this.child(div().text_xs().text_color(cx.theme().muted_foreground).child(s))),
        )
        .child(switch(on, cx, act))
}

/// A blue text link.
fn link(label: &'static str, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    div()
        .text_sm()
        .text_color(blue())
        .cursor_pointer()
        .child(label)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act();
                cx.notify();
            }),
        )
}

/// A slider: a thin track, the blue part up to the value, and a round thumb. Press or drag anywhere on it.
fn slider(bar: Bar, lo: i32, hi: i32, level: i32, top: i32, cx: &Context<Dashboard>) -> Div {
    let hi = hi.max(lo + 1);
    let frac = ((level - lo) as f32 / (hi - lo) as f32).clamp(0.0, 1.0);
    let track = cx.theme().muted_foreground;
    let hits = (lo..=hi).map(move |l| {
        div()
            .flex_1()
            .min_w_0()
            .h(px(24.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| {
                    apply_bar(bar, l, top);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    apply_bar(bar, l, top);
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
fn slider_row(name: &'static str, value: String, bar: Bar, lo: i32, hi: i32, level: i32, top: i32, cx: &Context<Dashboard>) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_4()
        .child(div().w(px(96.)).flex_shrink_0().child(name))
        .child(slider(bar, lo, hi, level, top, cx))
        .child(div().w(px(130.)).flex_shrink_0().text_right().text_color(cx.theme().muted_foreground).child(value))
}

// ---------------------------------------------------------------- the graph

/// Places an absolutely positioned child on a point's x: the left edge of its segment, or the right edge for the last point.
fn at_edge(d: Div, i: usize, w: f32) -> Div {
    if i < 6 { d.left(px(-w / 2.0)) } else { d.right(px(-w / 2.0)) }
}

/// One stretch of the line between point `s` and point `s+1`, with the handle of point `s` on its left edge
/// (and the handle of point 6 on the right edge of the last stretch).
fn segment(s: usize, lv: [i32; 7], editable: bool, top: i32, live: Option<(usize, i32, String)>, cx: &Context<Dashboard>) -> Div {
    let color = blue();
    let a = lv[s] as f32;
    let b = lv[s + 1] as f32;
    let topf = top.max(1) as f32;
    // the line is thin columns whose cap runs from one edge's height to the other's, so slopes have no steps
    let cols = (0..SUB).map(move |c| {
        let p0 = c as f32 / SUB as f32;
        let p1 = (c + 1) as f32 / SUB as f32;
        let h0 = (a + (b - a) * p0) / topf * PLOT_H;
        let h1 = (a + (b - a) * p1) / topf * PLOT_H;
        let hi = h0.max(h1).clamp(3.0, PLOT_H);
        let lo = h0.min(h1);
        let cap = ((hi - lo) + 3.0).min(hi);
        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .h(px(PLOT_H))
            .justify_end()
            .child(div().w_full().h(px(cap)).bg(color))
            .child(div().w_full().h(px((hi - cap).max(0.0))).bg(alpha(color, 0.14)))
    });
    let mut z = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(PLOT_H))
        .child(div().h_flex().w_full().h(px(PLOT_H)).children(cols))
        // the vertical grid line at this point
        .child(div().absolute().top_0().left_0().w(px(1.)).h(px(PLOT_H)).bg(alpha(cx.theme().border, 0.9)));
    if s == 5 {
        z = z.child(div().absolute().top_0().right_0().w(px(1.)).h(px(PLOT_H)).bg(alpha(cx.theme().border, 0.9)));
    }

    // the live reading: a dashed line down the graph, a dot on the curve, the tag above
    if let Some((slot, lvl, tag)) = live {
        let ly = (PLOT_H - h_of(lvl, top)).clamp(0.0, PLOT_H);
        let mut row = div().absolute().top_0().left_0().right_0().h(px(PLOT_H)).h_flex();
        for c in 0..SUB {
            let mut cell = div().flex_1().min_w_0().relative().h(px(PLOT_H));
            if c == slot {
                let mut dashes = div().absolute().top_0().left_0().right_0().h(px(PLOT_H)).v_flex().items_center();
                for _ in 0..(PLOT_H / 7.0).ceil() as usize {
                    dashes = dashes.child(div().w(px(1.)).h(px(3.)).bg(alpha(cx.theme().muted_foreground, 0.8))).child(div().h(px(4.)));
                }
                cell = cell
                    .child(dashes)
                    .child(
                        div()
                            .absolute()
                            .top(px((ly - 10.0).clamp(0.0, PLOT_H - 20.0)))
                            .left_0()
                            .right_0()
                            .h_flex()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(20.))
                                    .h(px(20.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(alpha(color, 0.35))
                                    .h_flex()
                                    .items_center()
                                    .justify_center()
                                    .child(div().w(px(10.)).h(px(10.)).rounded_full().bg(color).border_2().border_color(white())),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-28.))
                            .left_0()
                            .right_0()
                            .h_flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(alpha(cx.theme().muted, 0.95))
                                    .text_xs()
                                    .whitespace_nowrap()
                                    .child(tag.clone()),
                            ),
                    );
            }
            row = row.child(cell);
        }
        z = z.child(row);
    }

    // the points that belong to this stretch: point s, and point 6 on the last stretch
    let mut owned = vec![s];
    if s == 5 {
        owned.push(6);
    }
    for i in owned {
        if editable {
            let bh = PLOT_H / (top + 1) as f32;
            let mut bands = at_edge(div().absolute().top_0().w(px(32.)).h(px(PLOT_H)).v_flex(), i, 32.0);
            for lvl in (0..=top).rev() {
                bands = bands.child(
                    div()
                        .w_full()
                        .h(px(bh))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, _, cx| {
                                ed().drag = Some(i);
                                edit_point(i, lvl, top, false);
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                if ed().drag == Some(i) {
                                    edit_point(i, lvl, top, ev.modifiers.shift);
                                    cx.notify();
                                }
                            } else if ed().drag.is_some() {
                                ed().drag = None;
                                flush(true);
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |_, _, _, cx| {
                                ed().drag = None;
                                flush(true);
                                cx.notify();
                            }),
                        ),
                );
            }
            z = z.child(bands);
        }
        let hy = (PLOT_H - h_of(lv[i], top)).clamp(0.0, PLOT_H);
        z = z.child(at_edge(
            div()
                .absolute()
                .top(px(hy - 8.0))
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(cx.theme().background)
                .border_2()
                .border_color(color),
            i,
            16.0,
        ));
        // while a point is dragged, say what it is set to
        if editable && ed().drag == Some(i) {
            let label = if lv[i] <= 0 { "Off".to_string() } else { format!("{} rpm", lv[i] * 100) };
            let ty = if hy < 34.0 { hy + 14.0 } else { hy - 34.0 };
            z = z.child(at_edge(
                div()
                    .absolute()
                    .top(px(ty))
                    .w(px(80.))
                    .h_flex()
                    .justify_center()
                    .child(div().px_2().py_0p5().rounded_md().bg(alpha(cx.theme().muted, 0.95)).text_xs().whitespace_nowrap().child(label)),
                i,
                80.0,
            ));
        }
    }
    z
}

/// The graph: labels, grid, the line with its seven points, the live dot, and the temperatures underneath.
/// `floor_line`: a level to draw as a line (0 = none). `live`: the live temperature and the level the fans are at.
fn graph(levels: [i32; 7], editable: bool, top: i32, floor_line: i32, live: Option<(f64, i32)>, cx: &Context<Dashboard>) -> Div {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let top = top.max(30);

    let mut axis = div().relative().w(px(AXIS_W)).flex_shrink_0().h(px(PLOT_H));
    let mut plot = div().relative().flex_1().min_w_0().h(px(PLOT_H));
    for pct in [0, 25, 50, 75, 100] {
        let y = ((PLOT_H - 1.0) * (1.0 - pct as f32 / 100.0)).clamp(0.0, PLOT_H - 1.0);
        plot = plot.child(div().absolute().top(px(y)).left_0().right_0().h(px(1.)).bg(alpha(border, 0.9)));
        axis = axis.child(
            div()
                .absolute()
                .top(px((y - 8.0).clamp(0.0, PLOT_H - 16.0)))
                .right_0()
                .pr_2()
                .text_xs()
                .text_color(muted)
                .child(format!("{pct}")),
        );
    }
    if floor_line > 0 {
        let y = (PLOT_H - h_of(floor_line, top)).clamp(0.0, PLOT_H - 1.0);
        plot = plot.child(div().absolute().top(px(y)).left_0().right_0().h(px(1.)).bg(alpha(amber(), 0.8)));
    }
    // which stretch, and which thin column of it, the live temperature falls in
    let live_at = live.map(|(t, lvl)| {
        let idx = ((t - 30.0) / 10.0).clamp(0.0, 6.0);
        let s = (idx as usize).min(5);
        let frac = idx - s as f64;
        let slot = ((frac * SUB as f64) as usize).min(SUB - 1);
        let pct = (100.0 * lvl as f64 / top as f64).round() as i32;
        (s, slot, lvl, format!("{:.0}\u{b0} \u{2192} {}%", t, pct))
    });
    let mut segs = div().h_flex().w_full().h(px(PLOT_H));
    for s in 0..6 {
        let l = live_at.as_ref().and_then(|(ls, slot, lvl, tag)| if *ls == s { Some((*slot, *lvl, tag.clone())) } else { None });
        segs = segs.child(segment(s, levels, editable, top, l, cx));
    }
    plot = plot.child(segs);

    // the temperatures, each centred under its point
    let mut labels = div().h_flex().flex_1().min_w_0();
    for s in 0..6 {
        let mut cell = div().relative().flex_1().min_w_0().h(px(18.));
        cell = cell.child(
            div()
                .absolute()
                .top_0()
                .left(px(-20.))
                .w(px(40.))
                .text_center()
                .text_xs()
                .text_color(muted)
                .child(format!("{}\u{b0}", CURVE_TEMPS[s])),
        );
        if s == 5 {
            cell = cell.child(
                div()
                    .absolute()
                    .top_0()
                    .right(px(-20.))
                    .w(px(40.))
                    .text_center()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{}\u{b0}", CURVE_TEMPS[6])),
            );
        }
        labels = labels.child(cell);
    }
    div()
        .v_flex()
        .gap_2()
        .child(div().h_flex().pt(px(PAD_TOP)).pr(px(PAD_R)).child(axis).child(plot))
        .child(div().h_flex().pr(px(PAD_R)).child(div().w(px(AXIS_W)).flex_shrink_0()).child(labels))
}

// ---------------------------------------------------------------- the page

impl Dashboard {
    pub(crate) fn omen_fans(&self, snap: &Snap, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        if snap.state != State::Active {
            return card(cx)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Fans"))
                .child(
                    div()
                        .text_color(muted)
                        .whitespace_normal()
                        .child("Fan controls need Omen to be in control. Go to Home and press Take control first."),
                )
                .into_any_element();
        }
        flush(false);

        let st = snap.status.clone().unwrap_or_default();
        let top = st.fan_ceiling.max(30);
        let pfloor = st.floor.max(0);
        let choice = choice_now(snap);
        let linked = linked_now(snap);
        let (cpu_t, gpu_t, gpu_asleep) = match &snap.sensors {
            Some(s) => (s.cpu_temp, s.gpu_temp, s.gpu_asleep),
            None => (f64::NAN, f64::NAN, false),
        };

        // ---- header: the title and the fan readout
        let status = match snap.fans {
            Some(f) => format!(
                "{} / {} rpm \u{b7} {}%",
                f[0] * 100,
                f[1] * 100,
                (f[0].max(f[1]) as f32 / top as f32 * 100.0).round() as i32
            ),
            None => String::new(),
        };
        let header = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Fans"))
            .child(div().text_color(muted).child(status));

        // ---- the mode switch: full width, blue when selected
        let mut seg = tray(true);
        for i in 0..4 {
            seg = seg.child(pill(MODE_NAMES[i], choice == i, true, cx, move || {
                {
                    let mut e = ed();
                    e.choice = Some((i as i32, Instant::now()));
                    e.drag = None;
                }
                host::set_fan_choice(i as i32);
            }));
        }

        // ---- the body of the mode
        let mut body = card(cx);
        match choice {
            0 => {
                let lv = arr7(&snap.vendor_curve).or_else(|| arr7(&snap.curve));
                let title = div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_lg().child("This model's curve"))
                    .child(div().text_xs().text_color(muted).child("read-only"));
                body = match lv {
                    Some(l) => {
                        let live = if cpu_t.is_nan() || st.level1 <= 0 { None } else { Some((cpu_t, st.level1)) };
                        body.child(title).child(graph(l, false, top, 0, live, cx))
                    }
                    None => body.child(title).child(div().text_color(muted).child("Curve not loaded yet\u{2026}")),
                };
                let eco = ed().eco_h.get(snap.eco_cool as i32) != 0;
                body = body.child(switch_row("Cooler fans in Eco", None, eco, cx, |on| {
                    ed().eco_h.set_sent(on as i32);
                    host::set_eco_cool(on);
                }));
            }
            2 => {
                let gpu = gpu_view(snap);
                let floor_real = if snap.curve_floor <= pfloor { pfloor } else { snap.curve_floor };
                let floor_now = ed().floor.get(floor_real);
                let user_floor = if floor_now > pfloor { floor_now } else { 0 };
                let (t, lvl) = if linked {
                    (if cpu_t.is_nan() { gpu_t } else if gpu_t.is_nan() { cpu_t } else { cpu_t.max(gpu_t) }, st.level1)
                } else if gpu {
                    (gpu_t, st.level2)
                } else {
                    (cpu_t, st.level1)
                };
                let live = if t.is_nan() || lvl <= 0 { None } else { Some((t, lvl)) };

                // title row: the name, the CPU / GPU switch when the curves are not linked, and the hint
                let mut title = div().h_flex().items_center().justify_between().gap_3().flex_wrap().child(
                    div().text_lg().child(if gpu && !linked { "GPU curve" } else { "CPU curve" }),
                );
                if !linked {
                    let which = tray(false)
                        .child(pill("CPU", !gpu, false, cx, || {
                            flush(true);
                            let mut e = ed();
                            e.gpu = false;
                            e.levels = None;
                            e.lv_pending = false;
                            e.drag = None;
                        }))
                        .child(pill("GPU", gpu, false, cx, || {
                            flush(true);
                            let mut e = ed();
                            e.gpu = true;
                            e.levels = None;
                            e.lv_pending = false;
                            e.drag = None;
                        }));
                    title = title.child(which);
                }
                title = title.child(div().text_xs().text_color(muted).child("drag a point \u{b7} shift-drag moves all"));

                body = match curve_now(snap) {
                    Some(l) => body.child(title).child(graph(l, true, top, user_floor, live, cx)),
                    None => body.child(title).child(div().text_color(muted).child("Curve not loaded yet\u{2026}")),
                };

                // the options of Curve: link, floor, ramp delay
                body = body.child(switch_row("Link GPU fan to CPU curve", None, linked, cx, |on| {
                    {
                        let mut e = ed();
                        e.linked_h.set_sent(on as i32);
                        if on {
                            e.gpu = false;
                            e.levels = None;
                            e.lv_pending = false;
                        }
                    }
                    host::set_linked(on);
                }));
                let fmax = (pfloor + (top - pfloor) * 2 / 3).max(pfloor + 1);
                let floor_txt = if floor_now <= pfloor { "off".to_string() } else { rpm_text(floor_now) };
                body = body.child(slider_row("Floor", floor_txt, Bar::Floor, pfloor, fmax, floor_now.clamp(pfloor, fmax), top, cx));
                let ramp_now = ed().ramp.get(snap.curve_ramp).clamp(1, 10);
                body = body.child(slider_row("Ramp delay", format!("{ramp_now} s"), Bar::Ramp, 1, 10, ramp_now, top, cx));
            }
            1 => {
                let f = snap.fans.unwrap_or([0, 0]);
                let big = |value: String, unit: &'static str, sub: String| {
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .h_flex()
                                .items_end()
                                .gap_1()
                                .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child(value))
                                .child(div().text_color(muted).child(unit)),
                        )
                        .child(div().text_xs().text_color(muted).child(sub))
                };
                let stop_s = ed().mstop_h.get(snap.max_stop_after);
                let trend_word = trend(cpu_t);
                let pc = |l: i32| (l as f32 / top as f32 * 100.0).round() as i32;
                let sub_cpu = format!("CPU fan{}", if f[0] > 0 { format!(" \u{b7} {}%", pc(f[0])) } else { String::new() });
                let sub_gpu = format!("GPU fan{}", if f[1] > 0 { format!(" \u{b7} {}%", pc(f[1])) } else { String::new() });
                let (mins, mins_sub) = if stop_s > 0 && snap.max_left > 0.0 {
                    ((snap.max_left / 60.0).ceil() as i32, "Until it stops")
                } else {
                    (snap.max_minutes, "Running at max")
                };
                body = body
                    .child(
                        div()
                            .h_flex()
                            .gap_4()
                            .when(compact, |this| this.flex_col())
                            .child(big(format!("{}", f[0] * 100), " rpm", sub_cpu))
                            .child(big(format!("{}", f[1] * 100), " rpm", sub_gpu)),
                    )
                    .child(div().w_full().h(px(1.)).bg(alpha(cx.theme().border, 0.9)))
                    .child(
                        div()
                            .h_flex()
                            .gap_4()
                            .when(compact, |this| this.flex_col())
                            .child(big(temp_text(cpu_t).replace('\u{b0}', ""), "\u{b0}C", format!("CPU \u{b7} {trend_word}")))
                            .child(big(format!("{mins}"), " min", mins_sub.to_string())),
                    );
                let mcool = ed().mcool_h.get(snap.max_back_cool as i32) != 0;
                body = body.child(switch_row(
                    "Back to Auto when cool",
                    Some(format!("Below {}\u{b0} for {} minutes", st.cool_below, st.cool_secs / 60)),
                    mcool,
                    cx,
                    |on| {
                        ed().mcool_h.set_sent(on as i32);
                        host::set_max_cool(on);
                    },
                ));
                let mut stop = tray(false);
                for n in 0..4 {
                    stop = stop.child(pill(STOP_NAMES[n], STOP_AFTER[n] == stop_s, false, cx, move || {
                        ed().mstop_h.set_sent(STOP_AFTER[n]);
                        host::set_max_stop(STOP_AFTER[n]);
                    }));
                }
                body = body.child(div().h_flex().items_center().justify_between().gap_3().flex_wrap().child(div().child("Stop after")).child(stop));
            }
            _ => {
                let m = man_now(snap);
                let man_linked = ed().man_linked;
                let row = |name: &'static str, fan: usize, level: i32| {
                    let level = level.clamp(18, top);
                    slider_row(
                        name,
                        format!("{} \u{b7} {}%", rpm_text(level), (level as f32 / top as f32 * 100.0).round() as i32),
                        Bar::Man(fan),
                        18,
                        top,
                        level,
                        top,
                        cx,
                    )
                };
                let pc = |l: i32| (l.clamp(18, top) as f32 / top as f32 * 100.0).round() as i32;
                let readout = |value: String, sub: String| {
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .h_flex()
                                .items_end()
                                .gap_1()
                                .child(div().text_3xl().font_weight(FontWeight::SEMIBOLD).child(value))
                                .child(div().text_color(muted).child("%")),
                        )
                        .child(div().text_xs().text_color(muted).child(sub))
                };
                let guard_what = if snap.set.guard_level > 0 { format!("at least {}", rpm_text(snap.set.guard_level)) } else { "max fan".to_string() };
                body = body
                    .child(
                        div()
                            .h_flex()
                            .gap_4()
                            .when(compact, |this| this.flex_col())
                            .child(readout(format!("{}", pc(m[0])), format!("{} \u{b7} CPU fan", rpm_text(m[0].clamp(18, top)))))
                            .child(readout(format!("{}", pc(m[1])), format!("{} \u{b7} GPU fan", rpm_text(m[1].clamp(18, top))))),
                    )
                    .child(row("CPU fan", 0, m[0]))
                    .child(row("GPU fan", 1, m[1]))
                    .child(switch_row("Move both together", None, man_linked, cx, |on| {
                        ed().man_linked = on;
                    }))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(div().size_2().rounded_full().bg(hsla(28.0 / 360.0, 0.9, 0.52, 1.0)))
                            .child(div().text_xs().text_color(muted).child(format!("Omen forces {guard_what} above {}\u{b0} CPU", snap.extra.guard_cpu_hot))),
                    );
            }
        }

        // ---- footer: what is applied on the left, the actions (blue links) on the right
        let left = if choice == 1 {
            // Max fan: Ohman's footer says it is loud, with the ambient temperature when the board reports one
            let amb = snap.ambient.filter(|a| *a > 0 && snap.extra.use_chassis).map(|a| format!(" \u{b7} ambient {a}\u{b0}")).unwrap_or_default();
            format!("Loud{amb}")
        } else if st.guard_active {
            "Thermal guard is holding the fans until the laptop has cooled".to_string()
        } else {
            format!("Applied to {}", if snap.mode_name.is_empty() { "this mode" } else { snap.mode_name.as_str() })
        };
        let gpu_txt = if gpu_asleep { "asleep".to_string() } else { temp_text(gpu_t) };
        let right_txt = if choice == 1 { "Ctrl+Alt+M toggles".to_string() } else { format!("CPU {} \u{b7} GPU {}", temp_text(cpu_t), gpu_txt) };
        let mut actions = div().h_flex().items_center().gap_4();
        if choice == 0 {
            actions = actions.child(link("Edit as curve", cx, || {
                {
                    let mut e = ed();
                    e.levels = None;
                    e.lv_pending = false;
                    e.choice = Some((2, Instant::now()));
                }
                host::seed_curve();
            }));
        }
        if choice == 2 {
            let vendor = snap.vendor_curve.clone();
            let gpu = gpu_view(snap);
            actions = actions.child(link("Reset curve", cx, move || {
                if let Some(l) = arr7(&vendor) {
                    {
                        let mut e = ed();
                        e.levels = Some(l);
                        e.lv_gpu = gpu;
                        e.lv_at = Some(Instant::now());
                        e.lv_pending = false;
                    }
                    if gpu {
                        host::set_curve_gpu(vendor.clone());
                    } else {
                        host::set_curve(vendor.clone());
                    }
                }
            }));
        }
        if choice != 0 {
            actions = actions.child(link("Reset to Auto", cx, || {
                {
                    let mut e = ed();
                    e.choice = Some((0, Instant::now()));
                    e.drag = None;
                }
                host::set_fan_choice(0);
            }));
        }
        let footer = div()
            .v_flex()
            .gap_3()
            .child(div().w_full().h(px(1.)).bg(alpha(cx.theme().border, 0.9)))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .flex_wrap()
                    .child(div().text_xs().text_color(muted).child(left))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_4()
                            .flex_wrap()
                            .child(div().text_xs().text_color(muted).child(right_txt))
                            .child(actions),
                    ),
            );

        div()
            .v_flex()
            .w_full()
            .gap_4()
            .child(header)
            .child(seg)
            .when(st.guard_active, |this| {
                this.child(
                    div()
                        .text_color(amber())
                        .whitespace_normal()
                        .child("The thermal guard is holding the fans because the laptop is hot. Your choice comes back when it has cooled."),
                )
            })
            .child(body.child(footer))
            .into_any_element()
    }
}
