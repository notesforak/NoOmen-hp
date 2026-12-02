//! Omen Benchmark page (stage S15), part 1: the small drawing pieces, in GPUI.
//! After ohman-rs\src\ui\bench_paint.rs (SeriesChart, MiniTile, RecentBars, StepSeg, ActionButton), which is egui painting and cannot be
//! reused. The numbers, texts and colours still come from Ohman's own plain-Rust code (bench_model.rs, bench_ink.rs, theme.rs).
//! Charts are drawn the way the Fans page draws its curve: thin absolute columns (a bright cap on top, a faint body under it).

use crate::Dashboard;
use crate::insights::alpha;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::lighting::Rgb;
use ohman_rs::ui::bench_ink as ink;
use ohman_rs::ui::bench_model::TileVals;
use ohman_rs::ui::theme;

/// Height in px of a chart's plotting area.
pub(super) const PLOT: f32 = 190.0;
/// Most columns a chart draws (longer series are averaged down to this).
const MAX_COLS: usize = 150;

/// An Ohman colour as a GPUI colour, recoloured to the chosen app theme: greys become a blend of the theme's background and
/// text colour, and coloured values (green, orange, amber, red, blue, purple) become the theme's calm, accent, caution, hot,
/// accent and text colours. Dark tints stay dark. So the benchmark follows the colour theme like every other page.
pub(super) fn hs(c: Rgb) -> Hsla {
    let (r, g, b) = (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d <= 0.0 {
        return app_grey(l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(0.0001);
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    let h = h / 6.0;
    if s < 0.18 {
        return app_grey(l);
    }
    use crate::theme as app;
    let base = if !(0.03..0.95).contains(&h) {
        app::hot()
    } else if h < 0.085 {
        app::accent()
    } else if h < 0.18 {
        app::caution()
    } else if h < 0.47 {
        app::calm()
    } else if h < 0.72 {
        app::accent()
    } else {
        app::text()
    };
    if l < 0.45 { Hsla { l: base.l * (l / 0.45), ..base } } else { base }
}

/// A grey of lightness `l` (0 to 1) as a blend of the theme's background and text colours.
fn app_grey(l: f32) -> Hsla {
    let p = crate::theme::current();
    let t = l.clamp(0.0, 1.0);
    let ch = |shift: u32| {
        let x = ((p.bg >> shift) & 255) as f32;
        let y = ((p.text >> shift) & 255) as f32;
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u32
    };
    rgb((ch(16) << 16) | (ch(8) << 8) | ch(0)).into()
}

fn mono(d: Div) -> Div {
    d.font_family(crate::theme::current().body)
}

/// A line of mono text made of coloured parts.
pub(super) fn mono_line(parts: &[(String, Rgb)], size_xs: bool) -> Div {
    let mut d = mono(div().h_flex().flex_wrap().items_center());
    d = if size_xs { d.text_xs() } else { d.text_sm() };
    for (t, c) in parts {
        d = d.child(div().text_color(hs(*c)).whitespace_nowrap().child(t.clone()));
    }
    d
}

pub(super) fn rule(cx: &Context<Dashboard>) -> Div {
    div().w_full().h(px(1.)).bg(alpha(cx.theme().border, 0.9))
}

/// Graph values spread over `slots` columns (right-aligned while the series is still filling), averaged down to MAX_COLS.
fn columns_of(values: &[f64], slots: usize) -> Vec<f64> {
    let slots = slots.max(values.len()).max(2);
    let mut full = vec![f64::NAN; slots];
    let off = slots - values.len();
    for (i, v) in values.iter().enumerate() {
        full[off + i] = *v;
    }
    if slots <= MAX_COLS {
        return full;
    }
    let k = slots.div_ceil(MAX_COLS);
    full.chunks(k)
        .map(|c| {
            let ok: Vec<f64> = c.iter().copied().filter(|v| !v.is_nan()).collect();
            if ok.is_empty() { f64::NAN } else { ok.iter().sum::<f64>() / ok.len() as f64 }
        })
        .collect()
}

/// BenchUi.cs SeriesChart: the series second by second as an area with a bright edge, three grid lines, and a dashed reference line.
pub(super) fn series_chart(values: &[f64], slots: usize, ref_line: f64, min_span: f64, color: Rgb, cx: &Context<Dashboard>) -> Div {
    let cols = columns_of(values, slots);
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for v in cols.iter().filter(|v| !v.is_nan()) {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if !ref_line.is_nan() {
        lo = lo.min(ref_line);
        hi = hi.max(ref_line);
    }
    let border = cx.theme().border;
    let mut plot = div().relative().w_full().h(px(PLOT));
    for k in [0.25f32, 0.5, 0.75] {
        plot = plot.child(div().absolute().top(px(PLOT * k)).left_0().right_0().h(px(1.)).bg(alpha(border, 0.7)));
    }
    plot = plot.child(div().absolute().top(px(PLOT - 1.0)).left_0().right_0().h(px(1.)).bg(alpha(border, 1.0)));
    if lo > hi {
        return plot; // nothing to draw yet
    }
    let span = min_span.max(hi - lo).max(0.0001);
    let mid = (lo + hi) / 2.0;
    let half = span / 2.0 * 1.12;
    let (a, b) = (mid - half, mid + half);
    let y_of = move |v: f64| (((v - a) / (b - a)) as f32 * PLOT).clamp(2.0, PLOT);
    let mut prev: Option<f32> = None;
    let mut row = div().absolute().top_0().left_0().right_0().h(px(PLOT)).h_flex();
    let line = hs(color);
    for v in cols.iter() {
        let cell = div().v_flex().flex_1().min_w_0().h(px(PLOT)).justify_end();
        if v.is_nan() {
            prev = None;
            row = row.child(cell);
            continue;
        }
        let h = y_of(*v);
        let p = prev.unwrap_or(h);
        let top = h.max(p);
        let bot = h.min(p);
        let cap = ((top - bot) + 2.5).min(top);
        row = row.child(
            cell.child(div().w_full().h(px(cap)).bg(line)).child(div().w_full().h(px((top - cap).max(0.0))).bg(alpha(line, 0.14))),
        );
        prev = Some(h);
    }
    plot = plot.child(row);
    if !ref_line.is_nan() {
        let y = (PLOT - y_of(ref_line)).clamp(0.0, PLOT - 1.0);
        let mut dashes = div().absolute().top(px(y)).left_0().right_0().h(px(1.)).h_flex();
        for _ in 0..70 {
            dashes = dashes.child(div().flex_1().min_w_0().h(px(1.)).h_flex().justify_center().child(div().w(relative(0.55)).h(px(1.)).bg(hs(ink::REF))));
        }
        plot = plot.child(dashes);
    }
    plot
}

/// BenchUi.cs MiniTile: a label, the value with its unit, a thin two-part bar, and a caption.
pub(super) fn mini_tile(label: &'static str, t: &TileVals, cx: &Context<Dashboard>) -> Div {
    let f = |x: f64| if x.is_nan() { 0.0 } else { (x as f32).clamp(0.0, 1.0) };
    let (f1, f2) = (f(t.f1), f(t.f2));
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .px_3()
        .py_2()
        .child(mono(div().text_xs().text_color(hs(theme::FOOT)).child(label)))
        .child(
            div()
                .h_flex()
                .items_end()
                .gap_1()
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t.value.clone()))
                .child(div().text_xs().text_color(hs(theme::SUB)).child(t.unit.clone())),
        )
        .child(
            div()
                .h_flex()
                .w_full()
                .h(px(3.))
                .rounded_full()
                .bg(alpha(cx.theme().border, 0.9))
                .overflow_hidden()
                .child(div().h(px(3.)).w(relative(f1)).bg(hs(t.k1)))
                .child(div().h(px(3.)).w(relative(f2)).bg(hs(t.k2))),
        )
        .child(mono(div().text_xs().text_color(hs(theme::FOOT)).whitespace_normal().child(t.caption.clone())))
}

/// BenchUi.cs RecentBars: the averages of the runs before this one (oldest first), this one last in the mode's colour.
pub(super) fn recent_bars(bars: &[f64], last_is_now: bool, mode: Rgb) -> Div {
    const SLOTS: usize = 10;
    const H: f32 = 34.0;
    let shown: Vec<f64> = bars.iter().rev().take(SLOTS).rev().copied().collect();
    let mx = shown.iter().copied().fold(1.0f64, f64::max);
    let mut row = div().h_flex().items_end().gap(px(3.)).h(px(H));
    for i in 0..SLOTS {
        let idx = i as isize - (SLOTS as isize - shown.len() as isize);
        if idx < 0 {
            row = row.child(div().w(px(7.)).h(px(3.)).rounded_sm().bg(hs(ink::DOT)));
            continue;
        }
        let v = shown[idx as usize];
        let h = ((v / mx) as f32 * H).clamp(3.0, H);
        let is_last = last_is_now && idx as usize == shown.len() - 1;
        row = row.child(div().w(px(7.)).h(px(h)).rounded_sm().bg(if is_last { hs(mode) } else { hs(ink::BIN) }));
    }
    row
}

/// A small chevron button (graph arrows, Back).
pub(super) fn chev(dir: i32, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    div()
        .w(px(28.))
        .h(px(26.))
        .rounded_lg()
        .h_flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(hs(theme::PILL))
        .text_color(hs(theme::SEG_TEXT))
        .child(if dir < 0 { "\u{2039}" } else { "\u{203a}" })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act();
                cx.notify();
            }),
        )
}

/// A mono text link.
pub(super) fn link(label: &str, color: Rgb, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    mono(div().text_xs().text_color(hs(color)).cursor_pointer().child(label.to_string())).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |_, _, _, cx| {
            act();
            cx.notify();
        }),
    )
}

/// BenchUi.cs StepSeg: label, value, a thin progress line; the first two can be clicked to change their choice.
pub(super) fn step_seg(label: &str, value: &str, pct: f64, tone: &str, click: bool, accent: Rgb, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    let (vc, bar) = match tone {
        "on" => (accent, accent),
        "warn" => (ink::WARN_TEXT, ink::WARN),
        "dim" => (theme::FOOT, ink::BIN),
        _ => (theme::SEG_TEXT, ink::BIN),
    };
    let p = if pct.is_nan() { 0.0 } else { (pct as f32).clamp(0.0, 1.0) };
    let mut d = div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_sm()
        .bg(hs(theme::PILL))
        .when(click, |d| d.cursor_pointer())
        .child(mono(div().text_xs().text_color(hs(theme::FOOT)).child(label.to_string())))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hs(vc)).child(if value.is_empty() { "\u{a0}".to_string() } else { value.to_string() }))
        .child(div().w_full().h(px(2.)).rounded_full().bg(alpha(cx.theme().border, 0.9)).child(div().h(px(2.)).w(relative(p)).rounded_full().bg(hs(bar))));
    if click {
        d = d.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act();
                cx.notify();
            }),
        );
    }
    d
}

/// BenchUi.cs ActionButton: a big button, its words and a hint beside them.
#[allow(clippy::too_many_arguments)]
pub(super) fn action_btn(text: &str, hint: &str, primary: bool, enabled: bool, warn_hint: bool, centered: bool, accent: Rgb, cx: &Context<Dashboard>, act: impl Fn() + 'static) -> Div {
    let fg = if primary { Rgb { r: 0x10, g: 0x0E, b: 0x0C } } else { theme::TEXT };
    let mut d = div()
        .h_flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .rounded_sm()
        .when(centered, |d| d.justify_center())
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.45))
        .when(primary, |d| d.bg(hs(accent)))
        .when(!primary, |d| d.bg(hs(theme::PILL)).border_1().border_color(alpha(hs(accent), 0.5)))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(hs(fg)).child(text.to_string()));
    if !hint.is_empty() {
        let hc = if warn_hint { ink::WARN_TEXT } else if primary { Rgb { r: 0x3A, g: 0x30, b: 0x28 } } else { theme::FOOT };
        d = d.child(mono(div().text_xs().text_color(hs(hc)).child(hint.to_string())));
    }
    if enabled {
        d = d.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, _, cx| {
                act();
                cx.notify();
            }),
        );
    }
    d
}
