//! Omen Home (stages S6, S7, S12): rings for CPU heat, GPU heat and fan speed, the control card (modes, fan quick row,
//! power gain in steps of 5 W), the lighting row, two detail cards and Ohman's footer. The texts and the colour rules come
//! from Ohman's own non-egui code (`ohman_rs::ui::home`), so they match the standalone app.
//! Everything comes from `host::Snap`; the controls go through host.rs and the engine's own calls.

use super::host::{self, Snap, State};
use crate::Dashboard;
use crate::insights::{alpha, amber, blue, green};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, checkbox::Checkbox, progress::ProgressCircle};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::engine::settings::GpuLevel;
use ohman_rs::ui::home as oh;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn red() -> Hsla {
    hsla(0.0, 0.72, 0.6, 1.0)
}

/// Which fan the Fans ring shows on Home: 0 = fan 1, 1 = fan 2 (the arrow button on the card flips it).
static FAN_SHOWN: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
#[derive(Default)]
struct SysTime {
    year: u16,
    month: u16,
    weekday: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(t: *mut SysTime);
}

/// The clock time of the last heartbeat (now minus its age), "HH:MM:SS", for Ohman's footer line.
fn clock_ago(age: f64) -> String {
    let mut t = SysTime::default();
    unsafe { GetLocalTime(&mut t) };
    let now = t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64;
    let at = (now - age.max(0.0).round() as i64).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", at / 3600, (at / 60) % 60, at % 60)
}

/// The accent follows the performance mode like Ohman's: Eco green, Balanced blue, Performance orange.
fn accent(mode: i32) -> Hsla {
    match mode {
        0 => green(),
        2 => hsla(15.0 / 360.0, 0.75, 0.52, 1.0),
        _ => blue(),
    }
}

/// Ohman's TempBrush rule: at or above the guard's CPU limit red, at or above the profile's warn level amber. Grey with no reading.
fn heat(t: f64, hot: i32, warn: i32) -> Hsla {
    if t.is_nan() {
        return hsla(0.0, 0.0, 0.5, 1.0);
    }
    match oh::temp_level(t, hot, warn) {
        oh::TempLevel::Normal => green(),
        oh::TempLevel::Warn => amber(),
        oh::TempLevel::Danger => red(),
    }
}

fn num(x: f64, unit: &str) -> String {
    if x.is_nan() { "\u{2014}".to_string() } else { format!("{}{unit}", oh::r0(x)) }
}

/// "CPU · 12% · 3.4 GHz" + " · 25 W" + " · why" without the leading word and separator.
fn tidy(s: String) -> String {
    let t = s.trim_start_matches(" \u{b7} ").to_string();
    if t.is_empty() { "\u{2014}".to_string() } else { t }
}

/// One detail line of a live card: label on the left, value on the right, and a thin bar under it when the value has a share (0 to 1).
struct StatRow {
    label: &'static str,
    value: String,
    frac: Option<f32>,
    color: Hsla,
}

fn dash() -> String {
    "\u{2014}".to_string()
}

fn stat_row(r: StatRow, cx: &Context<Dashboard>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    div()
        .v_flex()
        .w_full()
        .gap_1()
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_xs().text_color(muted).whitespace_nowrap().child(r.label))
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().child(r.value)),
        )
        .child(match r.frac {
            Some(f) => div()
                .w_full()
                .h(px(3.))
                .rounded_full()
                .bg(alpha(muted, 0.22))
                .child(div().h(px(3.)).w(relative(f.clamp(0.0, 1.0))).rounded_full().bg(r.color))
                .into_any_element(),
            None => div().w_full().h(px(3.)).rounded_full().bg(alpha(muted, 0.08)).into_any_element(),
        })
}

/// A live card (CPU, GPU, Fans): state-coloured top edge, title, ring with the big number and its unit, a state badge,
/// then four detail rows. Same width, padding and ring size for all three, so they line up.
fn ring_card(
    id: &'static str,
    title: &'static str,
    unit: String,
    value: f32,
    color: Hsla,
    center: String,
    badge: (String, Hsla),
    rows: Vec<StatRow>,
    note: Option<String>,
    switch: Option<AnyElement>,
    cx: &Context<Dashboard>,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let (badge_text, badge_color) = badge;
    div()
        .relative()
        .v_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_3()
        .p_5()
        .rounded_sm()
        .border_1()
        .border_color(alpha(color, 0.4))
        .bg(alpha(cx.theme().muted, 0.3))
        // thin edge in the state colour (green, amber or red)
        .child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(color))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(div().size_2().rounded_full().bg(color))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(title)),
        )
        .child(
            ProgressCircle::new(id)
                .value(value)
                .with_size(px(120.))
                .color(color)
                .child(
                    div()
                        .v_flex()
                        .items_center()
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).whitespace_nowrap().child(center))
                        .child(div().text_size(px(9.)).text_color(muted).whitespace_nowrap().child(unit)),
                ),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(alpha(badge_color, 0.5))
                .bg(alpha(badge_color, 0.15))
                .child(div().size_1p5().rounded_full().bg(badge_color))
                .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(badge_color).whitespace_nowrap().child(badge_text)),
        )
        .child(div().w_full().h(px(1.)).bg(cx.theme().border))
        .child(div().v_flex().w_full().gap_2().children(rows.into_iter().map(|r| stat_row(r, cx))))
        .when_some(note, |this, t| this.child(div().w_full().text_xs().text_color(muted).whitespace_normal().child(t)))
        // the small switch sits in the top right corner, so the three cards keep the same layout
        .when_some(switch, |this, s| this.child(div().absolute().top_2().right_2().child(s)))
}

fn detail_card(title: &'static str, cx: &Context<Dashboard>) -> Div {
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_3()
        .p_5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(alpha(cx.theme().muted, 0.3))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

fn banner(text: String, color: Hsla) -> Div {
    div()
        .w_full()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(color)
        .bg(alpha(color, 0.12))
        .text_xs()
        .whitespace_normal()
        .child(text)
}

impl Dashboard {
    pub(crate) fn omen_home(&self, snap: &Snap, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let st = snap.status.clone().unwrap_or_default();
        let ex = snap.extra.clone();
        let s = snap.sensors.clone();
        let (cpu_t, gpu_t, cpu_w, gpu_asleep) = match &s {
            Some(x) => (x.cpu_temp, x.gpu_temp, x.cpu_watts, x.gpu_asleep),
            None => (f64::NAN, f64::NAN, f64::NAN, false),
        };
        let ceiling = st.fan_ceiling.max(1) as f32;
        // the arrow on the Fans card picks which fan the ring shows (only when the laptop has two); rpm1 is the shown fan, rpm2 the other
        let two_fans = st.fan_count >= 2;
        let shown = if two_fans { FAN_SHOWN.load(Ordering::Relaxed) % 2 } else { 0 };
        let (rpm1, rpm2, fan_pct, other_pct) = match snap.fans {
            Some(f) => {
                let (a, b) = if shown == 0 { (f[0], f[1]) } else { (f[1], f[0]) };
                let top = if two_fans { a as f32 } else { f[0].max(f[1]) as f32 };
                (
                    format!("{}", a * 100),
                    format!("{}", b * 100),
                    (top / ceiling * 100.0).clamp(0.0, 100.0),
                    (b as f32 / ceiling * 100.0).clamp(0.0, 100.0),
                )
            }
            None => ("\u{2014}".to_string(), "\u{2014}".to_string(), 0.0, 0.0),
        };
        let fan_color = if fan_pct < 60.0 { green() } else if fan_pct < 85.0 { amber() } else { red() };
        let (hot, warn) = (ex.guard_cpu_hot, ex.warn_at);

        // captions: Ohman's own text builders
        let (cpu_sub, pl_text) = match &s {
            Some(x) => {
                let (head, watts, tail) = oh::cpu_caption(x);
                let h = head.strip_prefix("CPU").unwrap_or("").to_string();
                (tidy(format!("{h}{watts}{tail}")), oh::power_limits(x.pl1, x.pl2))
            }
            None => ("\u{2014}".to_string(), None),
        };
        let gpu_sub = if gpu_asleep {
            "Asleep (idle, last reading shown)".to_string()
        } else {
            match &s {
                Some(x) => tidy(oh::gpu_caption(x).strip_prefix("GPU").unwrap_or("").to_string()),
                None => "\u{2014}".to_string(),
            }
        };
        // ---- rows, badges and bars for the three live cards
        let chassis_c = if oh::show_chassis(ex.chassis_now, ex.use_chassis) { Some(ex.chassis_now) } else { None };
        let temp_badge = |t: f64| -> (String, Hsla) {
            if t.is_nan() {
                return ("No reading".to_string(), heat(t, hot, warn));
            }
            match oh::temp_level(t, hot, warn) {
                oh::TempLevel::Normal => ("Cool".to_string(), green()),
                oh::TempLevel::Warn => ("Warm".to_string(), amber()),
                oh::TempLevel::Danger => ("Hot".to_string(), red()),
            }
        };
        let headroom = |t: f64| -> StatRow {
            let c = heat(t, hot, warn);
            if t.is_nan() {
                StatRow { label: "Headroom", value: dash(), frac: None, color: c }
            } else {
                StatRow {
                    label: "Headroom",
                    value: format!("{} \u{b0}C to limit", (hot as f64 - t).round().max(0.0) as i64),
                    frac: Some((t / hot.max(1) as f64) as f32),
                    color: c,
                }
            }
        };
        let chassis_row = |label: &'static str| -> StatRow {
            match chassis_c {
                Some(c) => StatRow {
                    label,
                    value: format!("{c}\u{b0}C"),
                    frac: Some(c as f32 / ex.guard_chassis_hot.max(1) as f32),
                    color: heat(c as f64, ex.guard_chassis_hot, ex.guard_chassis_hot - 8),
                },
                None => StatRow { label, value: dash(), frac: None, color: muted },
            }
        };
        let budget = (st.base_tdp as f64 + st.gain_max as f64).max(1.0);
        let rpm_txt = |s: &str| if s == "\u{2014}" { dash() } else { format!("{s} rpm") };
        let fan_col = |p: f32| if p < 60.0 { green() } else if p < 85.0 { amber() } else { red() };
        let fan_mode = match snap.fan_choice {
            0 => "Auto",
            1 => "Max",
            2 => "Curve",
            _ => "Manual",
        };
        let fan_badge = if snap.fans.is_none() {
            ("No reading".to_string(), fan_color)
        } else if fan_pct < 35.0 {
            ("Quiet".to_string(), fan_color)
        } else if fan_pct < 60.0 {
            ("Normal".to_string(), fan_color)
        } else if fan_pct < 85.0 {
            ("Loud".to_string(), fan_color)
        } else {
            ("Max".to_string(), fan_color)
        };
        let cpu_rows = vec![
            headroom(cpu_t),
            StatRow { label: "Load \u{b7} clock", value: cpu_sub, frac: None, color: muted },
            StatRow {
                label: "Power",
                value: num(cpu_w, " W"),
                frac: if cpu_w.is_nan() { None } else { Some((cpu_w / budget) as f32) },
                color: accent(snap.mode_index),
            },
            StatRow { label: "Limits", value: pl_text.unwrap_or_else(dash), frac: None, color: muted },
        ];
        let gpu_rows = vec![
            headroom(gpu_t),
            StatRow { label: "Load \u{b7} power", value: gpu_sub, frac: None, color: muted },
            StatRow { label: "State", value: if gpu_asleep { "Asleep".to_string() } else { "Awake".to_string() }, frac: None, color: muted },
            chassis_row("Chassis"),
        ];
        let fan_label = if !two_fans { "Fan" } else if shown == 0 { "Fan 1" } else { "Fan 2" };
        let other_label = if shown == 0 { "Fan 2" } else { "Fan 1" };
        let fan_rows = vec![
            StatRow { label: fan_label, value: rpm_txt(&rpm1), frac: Some(fan_pct / 100.0), color: fan_color },
            if two_fans {
                StatRow { label: other_label, value: rpm_txt(&rpm2), frac: Some(other_pct / 100.0), color: fan_col(other_pct) }
            } else {
                chassis_row("Chassis")
            },
            StatRow { label: "Top speed", value: format!("{} rpm", st.fan_ceiling.max(0) * 100), frac: None, color: muted },
            StatRow { label: "Control", value: fan_mode.to_string(), frac: None, color: muted },
        ];
        let fan_switch = two_fans.then(|| {
            Button::new("omen-fan-switch")
                .ghost()
                .small()
                .icon(IconName::ArrowLeftRight)
                .on_click(cx.listener(|_, _, _, cx| {
                    FAN_SHOWN.fetch_xor(1, Ordering::Relaxed);
                    cx.notify();
                }))
                .into_any_element()
        });

        let active = snap.state == State::Active;
        let mode_idx = snap.mode_index;
        let acc = accent(mode_idx);

        // ---- header status: GPU power level or the budget, then the ambient temperature
        let chassis = if oh::show_chassis(ex.chassis_now, ex.use_chassis) { Some(ex.chassis_now) } else { None };
        let status_line = oh::home_status(ex.has_gpu_power, GpuLevel::from_int(ex.gpu_level), st.power_gain, snap.tdp, chassis);

        // ---- banners: unsupported board / BIOS unavailable, first on this board, the engine's last message
        let err = oh::error_banner(st.bios_ok, st.read_only, false, st.desktop, &st.board, &st.last_error);
        let first_here = active && !ex.verified && !ex.info_dismissed && st.bios_ok && !st.read_only;
        let toast = snap.toast.as_ref().filter(|t| t.2.elapsed() < Duration::from_secs(6)).map(|t| (t.0.clone(), t.1));
        // Ohman's blue driver note (only boards that gain from the driver, only while it is missing; Not now closes it for this version)
        let drv_nudge = if active { ex.driver_nudge.clone() } else { None };
        let drv_pending = ex.driver_pending;

        // ---- control card
        let control = if active {
            let mut modes = div().h_flex().items_start().gap_3();
            let captions = ["Quiet and cool", "Everyday balance", "Full speed for games"];
            // the highest refresh rate of the screen (144 Hz when it has it), for the Performance tick box
            let hz_high = snap.set.hz_rates.iter().copied().find(|r| *r == 144).or_else(|| snap.set.hz_rates.last().copied()).unwrap_or(144);
            for (i, name) in ["Eco", "Balanced", "Performance"].into_iter().enumerate() {
                let id = ["omen-mode-0", "omen-mode-1", "omen-mode-2"][i];
                let b = if mode_idx == i as i32 { Button::new(id).primary() } else { Button::new(id).outline() };
                let mut col = div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(b.label(name).w_full().on_click(cx.listener(move |_, _, _, cx| {
                        host::set_mode(i as i32);
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(muted).child(captions[i]));
                // The screen refresh rate that goes with the mode: the same two tick boxes the Alt + + shortcut uses (both on by default).
                let tick = match i {
                    0 => Some((self.eff_hz, "Switch screen to 60 Hz".to_string(), "omen-hz-eco")),
                    2 => Some((self.perf_hz, format!("Switch screen to {hz_high} Hz"), "omen-hz-perf")),
                    _ => None,
                };
                if let Some((on, label, tid)) = tick {
                    col = col.child(Checkbox::new(tid).text_xs().checked(on).label(label).on_click(cx.listener(move |view, checked, _, cx| {
                        if i == 0 {
                            view.eff_hz = *checked;
                        } else {
                            view.perf_hz = *checked;
                        }
                        hp_charge_limit_desktop::system::save_rate_ticks(view.eff_hz, view.perf_hz);
                        cx.notify();
                    })));
                }
                modes = modes.child(col);
            }
            // fan quick row: Auto / Max / Manual (the curve lives on the Fans tab)
            let fc = snap.fan_choice;
            let mut fans = div().h_flex().gap_2().flex_wrap();
            for (label, id, choice) in [("Auto", "omen-q-auto", 0), ("Max", "omen-q-max", 1), ("Manual", "omen-q-man", 3)] {
                let on = fc == choice;
                let b = if on { Button::new(id).primary() } else { Button::new(id).outline() };
                fans = fans.child(b.label(label).on_click(cx.listener(move |_, _, _, cx| {
                    host::set_fan_choice(choice);
                    cx.notify();
                })));
            }
            fans = fans.when(fc == 2, |d| d.child(div().text_xs().text_color(muted).child("Curve is on (Fans tab)")));
            // power gain: Ohman's slider, 0 .. max in steps of 5 W
            let gain = snap.gain;
            let gmax = st.gain_max.max(0);
            let gain_row = super::fans::gain_slider(gain, gmax, cx);
            detail_card("Mode, fans and power", cx)
                .border_color(acc)
                .child(modes)
                .child(div().text_xs().text_color(muted).child("Quick switch: press Alt + + to change the mode."))
                .child(div().h_flex().items_center().gap_3().flex_wrap().child(div().text_color(muted).child("Fans")).child(fans))
                .when(st.power_gain, |this| {
                    this.child(
                        div()
                            .v_flex()
                            .gap_2()
                            .child(
                                div()
                                    .h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().text_color(muted).child("Power gain (watts above the base)"))
                                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("+{gain} W"))),
                            )
                            .child(gain_row),
                    )
                })
        } else if snap.state == State::ReadOnly {
            detail_card("Control", cx)
                .child(
                    div()
                        .text_color(muted)
                        .whitespace_normal()
                        .child("Omen is read-only. Take control to change modes and power. This starts the Omen engine: it applies Omen's saved settings (a fresh start is Balanced, fans Auto) and turns off OMEN Gaming Hub's background tasks. The kill switch undoes it."),
                )
                .child(
                    Button::new("omen-arm")
                        .primary()
                        .icon(IconName::Play)
                        .label("Take control")
                        .on_click(cx.listener(|_, _, _, cx| {
                            host::arm();
                            cx.notify();
                        })),
                )
        } else {
            detail_card("Control", cx).child(div().text_color(muted).child("Please wait\u{2026}"))
        };

        // The keyboard lighting card was removed from Home (the Lighting tab is still there). Quick clean sits here instead.

        let rings = div()
            .h_flex()
            .items_stretch()
            .gap_4()
            .when(compact, |this| this.flex_col())
            .child(ring_card(
                "omen-cpu",
                "CPU",
                "TEMPERATURE".to_string(),
                if cpu_t.is_nan() { 0.0 } else { cpu_t as f32 },
                heat(cpu_t, hot, warn),
                num(cpu_t, "\u{b0}C"),
                temp_badge(cpu_t),
                cpu_rows,
                None,
                None,
                cx,
            ))
            .child(ring_card(
                "omen-gpu",
                "GPU",
                "TEMPERATURE".to_string(),
                if gpu_t.is_nan() { 0.0 } else { gpu_t as f32 },
                heat(gpu_t, hot, warn),
                num(gpu_t, "\u{b0}C"),
                temp_badge(gpu_t),
                gpu_rows,
                None,
                None,
                cx,
            ))
            .child(ring_card(
                "omen-fan",
                "Fans",
                if two_fans { format!("RPM \u{b7} FAN {}", shown + 1) } else { "RPM".to_string() },
                fan_pct,
                fan_color,
                rpm1,
                fan_badge,
                fan_rows,
                None,
                fan_switch,
                cx,
            ));

        let power_text = if st.power_gain {
            format!("{} W base \u{b7} gain up to +{} W", st.base_tdp, st.gain_max)
        } else {
            "Not offered on this board".to_string()
        };
        let mode_text = if snap.mode_name.is_empty() {
            "\u{2014}".to_string()
        } else if active {
            snap.mode_name.clone()
        } else {
            format!("{} (saved, not applied)", snap.mode_name)
        };

        let laptop = detail_card("Laptop", cx)
            .child(Self::detail("Model", if st.model.is_empty() { "\u{2014}".into() } else { st.model.clone() }, cx))
            .child(Self::detail("Board", st.board.clone(), cx))
            .child(Self::detail("Profile", st.profile.clone(), cx))
            .child(Self::detail("Fans", format!("{}", st.fan_count.max(0)), cx))
            .child(Self::detail("Max fan flag", if st.max_flag_on { "On".into() } else { "Off".into() }, cx))
            .when(st.read_only, |this| this.child(Self::detail("Writes", "Off for this board (read-only)".into(), cx)));

        let power = detail_card("Power and temperatures", cx)
            .child(Self::detail("Mode", mode_text, cx))
            .child(Self::detail("Power budget", power_text, cx))
            .child(Self::detail("CPU power", num(cpu_w, " W"), cx))
            .child(Self::detail("Ambient", snap.ambient.map_or_else(|| "\u{2014}".to_string(), |a| format!("{a}\u{b0}C")), cx))
            .child(Self::detail(
                "Thermal guard",
                if st.guard_active {
                    format!("ON now (CPU {}\u{b0} / chassis {}\u{b0})", ex.guard_cpu_hot, ex.guard_chassis_hot)
                } else {
                    format!("Ready: acts at CPU {}\u{b0} or chassis {}\u{b0}", ex.guard_cpu_hot, ex.guard_chassis_hot)
                },
                cx,
            ));

        // ---- footer, Ohman's own rule
        let clock = ex.heartbeat_age.map(clock_ago).unwrap_or_default();
        let foot = oh::footer(&oh::FooterInput {
            demo: false,
            bios_ok: st.bios_ok,
            guard_active: st.guard_active,
            guard_chassis: ex.chassis_now,
            heartbeat_age: ex.heartbeat_age,
            heartbeat_clock: &clock,
            heartbeat_sec: ex.heartbeat_sec.max(1),
            short_model: &ex.short_model,
            fan_count: st.fan_count,
        });
        let dot = match foot.dot {
            oh::Dot::Ok => green(),
            oh::Dot::Warn => amber(),
            oh::Dot::Danger => red(),
        };
        let battery = s.as_ref().map(|x| oh::footer_right(x.battery_percent, x.on_battery)).unwrap_or_default();
        let footer = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().rounded_full().bg(dot))
                    .child(div().text_xs().text_color(if foot.text_danger { red() } else { muted }).child(foot.text.clone())),
            )
            .child(div().text_xs().text_color(muted).child(battery));

        div()
            .v_flex()
            .w_full()
            .gap_4()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Home"))
                    .child(div().text_sm().text_color(muted).child(status_line)),
            )
            .when_some(err, |this, t| this.child(banner(t, red())))
            .when(first_here, |this| {
                this.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(banner(oh::FIRST_HERE_NOTE.to_string(), amber())))
                        .child(Button::new("omen-info-ok").outline().label("Got it").on_click(cx.listener(|_, _, _, cx| {
                            host::dismiss_info();
                            cx.notify();
                        }))),
                )
            })
            .when_some(toast, |this, (m, is_err)| this.child(banner(m, if is_err { red() } else { acc })))
            .when_some(drv_nudge, |this, text| {
                let sub = if drv_pending {
                    "The driver is installed and waits for a restart"
                } else if text.starts_with("No CPU temperature") {
                    "Windows gives one fixed number for this CPU, so the fans hold a safe speed. The driver reads the real one."
                } else {
                    "Your firmware refuses fan levels through BIOS commands. The driver can set them. Nothing installs until you press Install."
                };
                this.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(banner(format!("{text}. {sub}"), blue()))
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(
                                    Button::new("omen-nudge-go")
                                        .primary()
                                        .label(if drv_pending { "Open Settings" } else { "Install driver" })
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            if drv_pending {
                                                super::page::SUB.store(3, Ordering::Relaxed);
                                            } else {
                                                host::run_any(|e| {
                                                    let e = e.clone();
                                                    std::thread::spawn(move || e.install_driver());
                                                });
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(Button::new("omen-nudge-no").outline().label("Not now").on_click(cx.listener(|_, _, _, cx| {
                                    host::run(|e| e.dismiss_driver_nudge());
                                    cx.notify();
                                }))),
                        ),
                )
            })
            .child(control)
            .child(rings)
            .child(self.quick_clean_card(cx))
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .gap_4()
                    .when(compact, |this| this.flex_col().items_stretch())
                    .child(laptop)
                    .child(power),
            )
            .child(footer)
            .child(div().text_xs().text_color(muted).whitespace_normal().child(if active {
                "Active: Omen controls modes, fans, power and lighting. \u{2014} = not reported."
            } else {
                "Read-only: nothing is written to your laptop. \u{2014} = not reported."
            }))
    }
}
