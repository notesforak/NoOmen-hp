//! "Laptop control" page: power-mode cards, big live numbers (GPU heat, CPU,
//! RAM), refresh rate, network speed, disks and programs.
//!
//! Look: neutral dark cards, solid filled "active" cards and big numbers,
//! like OMEN Space and Ohman. Colour is used where it means something
//! (heat, selected mode, usage bars).
//!
//! Readings come from `hp_charge_limit_desktop::system` and are taken only
//! while this page is open (every 4 seconds, in the background). Nothing is
//! recorded and the tray is not involved. Anything the laptop does not report
//! shows "—".

use super::Dashboard;
use super::theme;
use super::insights::{alpha, amber, blue, chip, green};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
};
use gpui_kit::component::plot::shape::{Arc as RingArc, ArcData};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hp_charge_limit_desktop::system::{self, PowerMode, Reading};
use std::f32::consts::TAU;
use std::time::{Duration, Instant};

/// How often the page reads the PC while it is open.
const READ_EVERY: Duration = Duration::from_secs(2);
/// How many readings the small graphs remember (60 x 2 s = 2 minutes).
const HISTORY: usize = 60;
/// One id per refresh-rate card.
const RATE_IDS: [&str; 4] = ["rate-0", "rate-1", "rate-2", "rate-3"];
/// One id per row of the theme list in the side panel.
const THEME_IDS: [&str; 6] = ["theme-0", "theme-1", "theme-2", "theme-3", "theme-4", "theme-5"];

fn purple() -> Hsla {
    hsla(0.09, 0.12, 0.66, 1.0)
}

fn pink() -> Hsla {
    hsla(0.09, 0.14, 0.76, 1.0)
}

fn red() -> Hsla {
    theme::hot()
}

/// Ring colours of the three big cards: green outside, red in the middle,
/// blue inside. Header (dot, title, badge) is light pink; the big number is white.
fn ring_green() -> Hsla {
    hsla(0.39, 0.68, 0.5, 1.0)
}

fn ring_red() -> Hsla {
    hsla(0.0, 0.82, 0.62, 1.0)
}

fn ring_blue() -> Hsla {
    hsla(0.6, 0.92, 0.62, 1.0)
}

fn ring_pink() -> Hsla {
    hsla(0.93, 0.85, 0.76, 1.0)
}

fn white(a: f32) -> Hsla {
    hsla(0.0, 0.0, 1.0, a)
}

fn palette(i: usize) -> Hsla {
    match i % 5 {
        0 => blue(),
        1 => purple(),
        2 => green(),
        3 => amber(),
        _ => pink(),
    }
}

/// Green below 60 °C, amber 60 to 80 °C, red above (the GPU slows down near 97 °C).
fn heat(temp: f32) -> Hsla {
    if temp < 60.0 {
        green()
    } else if temp < 80.0 {
        amber()
    } else {
        red()
    }
}

/// Solid colour of a selected power mode (white text sits on it).
fn solid(mode: PowerMode) -> Hsla {
    match mode {
        PowerMode::Efficiency => hsla(0.38, 0.55, 0.36, 1.0),
        PowerMode::Balanced => hsla(0.59, 0.78, 0.54, 1.0),
        PowerMode::Performance => hsla(0.98, 0.65, 0.5, 1.0),
    }
}

/// The plain rounded card used by every block of this page.
macro_rules! card {
    ($cx:expr) => {
        div()
            .v_flex()
            .w_full()
            .gap_3()
            .p_5()
            .rounded_sm()
            .border_1()
            .border_color($cx.theme().border)
            .bg(alpha($cx.theme().muted, 0.3))
    };
}

fn heading(text: &'static str) -> impl IntoElement {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .child(div().w(px(3.)).h(px(16.)).bg(blue()))
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text),
        )
}

/// A small keyboard key ("Alt", "+") for the shortcut hint.
fn keycap(text: &'static str, cx: &Context<Dashboard>) -> impl IntoElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(alpha(cx.theme().muted, 0.7))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(text)
}

fn bar(frac: f32, color: Hsla, height: f32, track: Hsla) -> impl IntoElement {
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .h(px(height))
                .w(relative(frac.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(color),
        )
}

/// Bar graph of recent readings, like "Today by hour": always the same number
/// of slots (oldest on the left), empty slots are small dashes and the newest
/// bar has its own colour. Always the same height, so cards line up even
/// before there is any history.
fn spark(values: &[f32], max: f32, color: Hsla, latest: Hsla, height: f32) -> impl IntoElement {
    let empty = HISTORY.saturating_sub(values.len());
    let slots: Vec<Option<f32>> = (0..empty)
        .map(|_| None)
        .chain(values.iter().map(|v| Some(*v)))
        .collect();
    let count = slots.len();
    let bars: Vec<_> = slots
        .into_iter()
        .enumerate()
        .map(|(i, slot)| {
            let (h, bar_color) = match slot {
                Some(value) => (
                    (value / max.max(0.001) * height).clamp(3.0, height),
                    if i + 1 == count { latest } else { alpha(color, 0.7) },
                ),
                None => (2.0, white(0.15)),
            };
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .h(px(height))
                .px_0p5()
                .child(div().w_full().h(px(h)).rounded_sm().bg(bar_color))
        })
        .collect();
    div().h_flex().w_full().h(px(height)).children(bars)
}

fn radio(active: bool, ring: Hsla) -> impl IntoElement {
    div()
        .size_4()
        .flex_shrink_0()
        .rounded_full()
        .border_2()
        .border_color(if active { white(1.0) } else { ring })
        .when(active, |this| this.bg(white(1.0)))
}

/// Small square tick box (ticked = filled with the colour and a check mark).
fn tickbox(on: bool, color: Hsla, ring: Hsla) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size_4()
        .flex_shrink_0()
        .rounded_sm()
        .border_1()
        .border_color(if on { color } else { ring })
        .when(on, |this| this.bg(color))
        .child(
            div()
                .text_size(px(11.))
                .text_color(white(1.0))
                .child(if on { "✓" } else { "" }),
        )
}

fn columns(compact: bool, left: impl IntoElement, right: impl IntoElement) -> impl IntoElement {
    div()
        .h_flex()
        .items_stretch()
        .gap_4()
        .when(compact, |this| this.flex_col())
        .child(
            div()
                .v_flex()
                .when(!compact, |this| this.flex_1().min_w_0())
                .when(compact, |this| this.w_full())
                .child(left),
        )
        .child(
            div()
                .v_flex()
                .when(!compact, |this| this.flex_1().min_w_0())
                .when(compact, |this| this.w_full())
                .child(right),
        )
}

/// Thick concentric rings (outer ring first), like a fitness-ring chart. Each
/// ring is a faint full circle with a bright arc on top; `center` sits in the hole.
fn rings(layers: Vec<(f32, Hsla)>, size: f32, center: impl IntoElement) -> impl IntoElement {
    const STROKE: f32 = 10.0;
    const GAP: f32 = 5.0;
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .w(px(size))
        .h(px(size))
        .child(
            canvas(
                move |bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut App| bounds,
                move |_bounds: Bounds<Pixels>,
                      bounds: Bounds<Pixels>,
                      window: &mut Window,
                      _cx: &mut App| {
                    for (i, (frac, color)) in layers.iter().enumerate() {
                        let outer = size / 2.0 - 1.0 - i as f32 * (STROKE + GAP);
                        let inner = outer - STROKE;
                        if inner <= 0.0 {
                            break;
                        }
                        let arc = RingArc::new().inner_radius(inner).outer_radius(outer);
                        arc.paint(
                            &ArcData::new(&(), 0, 100.0, 0.0, TAU),
                            color.opacity(0.25),
                            &bounds,
                            window,
                        );
                        let frac = frac.clamp(0.0, 1.0);
                        if frac > 0.004 {
                            let end = (frac * TAU).min(TAU - 0.001);
                            arc.paint(
                                &ArcData::new(&(), 1, frac * 100.0, 0.0, end),
                                *color,
                                &bounds,
                                window,
                            );
                            // Rounded ends: a small filled circle at the start and
                            // at the end of the arc, centred on the ring's middle line.
                            let mid = (inner + outer) / 2.0;
                            let cap = STROKE;
                            let centre = bounds.center();
                            let (ccx, ccy) = (f32::from(centre.x), f32::from(centre.y));
                            for angle in [0.0_f32, end] {
                                let x = ccx + mid * angle.sin() - cap / 2.0;
                                let y = ccy - mid * angle.cos() - cap / 2.0;
                                window.paint_quad(
                                    fill(
                                        Bounds::new(point(px(x), px(y)), Size { width: px(cap), height: px(cap) }),
                                        *color,
                                    )
                                    .corner_radii(px(cap / 2.0)),
                                );
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .child(center)
}

/// One big gauge card: title and badge on top, nested rings with the number
/// inside, four detail rows (the first rows are the rings, same colours), and
/// something extra (graph or button) at the bottom. Every part has a fixed
/// height, so the three cards line up.
fn hero(
    title: &'static str,
    badge: String,
    big: String,
    unit: &'static str,
    rows: Vec<(String, String, Option<f32>)>,
    layers: Vec<(f32, Hsla)>,
    _tint: Hsla,
    muted: Hsla,
    card_bg: Hsla,
    card_border: Hsla,
    extra: impl IntoElement,
) -> impl IntoElement {
    let row_colors: Vec<Hsla> = layers.iter().map(|layer| layer.1).collect();
    // Header (dot, title, badge) is always light pink.
    let color = ring_pink();
    let lines: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(i, (label, value, share))| {
            let row_color = row_colors.get(i).copied().unwrap_or(alpha(muted, 0.8));
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .h(px(18.))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_2()
                                .flex_1()
                                .min_w_0()
                                .child(div().size_2().flex_shrink_0().rounded_full().bg(row_color))
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_sm()
                                        .text_color(muted)
                                        .truncate()
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_nowrap()
                                .child(value),
                        ),
                )
                .child(match share {
                    Some(share) => {
                        bar(share, row_color, 4.0, alpha(row_color, 0.2)).into_any_element()
                    }
                    None => div().h(px(4.)).into_any_element(),
                })
        })
        .collect();
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .p_4()
        .rounded_xl()
        .border_1()
        .border_color(card_border)
        .bg(card_bg)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().size_2().flex_shrink_0().rounded_full().bg(color))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .whitespace_nowrap()
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .bg(alpha(color, 0.2))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .whitespace_nowrap()
                        .child(badge),
                ),
        )
        .child(
            div().h_flex().justify_center().child(rings(
                layers,
                150.0,
                div()
                    .v_flex()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(relative(1.1))
                            .font_weight(FontWeight::BOLD)
                            .text_color(white(1.0))
                            .whitespace_nowrap()
                            .child(big),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_nowrap()
                            .child(unit),
                    ),
            )),
        )
        .child(div().w_full().h(px(1.)).bg(alpha(muted, 0.2)))
        .child(div().v_flex().gap_1().children(lines))
        .child(div().h(px(34.)).v_flex().justify_end().child(extra))
}

/// Short warnings shown as chips under the title. Empty when all is well.
fn alerts(reading: &Reading, loaded: bool) -> Vec<(String, Hsla)> {
    let mut list = Vec::new();
    if !loaded {
        return list;
    }
    if let Some(temp) = reading.gpu.as_ref().and_then(|gpu| gpu.temp) {
        if temp >= 80.0 {
            list.push((format!("GPU is hot · {temp:.0} °C"), red()));
        }
    }
    if reading.ram_total_mb > 0 && reading.ram_free_mb < 800 {
        list.push((
            format!("Low memory · {} free", mb_text(reading.ram_free_mb)),
            amber(),
        ));
    }
    if let Some(disk) = reading.disks.iter().find(|d| d.letter == 'C') {
        if disk.free_gb < 20.0 || disk.free_gb / disk.total_gb < 0.1 {
            list.push((
                format!("Low space on C: · {:.0} GB free", disk.free_gb),
                amber(),
            ));
        }
    }
    list
}

fn pct(value: Option<f32>) -> String {
    value.map_or_else(|| "—".to_string(), |v| format!("{v:.0}%"))
}

/// A small percent with one decimal below 10 ("0.4%"), whole above ("23%").
fn pct_small(value: f32) -> String {
    if value < 10.0 {
        format!("{value:.1}%")
    } else {
        format!("{value:.0}%")
    }
}

/// Cuts a long name so it fits on one line.
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn watts(value: Option<f32>) -> String {
    value.map_or_else(|| "—".to_string(), |v| format!("{v:.1} W"))
}

fn mb_text(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

fn speed_text(bytes_per_sec: Option<f32>) -> String {
    match bytes_per_sec {
        None => "—".to_string(),
        Some(v) if v >= 1_000_000.0 => format!("{:.1} MB/s", v / 1_000_000.0),
        Some(v) if v >= 1_000.0 => format!("{:.0} KB/s", v / 1_000.0),
        Some(v) => format!("{v:.0} B/s"),
    }
}

fn push(list: &mut Vec<f32>, value: f32) {
    list.push(value);
    if list.len() > HISTORY {
        list.remove(0);
    }
}

impl Dashboard {
    /// Called every second by the dashboard loop. Does nothing unless this
    /// page is open and the last reading is old enough.
    pub(super) fn poll_system(&mut self, cx: &mut Context<Self>) {
        if self.page != 1 || self.sys_busy {
            return;
        }
        if self.sys_at.is_some_and(|at| at.elapsed() < READ_EVERY) {
            return;
        }
        self.sys_at = Some(Instant::now());
        self.sys_busy = true;
        self.sys_task = Some(cx.spawn(async move |this, cx| {
            let reading = cx.background_spawn(async { system::read() }).await;
            let _ = this.update(cx, |view, cx| {
                view.sys_busy = false;
                view.take_reading(reading);
                cx.notify();
            });
        }));
    }

    /// Very bottom of the side panel: a small colour-swatch button. Click it to open the list of themes and pick one.
    fn theme_switch(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let foreground = cx.theme().foreground;
        let hover_bg = alpha(cx.theme().muted, 0.6);
        let active = theme::index();
        let open = self.theme_open;
        // Four small squares: accent, calm, caution, hot of one theme.
        let swatches = |p: &theme::Palette| {
            div()
                .h_flex()
                .gap_0p5()
                .flex_shrink_0()
                .child(div().w(px(8.)).h(px(8.)).bg(theme::color(p.accent)))
                .child(div().w(px(8.)).h(px(8.)).bg(theme::color(p.calm)))
                .child(div().w(px(8.)).h(px(8.)).bg(theme::color(p.caution)))
                .child(div().w(px(8.)).h(px(8.)).bg(theme::color(p.hot)))
        };
        let rows: Vec<_> = theme::THEMES
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let on = i == active;
                div()
                    .id(THEME_IDS[i])
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .when(on, |this| this.bg(alpha(blue(), 0.12)))
                    .when(!on, |this| this.hover(move |style| style.bg(hover_bg)))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        theme::choose(i, cx);
                        view.theme_open = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(3.))
                            .h(px(14.))
                            .flex_shrink_0()
                            .bg(if on { blue() } else { hsla(0.0, 0.0, 0.0, 0.0) }),
                    )
                    .child(swatches(p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.))
                            .whitespace_nowrap()
                            .text_color(if on { blue() } else { foreground })
                            .child(p.name.to_uppercase()),
                    )
            })
            .collect();
        div()
            .v_flex()
            .gap_1()
            .mx_4()
            .mt_2()
            .mb_3()
            .when(open, |this| {
                this.child(
                    div()
                        .v_flex()
                        .border_1()
                        .border_color(border)
                        .children(rows),
                )
            })
            .child(
                div()
                    .id("theme-button")
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(if open { blue() } else { border })
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.theme_open = !view.theme_open;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .h_flex()
                                            .gap_0p5()
                                            .child(div().w(px(5.)).h(px(5.)).bg(theme::accent()))
                                            .child(div().w(px(5.)).h(px(5.)).bg(theme::calm())),
                                    )
                                    .child(
                                        div()
                                            .h_flex()
                                            .gap_0p5()
                                            .child(div().w(px(5.)).h(px(5.)).bg(theme::caution()))
                                            .child(div().w(px(5.)).h(px(5.)).bg(theme::hot())),
                                    ),
                            )
                            .child(div().text_size(px(10.)).text_color(muted).child("THEME")),
                    )
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(muted)
                            .whitespace_nowrap()
                            .child(theme::current().name.to_uppercase()),
                    ),
            )
    }

    /// Reads the laptop, CPU and GPU names once, in the background (for the side panel).
    pub(super) fn load_names(&mut self, cx: &mut Context<Self>) {
        self.hw_task = Some(cx.spawn(async move |this, cx| {
            let names = cx.background_spawn(async { system::read_names() }).await;
            let _ = this.update(cx, |view, cx| {
                view.hw = Some(names);
                cx.notify();
            });
        }));
    }

    /// Bottom of the side panel: laptop name, then CPU and GPU, each on its own line.
    fn system_card(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let names = self.hw.clone();
        // None = still reading ("…"), empty = not reported ("—").
        let pick = |text: Option<&String>, max: usize| match text {
            Some(t) if !t.is_empty() => short(t, max),
            Some(_) => "—".to_string(),
            None => "…".to_string(),
        };
        let laptop = pick(names.as_ref().map(|n| &n.laptop), 80).to_uppercase();
        let cpu = pick(names.as_ref().map(|n| &n.cpu), 60);
        let gpu = pick(names.as_ref().map(|n| &n.gpu), 60);
        let row = |label: &'static str, value: String| {
            div()
                .v_flex()
                .gap_0p5()
                .min_w_0()
                .child(div().text_size(px(10.)).text_color(muted).child(label))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.3))
                        .whitespace_normal()
                        .child(value),
                )
        };
        div()
            .v_flex()
            .gap_2()
            .mt_4()
            .mx_4()
            .p_3()
            .min_w_0()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(10.)).text_color(muted).child("SYSTEM"))
                    .child(div().w(px(6.)).h(px(6.)).flex_shrink_0().bg(blue())),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.25))
                    .font_weight(FontWeight::BOLD)
                    .whitespace_normal()
                    .child(laptop),
            )
            .child(div().w_full().h(px(1.)).bg(border))
            .child(row("CPU", cpu))
            .child(row("GPU", gpu))
    }

    fn take_reading(&mut self, reading: Reading) {
        if let Some(load) = reading.cpu_load {
            push(&mut self.cpu_hist, load);
        }
        if let Some(temp) = reading.gpu.as_ref().and_then(|gpu| gpu.temp) {
            push(&mut self.gpu_hist, temp);
        }
        if let Some((received, sent)) = reading.net_bytes {
            let now = Instant::now();
            if let Some((at, old_received, old_sent)) = self.net_prev {
                let secs = now.duration_since(at).as_secs_f32();
                if secs > 0.5 && received >= old_received && sent >= old_sent {
                    let down = (received - old_received) as f32 / secs;
                    let up = (sent - old_sent) as f32 / secs;
                    self.net_down = Some(down);
                    self.net_up = Some(up);
                    push(&mut self.net_hist, down);
                }
            }
            self.net_prev = Some((now, received, sent));
        }
        self.sys = Some(reading);
    }

    fn clean_ram(&mut self, cx: &mut Context<Self>) {
        if self.cleaning {
            return;
        }
        self.cleaning = true;
        self.clean_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { system::clean_ram() }).await;
            let _ = this.update(cx, |view, cx| {
                view.cleaning = false;
                view.clean_note = Some(match result {
                    Ok(0) => (false, "Done. Nothing more to free now.".to_string()),
                    Ok(mb) => (false, format!("Done. About {} freed.", mb_text(mb))),
                    Err(error) => (true, error),
                });
                view.sys_at = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn clean_temp(&mut self, cx: &mut Context<Self>) {
        if self.temp_busy {
            return;
        }
        self.temp_busy = true;
        self.temp_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { system::clean_temp() }).await;
            let _ = this.update(cx, |view, cx| {
                view.temp_busy = false;
                view.temp_note = Some(match result {
                    Ok(0) => (false, "Done. Less than 1 MB to clean.".to_string()),
                    Ok(mb) => (false, format!("Done. About {} freed.", mb_text(mb))),
                    Err(error) => (true, error),
                });
                view.sys_at = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_mode(&mut self, mode: PowerMode, cx: &mut Context<Self>) {
        if self.power_busy {
            return;
        }
        self.power_busy = true;
        self.power_note = None;
        // Refresh rate to switch to together with the mode (only if its tick box is on).
        let want_hz = self
            .sys
            .as_ref()
            .and_then(|r| r.display.as_ref())
            .and_then(|d| match mode {
                PowerMode::Efficiency if self.eff_hz => {
                    d.rates.iter().copied().find(|r| r.abs_diff(60) <= 1)
                }
                PowerMode::Performance if self.perf_hz => d
                    .rates
                    .iter()
                    .copied()
                    .find(|r| *r == 144)
                    .or_else(|| d.rates.last().copied()),
                _ => None,
            });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    system::set_power_mode(mode)?;
                    let hz_result = want_hz.map(|hz| system::set_refresh_rate(hz).map(|()| hz));
                    Ok::<Option<Result<u32, String>>, String>(hz_result)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.power_busy = false;
                match result {
                    Ok(hz_result) => {
                        if let Some(reading) = view.sys.as_mut() {
                            reading.mode = Some(mode);
                        }
                        let base = format!("Power mode set to {}.", mode.label());
                        view.power_note = Some(match hz_result {
                            None => (false, base),
                            Some(Ok(hz)) => {
                                if let Some(display) =
                                    view.sys.as_mut().and_then(|r| r.display.as_mut())
                                {
                                    display.current = hz;
                                }
                                (false, format!("{base} Screen set to {hz} Hz."))
                            }
                            Some(Err(error)) => (
                                true,
                                format!("{base} Screen refresh rate not changed: {error}"),
                            ),
                        });
                    }
                    Err(error) => view.power_note = Some((true, error)),
                }
                view.sys_at = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_rate(&mut self, hz: u32, cx: &mut Context<Self>) {
        if self.rate_busy {
            return;
        }
        self.rate_busy = true;
        self.rate_note = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { system::set_refresh_rate(hz) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.rate_busy = false;
                match result {
                    Ok(()) => {
                        if let Some(display) = view.sys.as_mut().and_then(|r| r.display.as_mut()) {
                            display.current = hz;
                        }
                        view.rate_note = Some((false, format!("Refresh rate set to {hz} Hz.")));
                    }
                    Err(error) => view.rate_note = Some((true, error)),
                }
                view.sys_at = None;
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------- top bar

    /// The switch at the very top of both pages: Battery | Laptop control.
    pub(super) fn top_nav(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let hover_bg = alpha(cx.theme().muted, 0.6);
        let tabs: Vec<_> = [
            (0u8, "nav-battery", IconName::BatteryCharging, "Battery", green()),
            (
                3u8,
                "nav-wellbeing",
                IconName::ShieldCheck,
                "Screen time",
                pink(),
            ),
            (
                2u8,
                "nav-omen",
                IconName::PlugZap,
                "Omen",
                purple(),
            ),
            (4u8, "nav-about", IconName::Info, "About", blue()),
        ]
        .into_iter()
        .map(|(page, id, icon, label, color)| {
            let active = self.page == page;
            div()
                .id(id)
                .h_flex()
                .items_center()
                .justify_center()
                .gap_2()
                .px_5()
                .when(compact, |this| this.px_3())
                .py_2()
                .rounded_full()
                .cursor_pointer()
                .when(active, |this| this.bg(color))
                .when(!active, |this| this.hover(move |style| style.bg(hover_bg)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if view.page != page {
                        view.page = page;
                        if page == 1 {
                            view.sys_at = None;
                            view.poll_system(cx);
                        }
                        cx.notify();
                    }
                }))
                .child(
                    Icon::new(icon)
                        .size_4()
                        .text_color(if active { white(1.0) } else { muted }),
                )
                // Narrow window: only the open tab shows its name.
                .when(!compact || active, |this| {
                    this.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .text_color(if active { white(1.0) } else { muted })
                            .child(label),
                    )
                })
        })
        .collect();
        // Right side: a live status chip that matches the page.
        let (status_text, status_color) = if self.page == 0 {
            match (self.loaded, self.snapshot.capacity) {
                (true, Some(cap)) => (format!("{cap}% · {}", self.snapshot.status), green()),
                _ => ("Reading battery…".to_string(), muted),
            }
        } else if self.page == 4 {
            (format!("Version {}", env!("CARGO_PKG_VERSION")), muted)
        } else if self.page == 2 {
            ("Omen · not started".to_string(), muted)
        } else if self.page == 3 {
            let today = hp_charge_limit_desktop::screen::local_day_now();
            (
                format!(
                    "Today · {}",
                    hp_charge_limit_desktop::screen::fmt_duration(self.screen.day_seconds(today))
                ),
                pink(),
            )
        } else {
            match self.sys.as_ref().and_then(|r| r.mode) {
                Some(mode) => (mode.label().to_string(), solid(mode)),
                None => ("Power mode —".to_string(), muted),
            }
        };
        div()
            .h_flex()
            .items_center()
            .w_full()
            .flex_shrink_0()
            .gap_3()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(alpha(cx.theme().muted, 0.2))
            // Left: the app name.
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .when(!compact, |this| this.flex_1())
                    .min_w_0()
                    .child(
                        img(theme::logo_file())
                            .size_8()
                            .flex_shrink_0()
                            .object_fit(ObjectFit::Contain),
                    )
                    .when(!compact, |this| {
                        this.child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_nowrap()
                                .child("NoOmen"),
                        )
                    }),
            )
            // Centre: the two tabs.
            .child(
                div()
                    .h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .p_1()
                    .rounded_full()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(alpha(cx.theme().background, 0.7))
                    .children(tabs),
            )
            // Right: live status.
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .when(!compact, |this| this.flex_1())
                    .min_w_0()
                    .when(!compact, |this| this.child(chip(status_text, status_color, cx))),
            )
    }

    // -------------------------------------------------------------- side panel (wide window)

    /// Wide window: the pages switch from a panel on the left (brand, three pages, live status) instead of the top bar.
    pub(super) fn side_nav(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let ember = blue();
        let hover_bg = alpha(cx.theme().muted, 0.6);
        let rows: Vec<_> = [
            (0u8, "nav-battery", IconName::BatteryCharging, "BATTERY"),
            (3u8, "nav-wellbeing", IconName::ShieldCheck, "SCREEN TIME"),
            (2u8, "nav-omen", IconName::PlugZap, "OMEN"),
            (4u8, "nav-about", IconName::Info, "ABOUT"),
        ]
        .into_iter()
        .map(|(page, id, icon, label)| {
            let active = self.page == page;
            let color = if active { ember } else { muted };
            div()
                .id(id)
                .h_flex()
                .items_stretch()
                .w_full()
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .when(active, |this| this.bg(alpha(ember, 0.08)))
                .when(!active, |this| this.hover(move |style| style.bg(hover_bg)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    if view.page != page {
                        view.page = page;
                        cx.notify();
                    }
                }))
                .child(div().w(px(3.)).flex_shrink_0().bg(if active { ember } else { hsla(0.0, 0.0, 0.0, 0.0) }))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .flex_1()
                        .px_4()
                        .py_4()
                        .child(Icon::new(icon).size_4().text_color(color))
                        .child(div().text_sm().whitespace_nowrap().text_color(color).child(label)),
                )
        })
        .collect();
        div()
            .v_flex()
            .w(px(240.))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(border)
            .bg(alpha(cx.theme().muted, 0.25))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .px_4()
                    .py_5()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_3()
                            // The NoOmen mark, drawn in the colours of the chosen theme.
                            .child(
                                img(theme::logo_file())
                                    .w(px(46.))
                                    .h(px(46.))
                                    .flex_shrink_0()
                                    .object_fit(ObjectFit::Contain),
                            )
                            .child(
                                div()
                                    .v_flex()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(theme::brand_px() + 2.0))
                                            .line_height(relative(1.1))
                                            .font_family(theme::display())
                                            .whitespace_nowrap()
                                            .child("NoOmen"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(muted)
                                            .whitespace_nowrap()
                                            .child("UNLEASH YOUR HARDWARE"),
                                    ),
                            ),
                    ),
            )
            .children(rows)
            .child(div().flex_1())
            .child(self.system_card(cx))
            .child(self.theme_switch(cx))
    }

    // -------------------------------------------------------------- quick clean (Battery page)

    /// Small card on the Battery page: Clean RAM and Clean temp files (moved here from the removed Laptop control tab).
    pub(super) fn quick_clean_card(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |note: Option<(bool, String)>| {
            note.map(|(error, message)| {
                div()
                    .text_xs()
                    .whitespace_normal()
                    .text_color(if error { red() } else { green() })
                    .child(message)
            })
        };
        card!(cx)
            .child(heading("Quick clean"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child("Free memory and delete temporary files. Nothing else is touched."),
            )
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("clean-ram")
                            .primary()
                            .loading(self.cleaning)
                            .label(if self.cleaning { "Cleaning…" } else { "Clean RAM" })
                            .disabled(self.cleaning)
                            .on_click(cx.listener(|view, _, _, cx| view.clean_ram(cx))),
                    )
                    .child(
                        Button::new("clean-temp")
                            .primary()
                            .loading(self.temp_busy)
                            .label(if self.temp_busy {
                                "Cleaning…"
                            } else {
                                "Clean temp files"
                            })
                            .disabled(self.temp_busy)
                            .on_click(cx.listener(|view, _, _, cx| view.clean_temp(cx))),
                    ),
            )
            .children(note(self.clean_note.clone()))
            .children(note(self.temp_note.clone()))
    }

    // -------------------------------------------------------------- entry card

    /// The old front-screen card (replaced by the top bar, kept for reference).
    #[allow(dead_code)]
    pub(super) fn laptop_entry(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let accent = solid(PowerMode::Balanced);
        card!(cx)
            .h_flex()
            .items_center()
            .gap_4()
            .when(compact, |this| this.flex_col().items_stretch().p_4())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_12()
                            .flex_shrink_0()
                            .rounded_xl()
                            .bg(accent)
                            .child(Icon::new(IconName::Settings2).size_5().text_color(white(1.0))),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Laptop control"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child("Power mode, GPU heat, RAM, refresh rate, network and disks."),
                            ),
                    ),
            )
            .child(
                Button::new("open-laptop")
                    .primary()
                    .flex_shrink_0()
                    .label("Open")
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.page = 1;
                        view.sys_at = None;
                        view.poll_system(cx);
                        cx.notify();
                    })),
            )
    }

    // -------------------------------------------------------------- the page

    pub(super) fn laptop_page(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let loaded = self.sys.is_some();
        let reading = self.sys.clone().unwrap_or_default();
        let chips: Vec<_> = alerts(&reading, loaded)
            .into_iter()
            .map(|(text, color)| chip(text, color, cx))
            .collect();
        div()
            .id("laptop")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .line_height(relative(1.5))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .min_w_0()
                    .max_w(px(theme::PAGE_MAX_W))
                    .mx_auto()
                    .p_6()
                    .gap_5()
                    .when(compact, |this| this.p_4().gap_4())
                    .child(self.laptop_header(&reading, cx))
                    .when(!chips.is_empty(), |this| {
                        this.child(div().h_flex().flex_wrap().gap_2().children(chips))
                    })
                    .child(self.hero_card(&reading, loaded, compact, cx))
                    .child(self.mode_section(&reading, loaded, compact, cx))
                    .child(columns(
                        compact,
                        self.display_card(&reading, loaded, cx),
                        self.network_card(loaded, cx),
                    ))
                    .child(columns(
                        compact,
                        self.cpu_apps_card(&reading, loaded, cx),
                        self.procs_card(&reading, loaded, cx),
                    ))
                    .child(self.disks_card(&reading, loaded, cx))
                    .child(self.advanced_card(&reading, cx))
                    .child(self.bottom_strip(&reading, compact, cx))
                    .child(self.status_line(&reading, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Readings every 2 seconds while this page is open · — = not reported by your laptop"),
                    ),
            )
    }

    fn laptop_header(&self, reading: &Reading, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let subtitle = reading
            .gpu
            .as_ref()
            .map_or_else(
                || "Live readings from your PC".to_string(),
                |gpu| format!("Live readings · NVIDIA {}", gpu.name),
            );
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Laptop control"),
                            )
                            .child(div().text_sm().text_color(muted).child(subtitle)),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(chip("Live".to_string(), green(), cx))
                    .child(
                        Button::new("laptop-refresh")
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .label("Refresh")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.sys_at = None;
                                view.poll_system(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    /// Three big cards. The chosen one is filled with its colour.
    fn mode_section(
        &self,
        reading: &Reading,
        loaded: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let current = reading.mode;
        let hover_bg = alpha(cx.theme().muted, 0.55);
        let idle_bg = alpha(cx.theme().muted, 0.3);
        let border = cx.theme().border;
        let ids = ["mode-efficiency", "mode-balanced", "mode-performance"];
        let cards: Vec<_> = [
            (
                PowerMode::Efficiency,
                IconName::Battery,
                "Battery saver",
                "Quiet and cool. Good for reading and browsing.",
            ),
            (
                PowerMode::Balanced,
                IconName::ShieldCheck,
                "Recommended balance",
                "Windows decides. A good everyday choice.",
            ),
            (
                PowerMode::Performance,
                IconName::PlugZap,
                "Maximum power",
                "Fastest, but warmer, with louder fans and more battery use.",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (mode, icon, sub, text))| {
            let active = current == Some(mode);
            let color = solid(mode);
            let card = div()
                .id(ids[i])
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .p_4()
                .rounded_xl()
                .border_1()
                .cursor_pointer()
                .border_color(if active { color } else { border })
                .bg(if active { color } else { idle_bg })
                .when(!active, |this| this.hover(move |style| style.bg(hover_bg)))
                .on_click(cx.listener(move |view, _, _, cx| view.set_mode(mode, cx)))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size_10()
                                .flex_shrink_0()
                                .rounded_lg()
                                .bg(if active { white(0.2) } else { alpha(color, 0.25) })
                                .child(
                                    Icon::new(icon)
                                        .size_5()
                                        .text_color(if active { white(1.0) } else { color }),
                                ),
                        )
                        .child(
                            div()
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if active {
                                            white(1.0)
                                        } else {
                                            cx.theme().foreground
                                        })
                                        .whitespace_nowrap()
                                        .child(mode.label()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(if active { white(0.85) } else { muted })
                                        .whitespace_nowrap()
                                        .child(sub),
                                ),
                        )
                        .child(radio(active, muted)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if active { white(0.85) } else { muted })
                        .whitespace_normal()
                        .child(text),
                );
            // Tick box under the card: also switch the screen refresh rate.
            let tick = match mode {
                PowerMode::Efficiency => Some((self.eff_hz, "Also switch screen to 60 Hz", "tick-eff")),
                PowerMode::Performance => {
                    Some((self.perf_hz, "Also switch screen to 144 Hz", "tick-perf"))
                }
                PowerMode::Balanced => None,
            };
            let row = match tick {
                Some((on, label, id)) => div()
                    .id(id)
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .h(px(28.))
                    .px_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        match mode {
                            PowerMode::Efficiency => view.eff_hz = !view.eff_hz,
                            PowerMode::Performance => view.perf_hz = !view.perf_hz,
                            PowerMode::Balanced => {}
                        }
                        system::save_rate_ticks(view.eff_hz, view.perf_hz);
                        cx.notify();
                    }))
                    .child(tickbox(on, color, muted))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_nowrap()
                            .child(label),
                    )
                    .into_any_element(),
                None => div().h(px(28.)).into_any_element(),
            };
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(card)
                .child(row)
        })
        .collect();
        div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .flex_wrap()
                    .child(heading("Performance modes"))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(alpha(blue(), 0.5))
                            .bg(alpha(blue(), 0.12))
                            .child(div().text_xs().text_color(muted).child("Press"))
                            .child(keycap("Alt", cx))
                            .child(div().text_xs().text_color(muted).child("+"))
                            .child(keycap("+", cx))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_nowrap()
                                    .child("to switch modes"),
                            ),
                    ),
            )
            .child(
                div()
                    .h_flex()
                    .items_stretch()
                    .gap_3()
                    .when(compact, |this| this.flex_col())
                    .children(cards),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(if loaded && current.is_none() {
                        "The current mode could not be read. Pick one to set it. This changes only the Windows power-mode setting, nothing in the laptop's firmware."
                    } else {
                        "Same as the power-mode slider in Windows Settings. It changes only that setting, nothing in the laptop's firmware."
                    }),
            )
            .when_some(self.power_note.clone(), |this, (error, message)| {
                this.child(Self::feedback(error, message, cx))
            })
    }

    /// GPU, CPU and RAM as three big aligned numbers.
    fn hero_card(
        &self,
        reading: &Reading,
        loaded: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // Same plain card look as the other cards: no colour tint, colour only in the rings.
        let card_bg = alpha(cx.theme().muted, 0.3);
        let card_border = cx.theme().border;

        // GPU
        let gpu = reading.gpu.clone();
        let temp = gpu.as_ref().and_then(|g| g.temp);
        let gpu_color = temp.map_or(muted, heat);
        let gpu_big = if !loaded {
            "…".to_string()
        } else {
            temp.map_or_else(|| "—".to_string(), |t| format!("{t:.0}"))
        };
        let none = || "—".to_string();
        let row = |label: &str, value: String, share: Option<f32>| (label.to_string(), value, share);
        // Rows 1 to 3 are the three rings (same colours): temperature, load, power.
        let gpu_rows: Vec<(String, String, Option<f32>)> = match &gpu {
            Some(g) => vec![
                row(
                    "Temperature",
                    temp.map_or_else(none, |t| format!("{t:.0} °C")),
                    temp.map(|t| t / 100.0),
                ),
                row("Load", pct(g.load), g.load.map(|v| v / 100.0)),
                row(
                    "Power",
                    match g.power_limit {
                        Some(limit) => format!("{} / {}", watts(g.power), watts(Some(limit))),
                        None => watts(g.power),
                    },
                    match (g.power, g.power_limit) {
                        (Some(p), Some(l)) if l > 0.0 => Some(p / l),
                        _ => None,
                    },
                ),
                row(
                    "VRAM",
                    match (g.vram_used_mb, g.vram_total_mb) {
                        (Some(used), Some(total)) => {
                            format!("{:.1} / {:.1} GB", used / 1024.0, total / 1024.0)
                        }
                        _ => none(),
                    },
                    match (g.vram_used_mb, g.vram_total_mb) {
                        (Some(used), Some(total)) if total > 0.0 => Some(used / total),
                        _ => None,
                    },
                ),
            ],
            None => vec![
                row("Temperature", none(), None),
                row("Load", none(), None),
                row(
                    "Power",
                    (if loaded { "no NVIDIA reading" } else { "reading…" }).to_string(),
                    None,
                ),
                row("VRAM", none(), None),
            ],
        };
        let gpu_layers: Vec<(f32, Hsla)> = vec![
            (temp.unwrap_or(0.0) / 100.0, ring_green()),
            (
                gpu.as_ref().and_then(|g| g.load).unwrap_or(0.0) / 100.0,
                ring_red(),
            ),
            (
                match gpu.as_ref().map(|g| (g.power, g.power_limit)) {
                    Some((Some(p), Some(l))) if l > 0.0 => p / l,
                    _ => 0.0,
                },
                ring_blue(),
            ),
        ];

        // CPU
        let cpu = reading.cpu_load;
        let cpu_big = if !loaded {
            "…".to_string()
        } else {
            cpu.map_or_else(|| "—".to_string(), |v| format!("{v:.0}"))
        };
        let cpu_clock = reading.cpu_mhz.map_or_else(
            || "—".to_string(),
            |mhz| format!("{:.1} GHz", mhz as f32 / 1000.0),
        );
        // Rows 1 to 3 are the three rings (same colours): load, busiest app, idle.
        // The busiest app's own name is the row label, so it is never cut short.
        let top_cpu = reading.cpu_procs.first();
        let cpu_rows: Vec<(String, String, Option<f32>)> = vec![
            row(
                "Load",
                cpu.map_or_else(|| "—".to_string(), |v| format!("{v:.0}%")),
                cpu.map(|v| v / 100.0),
            ),
            (
                top_cpu.map_or_else(|| "Busiest app".to_string(), |p| p.name.clone()),
                top_cpu.map_or_else(|| "—".to_string(), |p| pct_small(p.pct)),
                top_cpu.map(|p| p.pct / 100.0),
            ),
            row(
                "Idle",
                cpu.map_or_else(|| "—".to_string(), |v| format!("{:.0}%", 100.0 - v)),
                cpu.map(|v| (100.0 - v) / 100.0),
            ),
            row("Clock", cpu_clock, None),
        ];
        let cpu_layers: Vec<(f32, Hsla)> = vec![
            (cpu.unwrap_or(0.0) / 100.0, ring_green()),
            (top_cpu.map_or(0.0, |p| p.pct / 100.0), ring_red()),
            (cpu.map_or(0.0, |v| (100.0 - v) / 100.0), ring_blue()),
        ];

        // RAM
        let total = reading.ram_total_mb;
        let free = reading.ram_free_mb;
        let used = total.saturating_sub(free);
        let ram_frac = if total > 0 {
            used as f32 / total as f32
        } else {
            0.0
        };
        let low = loaded && total > 0 && free < 800;
        let ram_color = if low { amber() } else { purple() };
        let ram_big = if loaded && total > 0 {
            format!("{:.0}", ram_frac * 100.0)
        } else {
            "…".to_string()
        };
        // Rows 1 to 3 are the three rings (same colours): used, free, biggest app.
        // The biggest app's own name is the row label, so it is never cut short.
        let ram_rows: Vec<(String, String, Option<f32>)> = if total > 0 {
            vec![
                row("Used", mb_text(used), Some(ram_frac)),
                row("Free", mb_text(free), Some(free as f32 / total as f32)),
                (
                    reading
                        .procs
                        .first()
                        .map_or_else(|| "Biggest app".to_string(), |p| p.name.clone()),
                    reading
                        .procs
                        .first()
                        .map_or_else(|| "—".to_string(), |p| mb_text(p.mb)),
                    reading
                        .procs
                        .first()
                        .map(|p| p.mb as f32 / total as f32),
                ),
                row("Total", mb_text(total), None),
            ]
        } else {
            vec![
                row("Used", "—".to_string(), None),
                row("Free", "—".to_string(), None),
                row("Biggest app", "—".to_string(), None),
                row("Total", "—".to_string(), None),
            ]
        };
        let ram_layers: Vec<(f32, Hsla)> = vec![
            (ram_frac, ring_green()),
            (
                if total > 0 { free as f32 / total as f32 } else { 0.0 },
                ring_red(),
            ),
            (
                match (reading.procs.first(), total) {
                    (Some(p), t) if t > 0 => p.mb as f32 / t as f32,
                    _ => 0.0,
                },
                ring_blue(),
            ),
        ];
        let gpu_badge = match temp {
            None => "—",
            Some(t) if t < 60.0 => "Cool",
            Some(t) if t < 80.0 => "Warm",
            Some(_) => "Hot",
        }
        .to_string();
        let cpu_badge = match cpu {
            None => "—",
            Some(v) if v < 25.0 => "Light",
            Some(v) if v < 70.0 => "Active",
            Some(_) => "Heavy",
        }
        .to_string();
        let ram_badge = String::from(if !loaded || total == 0 {
            "—"
        } else if low {
            "Low"
        } else {
            "Healthy"
        });
        let clean_note = self.clean_note.clone();
        let ram_extra = div()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("clean-ram")
                            .primary()
                            .loading(self.cleaning)
                            .label(if self.cleaning { "Cleaning…" } else { "Clean RAM" })
                            .disabled(self.cleaning)
                            .on_click(cx.listener(|view, _, _, cx| view.clean_ram(cx))),
                    )
                    .when_some(clean_note, |this, (error, message)| {
                        this.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .whitespace_normal()
                                .text_color(if error { red() } else { green() })
                                .child(message),
                        )
                    }),
            );

        div()
            .h_flex()
            .items_stretch()
            .gap_4()
            .when(compact, |this| this.flex_col())
            .child(hero(
                "GPU TEMPERATURE",
                gpu_badge,
                gpu_big,
                "°C",
                gpu_rows,
                gpu_layers,
                gpu_color,
                muted,
                card_bg,
                card_border,
                spark(&self.gpu_hist, 100.0, ring_pink(), ring_pink(), 26.0),
            ))
            .child(hero(
                "CPU LOAD",
                cpu_badge,
                cpu_big,
                "%",
                cpu_rows,
                cpu_layers,
                blue(),
                muted,
                card_bg,
                card_border,
                spark(&self.cpu_hist, 100.0, ring_pink(), ring_pink(), 26.0),
            ))
            .child(hero(
                "MEMORY USED",
                ram_badge,
                ram_big,
                "%",
                ram_rows,
                ram_layers,
                ram_color,
                muted,
                card_bg,
                card_border,
                ram_extra,
            ))
    }

    fn display_card(&self, reading: &Reading, loaded: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let idle_bg = alpha(cx.theme().muted, 0.3);
        let hover_bg = alpha(cx.theme().muted, 0.55);
        let active_color = solid(PowerMode::Balanced);
        let display = reading.display.clone();
        let rates: Vec<u32> = display
            .as_ref()
            .map(|d| d.rates.iter().copied().take(RATE_IDS.len()).collect())
            .unwrap_or_default();
        let current = display.as_ref().map_or(0, |d| d.current);
        let lowest = rates.first().copied().unwrap_or(0);
        let highest = rates.last().copied().unwrap_or(0);
        let cards: Vec<_> = rates
            .iter()
            .enumerate()
            .map(|(i, &hz)| {
                let active = current.abs_diff(hz) <= 1;
                let sub = if rates.len() > 1 && hz == lowest {
                    "Saves battery"
                } else if rates.len() > 1 && hz == highest {
                    "Smoothest"
                } else {
                    "Balanced"
                };
                div()
                    .id(RATE_IDS[i])
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .p_4()
                    .rounded_xl()
                    .border_1()
                    .cursor_pointer()
                    .border_color(if active { active_color } else { border })
                    .bg(if active { active_color } else { idle_bg })
                    .when(!active, |this| this.hover(move |style| style.bg(hover_bg)))
                    .on_click(cx.listener(move |view, _, _, cx| view.set_rate(hz, cx)))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if active {
                                        white(1.0)
                                    } else {
                                        cx.theme().foreground
                                    })
                                    .whitespace_nowrap()
                                    .child(format!("{hz} Hz")),
                            )
                            .child(radio(active, muted)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if active { white(0.85) } else { muted })
                            .whitespace_nowrap()
                            .child(sub),
                    )
            })
            .collect();
        let empty = cards.is_empty();
        card!(cx)
            .flex_1()
            .child(heading("Display"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child("Refresh rate of your main screen. A lower rate saves battery."),
            )
            .child(div().h_flex().items_stretch().gap_3().children(cards))
            .when(empty, |this| {
                this.child(div().text_color(muted).child(if loaded {
                    "— refresh rate not reported"
                } else {
                    "Reading display…"
                }))
            })
            .when_some(self.rate_note.clone(), |this, (error, message)| {
                this.child(Self::feedback(error, message, cx))
            })
    }

    fn network_card(&self, loaded: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let max = self.net_hist.iter().copied().fold(100_000.0_f32, f32::max);
        let waiting = loaded && self.net_down.is_none();
        card!(cx)
            .flex_1()
            .child(heading("Network"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("All adapters together (Wi-Fi, USB tethering, cable)."),
            )
            .child(
                div()
                    .h_flex()
                    .gap_4()
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().text_color(muted).child("↓ Download"))
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(blue())
                                    .whitespace_nowrap()
                                    .child(speed_text(self.net_down)),
                            ),
                    )
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().text_color(muted).child("↑ Upload"))
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(green())
                                    .whitespace_nowrap()
                                    .child(speed_text(self.net_up)),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(
                        format!(
                            "DOWNLOAD · LAST 2 MINUTES · PEAK {}",
                            speed_text(Some(self.net_hist.iter().copied().fold(0.0_f32, f32::max)))
                        ),
                    ))
                    .child(spark(&self.net_hist, max, blue(), pink(), 70.0))
                    .child(
                        div()
                            .h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(muted)
                            .child("2 min ago")
                            .child("1 min ago")
                            .child("now"),
                    ),
            )
            .when(waiting, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Measuring… the speed appears after the second reading."),
                )
            })
    }

    fn disks_card(&self, reading: &Reading, loaded: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let low_c = reading
            .disks
            .iter()
            .any(|d| d.letter == 'C' && (d.free_gb < 20.0 || d.free_gb / d.total_gb < 0.1));
        let rows: Vec<_> = reading
            .disks
            .iter()
            .map(|disk| {
                let free_frac = if disk.total_gb > 0.0 {
                    disk.free_gb / disk.total_gb
                } else {
                    0.0
                };
                let color = if disk.free_gb < 15.0 || free_frac < 0.08 {
                    red()
                } else if free_frac < 0.2 {
                    amber()
                } else {
                    green()
                };
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .h_flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{}:", disk.letter)),
                            )
                            .child(
                                div()
                                    .text_color(muted)
                                    .whitespace_nowrap()
                                    .child(format!(
                                        "{:.0} GB free of {:.0} GB",
                                        disk.free_gb, disk.total_gb
                                    )),
                            ),
                    )
                    .child(bar(1.0 - free_frac, color, 6.0, alpha(muted, 0.25)))
            })
            .collect();
        let empty = rows.is_empty();
        card!(cx)
            .flex_1()
            .child(heading("Storage"))
            .children(rows)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("clean-temp")
                            .primary()
                            .loading(self.temp_busy)
                            .label(if self.temp_busy {
                                "Cleaning…"
                            } else {
                                "Clean temp files"
                            })
                            .disabled(self.temp_busy)
                            .on_click(cx.listener(|view, _, _, cx| view.clean_temp(cx))),
                    )
                    .when_some(self.temp_note.clone(), |this, (error, message)| {
                        this.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .whitespace_normal()
                                .text_color(if error { red() } else { green() })
                                .child(message),
                        )
                    }),
            )
            .when(empty, |this| {
                this.child(div().text_color(muted).child(if loaded {
                    "No drives reported."
                } else {
                    "Reading drives…"
                }))
            })
            .when(low_c, |this| {
                this.child(div().h_flex().child(chip(
                    "Low space on C: · clean up or move files".to_string(),
                    amber(),
                    cx,
                )))
            })
    }

    fn procs_card(&self, reading: &Reading, loaded: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let max = reading.procs.first().map_or(1, |p| p.mb).max(1) as f32;
        let rows: Vec<_> = reading
            .procs
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let name = if item.count > 1 {
                    format!("{} ×{}", item.name, item.count)
                } else {
                    item.name.clone()
                };
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(div().size_2().flex_shrink_0().rounded_full().bg(palette(i)))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().whitespace_nowrap().child(name))
                            .child(bar(item.mb as f32 / max, palette(i), 4.0, alpha(muted, 0.25))),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .text_right()
                            .text_color(muted)
                            .whitespace_nowrap()
                            .child(mb_text(item.mb)),
                    )
            })
            .collect();
        let empty = rows.is_empty();
        card!(cx)
            .flex_1()
            .child(heading("Top programs by memory"))
            .children(rows)
            .when(empty, |this| {
                this.child(div().text_color(muted).child(if loaded {
                    "No programs listed."
                } else {
                    "Reading programs…"
                }))
            })
    }

    /// Busiest programs by CPU use, like the CPU column of Task Manager.
    fn cpu_apps_card(&self, reading: &Reading, loaded: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        // Bars are scaled to the busiest program (at least 10%), so small values stay readable.
        let top = reading.cpu_procs.first().map_or(10.0, |p| p.pct).max(10.0);
        let rows: Vec<_> = reading
            .cpu_procs
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let name = if item.count > 1 {
                    format!("{} ×{}", item.name, item.count)
                } else {
                    item.name.clone()
                };
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(div().size_2().flex_shrink_0().rounded_full().bg(palette(i)))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().whitespace_nowrap().child(name))
                            .child(bar(item.pct / top, palette(i), 4.0, alpha(muted, 0.25))),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_color(muted)
                            .whitespace_nowrap()
                            .child(pct_small(item.pct)),
                    )
            })
            .collect();
        let empty = rows.is_empty();
        card!(cx)
            .flex_1()
            .child(heading("Top programs by CPU"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child("Share of the whole CPU, like Task Manager. Measured over one second."),
            )
            .children(rows)
            .when(empty, |this| {
                this.child(div().text_color(muted).child(if loaded {
                    "Nothing is using the CPU right now."
                } else {
                    "Reading programs…"
                }))
            })
    }

    fn advanced_card(&self, reading: &Reading, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let gpu = reading.gpu.clone();
        let open = self.laptop_adv;
        let s = &self.snapshot;
        let dash = |text: Option<String>| text.unwrap_or_else(|| "—".to_string());
        let clocks = gpu.as_ref().and_then(|g| match (g.clock_core, g.clock_mem) {
            (Some(core), Some(mem)) => Some(format!("{core:.0} / {mem:.0} MHz")),
            _ => None,
        });
        let vram = gpu.as_ref().and_then(|g| match (g.vram_used_mb, g.vram_total_mb) {
            (Some(used), Some(total)) => {
                Some(format!("{:.1} of {:.1} GB", used / 1024.0, total / 1024.0))
            }
            _ => None,
        });
        card!(cx)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(heading("Advanced details"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child("GPU limits and clocks, battery numbers, sensors this laptop does not report"),
                            ),
                    )
                    .child(
                        Button::new("laptop-adv")
                            .ghost()
                            .flex_shrink_0()
                            .label(if open { "Hide" } else { "Show" })
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.laptop_adv = !view.laptop_adv;
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |this| {
                this.child(Self::detail(
                    "GPU power now / limit",
                    format!(
                        "{} / {}",
                        watts(gpu.as_ref().and_then(|g| g.power)),
                        watts(gpu.as_ref().and_then(|g| g.power_limit))
                    ),
                    cx,
                ))
                .child(Self::detail("GPU clocks (core / memory)", dash(clocks), cx))
                .child(Self::detail("GPU video memory", dash(vram), cx))
                .child(Self::detail(
                    "GPU slows down at about",
                    "97 °C (from your sensor report)".to_string(),
                    cx,
                ))
                .child(Self::detail(
                    "Battery voltage",
                    if self.loaded { s.voltage.clone() } else { "—".into() },
                    cx,
                ))
                .child(Self::detail(
                    "Battery power draw / input",
                    if self.loaded { s.watts.clone() } else { "—".into() },
                    cx,
                ))
                .child(Self::detail(
                    "Battery stored energy",
                    if self.loaded { s.energy.clone() } else { "—".into() },
                    cx,
                ))
                .child(Self::detail("CPU temperature", "— not reported".to_string(), cx))
                .child(Self::detail("Fan speed", "— not reported".to_string(), cx))
            })
    }

    /// Rounded one-line summary at the very bottom.
    fn status_line(&self, reading: &Reading, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut parts: Vec<String> = Vec::new();
        if let Some(mode) = reading.mode {
            parts.push(mode.label().to_string());
        }
        if let Some(display) = &reading.display {
            parts.push(format!("{} Hz", display.current));
        }
        if let Some(temp) = reading.gpu.as_ref().and_then(|gpu| gpu.temp) {
            parts.push(format!("GPU {temp:.0} °C"));
        }
        if self.loaded {
            if let Some(cap) = self.snapshot.capacity {
                parts.push(format!("Battery {cap}%"));
            }
        }
        let text = if parts.is_empty() {
            "Waiting for the first reading…".to_string()
        } else {
            parts.join(" · ")
        };
        div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().border)
            .bg(alpha(cx.theme().muted, 0.3))
            .child(div().size_2().flex_shrink_0().rounded_full().bg(green()))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_nowrap()
                    .child(text),
            )
    }

    /// Thin strip at the bottom, like OMEN Space: RAM, main disk, battery.
    fn bottom_strip(&self, reading: &Reading, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let total = reading.ram_total_mb;
        let used = total.saturating_sub(reading.ram_free_mb);
        let ram_frac = if total > 0 {
            used as f32 / total as f32
        } else {
            0.0
        };
        let ram_text = if total > 0 {
            format!("{} / {}", mb_text(used), mb_text(total))
        } else {
            "—".to_string()
        };
        let disk = reading
            .disks
            .iter()
            .find(|d| d.letter == 'C')
            .or_else(|| reading.disks.first());
        let (disk_label, disk_text, disk_frac) = match disk {
            Some(d) if d.total_gb > 0.0 => (
                if d.letter == 'C' { "Disk C:" } else { "Disk" },
                format!("{:.0} / {:.0} GB used", d.total_gb - d.free_gb, d.total_gb),
                1.0 - d.free_gb / d.total_gb,
            ),
            _ => ("Disk C:", "—".to_string(), 0.0),
        };
        let s = &self.snapshot;
        let battery_text = match (self.loaded, s.capacity) {
            (true, Some(cap)) => format!("{cap}% · {}", s.status),
            _ => "—".to_string(),
        };
        let battery_frac = s.capacity.map_or(0.0, |c| c as f32 / 100.0);
        let item = |label: &'static str, value: String, frac: f32, color: Hsla| {
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .h_flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_nowrap()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_nowrap()
                                .child(value),
                        ),
                )
                .child(bar(frac, color, 5.0, alpha(muted, 0.25)))
        };
        div()
            .h_flex()
            .items_center()
            .gap_5()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(border)
            .bg(alpha(cx.theme().muted, 0.3))
            .when(compact, |this| this.flex_col().items_stretch().p_4())
            .child(item("RAM", ram_text, ram_frac, purple()))
            .child(item(disk_label, disk_text, disk_frac, amber()))
            .child(item("Battery", battery_text, battery_frac, green()))
    }
}
