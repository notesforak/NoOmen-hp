//! Omen Benchmark page (stage S15), part 3: the page itself, in GPUI. After ohman-rs\src\ui\bench_page.rs + bench_page2.rs (egui, cannot
//! be reused). Every text, number and colour comes from Ohman's own plain-Rust code (bench_model.rs, bench_ink.rs, theme.rs); the
//! drawing pieces are in bench_ui.rs, the page state in bench_state.rs, the run controller in bench_ctl.rs.
//! States: First (no PresentMon yet), Ready, Waiting, Warming, Countdown, Measuring, Finishing, Result. The Runs and Share views are
//! in bench_views.rs. The benchmark only MEASURES (PresentMon + sensors); nothing here writes to the laptop.

use super::bench_ctl::Ctl;
use super::bench_state::{Pg, group, pg, sync};
use super::bench_ui::{PLOT, action_btn, chev, hs, link, mini_tile, mono_line, recent_bars, rule, series_chart, step_seg};
use super::bench_views;
use crate::Dashboard;
use crate::insights::alpha;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::bench::{Bench, BenchPhase, BenchRun, BenchView, MEASURE_NAMES, PresentMon, RunStore, WARM_NAMES};
use ohman_rs::engine::MODE_NAMES;
use ohman_rs::lighting::Rgb;
use ohman_rs::ui::bench_ink as ink;
use ohman_rs::ui::bench_model::{self as model, GRAPH_NAMES, GraphView, LiveCtx, SubTone, TileIn, TileVals};
use ohman_rs::ui::theme;
use std::cell::RefCell;
use std::sync::Arc;

thread_local! {
    static META_FOCUS: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
}

fn meta_focus(cx: &App) -> FocusHandle {
    META_FOCUS.with(|f| f.borrow_mut().get_or_insert_with(|| cx.focus_handle()).clone())
}

pub(super) fn card(cx: &Context<Dashboard>) -> Div {
    div().v_flex().w_full().gap_3().p_5().rounded_sm().border_1().border_color(cx.theme().border).bg(alpha(cx.theme().muted, 0.3))
}

fn d_or(x: f64) -> String {
    if x.is_nan() { "--".to_string() } else { ink::f0(x) }
}

impl Dashboard {
    /// The Benchmark sub-page (SUB 4) of the Omen tab.
    pub(super) fn omen_bench(&self, _snap: &super::host::Snap, _compact: bool, cx: &Context<Self>) -> AnyElement {
        let Some(ctl) = super::bench_ctl::get() else {
            return card(cx)
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Benchmark"))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child("The benchmark measures frame rate, temperatures, power and fans while a game runs. It needs Omen in control: open Home and press Take control first."),
                )
                .into_any_element();
        };
        sync(&ctl);
        let accent = theme::mode_color(ctl.engine.mode_index());
        let bench = ctl.bench.clone();
        let v = bench.snapshot();
        let idle = matches!(v.phase, BenchPhase::Idle | BenchPhase::Fetching);
        let mut p = pg();
        if !idle {
            p.commit_settings(Some(&ctl.engine));
            p.show_runs = false;
            p.shown = None;
            p.note.clear();
        }
        if p.shown.is_none() || p.show_runs {
            p.share_open = false;
        }
        if p.show_runs {
            return bench_views::runs_view(&mut p, &ctl, accent, cx);
        }
        if p.share_open {
            return bench_views::share_view(&mut p, &ctl, accent, cx);
        }
        let state = if !idle {
            format!("{:?}", v.phase)
        } else if p.shown.is_some() {
            "Result".to_string()
        } else if !bench.tool_ready() {
            "First".to_string()
        } else {
            "Ready".to_string()
        };
        if state != p.gi_for {
            p.gi_for = state.clone();
            let default0 = matches!(state.as_str(), "Result" | "Measuring" | "Finishing") || (state == "Ready" && p.last_run().is_some());
            p.gi = if default0 { 0 } else { 1 };
        }
        let waiting = v.phase == BenchPhase::Waiting;
        let dim = state == "Ready" && p.last_run().is_some();
        let data: Option<BenchRun> = if state == "Result" {
            let full = RunStore::full(p.shown.as_ref().unwrap());
            p.shown = Some(full.clone());
            Some(full)
        } else if dim {
            let full = RunStore::full(&p.last_run().unwrap());
            p.last_run = Some(full.clone());
            Some(full)
        } else {
            None
        };

        let head = header(&mut p, &state, &v, idle, accent);
        let steps = step_strip(&p, &bench, &state, &v, idle, accent, cx);
        let meta = (state == "Result").then(|| meta_line(&p, &ctl, cx));
        let board = board(&mut p, &ctl, &v, data.as_ref(), waiting, accent, cx);
        let bottom = bottom(&mut p, &ctl, &state, &v, accent, cx);
        div()
            .v_flex()
            .w_full()
            .max_w(px(780.))
            .mx_auto()
            .gap_4()
            .child(head)
            .child(steps)
            .when_some(meta, |d, m| d.child(m))
            .child(rule(cx))
            .child(div().w_full().when(dim, |d| d.opacity(0.55)).child(board))
            .child(bottom)
            .into_any_element()
    }
}

// ---------------------------------------------------------------- header and step strip

fn header(p: &mut Pg, state: &str, v: &BenchView, idle: bool, accent: Rgb) -> Div {
    let lr = p.last_run();
    let (title, status, dot): (String, String, Option<Rgb>) = if state == "Result" {
        let r = p.shown.as_ref().unwrap();
        let res = if r.res().is_empty() { String::new() } else { format!(" \u{b7} {}{}", r.res(), if r.hz > 0 { format!(" {} Hz", r.hz) } else { String::new() }) };
        (r.game.clone(), format!("{}{}", MODE_NAMES[r.mode_index.clamp(0, 2) as usize], res), Some(theme::mode_color(r.mode_index)))
    } else if v.phase == BenchPhase::Waiting {
        ("Benchmark".into(), "waiting for a game".into(), Some(accent))
    } else if !idle {
        let s = if v.paused {
            ("paused".to_string(), Some(ink::WARN))
        } else if v.phase == BenchPhase::Warming {
            (format!("warming up {}", ink::clock(v.warm_sec)), Some(accent))
        } else if v.phase == BenchPhase::Countdown {
            (format!("measuring in {}", v.count_left.ceil().max(1.0) as i64), Some(accent))
        } else {
            (format!("measuring \u{b7} {} left", ink::clock(v.measure_target as f64 - v.measured_sec)), Some(accent))
        };
        (v.game.clone(), s.0, s.1)
    } else if !p.note.is_empty() {
        ("Benchmark".into(), format!("ended \u{b7} {}", p.note), Some(ink::WARN))
    } else {
        ("Benchmark".into(), lr.as_ref().map_or("no runs yet".to_string(), |r| format!("last \u{b7} {}", r.game)), None)
    };
    let warn = dot == Some(ink::WARN);
    let tc = if warn { ink::WARN_TEXT } else { theme::STATUS };
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).min_w_0().child(title))
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .child(div().font_family(crate::theme::current().body).text_xs().text_color(hs(tc)).child(status))
                .when_some(dot, |d, c| d.child(div().size(px(6.)).rounded_full().bg(hs(c)))),
        )
}

fn step_strip(p: &Pg, bench: &Arc<Bench>, state: &str, v: &BenchView, idle: bool, accent: Rgb, cx: &Context<Dashboard>) -> Div {
    let wv = WARM_NAMES[v.warm_choice.clamp(0, 2) as usize];
    let mv = MEASURE_NAMES[v.measure_choice.clamp(0, 2) as usize];
    let cd = v.phase == BenchPhase::Countdown;
    let left = format!("in {}", v.count_left.ceil().max(1.0) as i64);
    // (label, value, pct, tone, click) for the three segments
    let mut seg: Vec<(String, String, f64, &str, bool)> = Vec::new();
    if idle && state != "Result" {
        seg.push(("warm up".into(), wv.into(), 0.0, "", true));
        seg.push(("measure".into(), mv.into(), 0.0, "", true));
        seg.push(("card".into(), String::new(), 0.0, "dim", false));
    } else if state == "Result" {
        let r = p.shown.as_ref().unwrap();
        seg.push(("warmed".into(), ink::clock(r.warm_sec), 1.0, "dim", false));
        seg.push(("measured".into(), ink::clock(r.measured_sec), 1.0, "dim", false));
        seg.push(("card".into(), "ready".into(), 1.0, "on", false));
    } else if v.phase == BenchPhase::Waiting {
        seg.push(("warm up".into(), "waiting".into(), 0.0, "on", false));
        seg.push(("measure".into(), mv.into(), 0.0, "", false));
        seg.push(("card".into(), String::new(), 0.0, "dim", false));
    } else if v.phase == BenchPhase::Warming || cd {
        let cap = if v.warm_choice == 1 { 120.0 } else { 300.0 };
        let l0 = if cd { "warmed" } else if v.paused { "paused" } else { "warm up" };
        let tone = if v.paused && !cd { "warn" } else if cd { "dim" } else { "on" };
        seg.push((l0.into(), ink::clock(v.warm_sec), if cd { 1.0 } else { v.warm_sec / cap }, tone, false));
        seg.push(("measure".into(), if cd { left } else { mv.into() }, 0.0, if cd && v.paused { "warn" } else { "" }, false));
        seg.push(("card".into(), String::new(), 0.0, "dim", false));
    } else {
        seg.push(("warmed".into(), ink::clock(v.warm_sec), 1.0, "dim", false));
        seg.push((
            if v.paused { "paused" } else { "measuring" }.into(),
            ink::clock(v.measured_sec),
            v.measured_sec / (v.measure_target.max(1) as f64),
            if v.paused { "warn" } else { "on" },
            false,
        ));
        seg.push(("card".into(), if v.phase == BenchPhase::Finishing { "making" } else { "" }.into(), 0.0, "dim", false));
    }
    let mut row = div().h_flex().gap_1().w_full();
    for (i, s) in seg.iter().enumerate() {
        let b = bench.clone();
        let (wc, mc) = (v.warm_choice, v.measure_choice);
        let act = move || {
            if i == 0 {
                b.set_choices((wc + 1) % 3, mc);
            } else if i == 1 {
                b.set_choices(wc, (mc + 1) % 3);
            }
        };
        row = row.child(step_seg(&s.0, &s.1, s.2, s.3, s.4, accent, cx, act));
    }
    row
}

// ---------------------------------------------------------------- the game settings line (result only)

fn push_text(t: &mut String, s: &str) {
    for ch in s.chars().filter(|c| !c.is_control()) {
        if t.chars().count() < 80 {
            t.push(ch);
        }
    }
}

fn meta_line(p: &Pg, ctl: &Arc<Ctl>, cx: &Context<Dashboard>) -> Div {
    let muted = cx.theme().muted_foreground;
    let handle = meta_focus(cx);
    if let Some(text) = p.settings_edit.clone() {
        let eng = ctl.engine.clone();
        let eng2 = ctl.engine.clone();
        return div().w_full().child(
            div()
                .id("omen-bench-settings")
                .track_focus(&handle)
                .w_full()
                .h(px(34.))
                .px_3()
                .flex()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary)
                .bg(hsla(0.0, 0.0, 0.0, 0.3))
                .overflow_hidden()
                .cursor_text()
                .child(format!("{text}|"))
                .on_mouse_down_out(cx.listener(move |_, _, _, cx| {
                    pg().commit_settings(Some(&eng2));
                    cx.notify();
                }))
                .on_key_down(cx.listener(move |_, ev: &KeyDownEvent, _, cx| {
                    let k = &ev.keystroke;
                    let ctrl = k.modifiers.control;
                    let mut p = pg();
                    if p.settings_edit.is_none() {
                        return;
                    }
                    match k.key.as_str() {
                        "enter" => p.commit_settings(Some(&eng)),
                        "escape" => p.settings_edit = None,
                        "backspace" => {
                            if let Some(t) = p.settings_edit.as_mut() {
                                t.pop();
                            }
                        }
                        "v" if ctrl => {
                            if let (Some(clip), Some(t)) = (cx.read_from_clipboard().and_then(|i| i.text()), p.settings_edit.as_mut()) {
                                push_text(t, &clip);
                            }
                        }
                        _ => {
                            if !ctrl {
                                if let Some(t) = p.settings_edit.as_mut() {
                                    if let Some(ch) = &k.key_char {
                                        push_text(t, ch);
                                    } else if k.key.chars().count() == 1 {
                                        push_text(t, &k.key);
                                    }
                                }
                            }
                        }
                    }
                    cx.notify();
                })),
        );
    }
    let s = p.shown.as_ref().map(|r| r.settings.clone()).unwrap_or_default();
    let (txt, col) = if s.is_empty() { ("Add the game's settings".to_string(), muted) } else { (s.clone(), cx.theme().foreground) };
    div().h_flex().items_center().gap_2().child(
        div()
            .id("omen-bench-meta")
            .h_flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_sm()
            .text_color(col)
            .child(txt)
            .child(div().text_xs().text_color(muted).child("\u{270e}"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    pg().settings_edit = Some(s.clone());
                    window.focus(&handle, cx);
                    cx.notify();
                }),
            ),
    )
}

// ---------------------------------------------------------------- the board: hero, graph (or wait tile), four sensor tiles

fn board(p: &mut Pg, ctl: &Arc<Ctl>, v: &BenchView, data: Option<&BenchRun>, waiting: bool, accent: Rgb, cx: &Context<Dashboard>) -> Div {
    let engine = &ctl.engine;
    let bench = &ctl.bench;
    let g0 = p.cur() as usize;
    let (rpl, ceil) = engine.host_fan_scale();
    p.runs();
    let all = p.runs.take().unwrap_or_default();
    let measuring = matches!(v.phase, BenchPhase::Measuring | BenchPhase::Finishing);
    let warming = matches!(v.phase, BenchPhase::Warming | BenchPhase::Countdown);
    let so = if measuring {
        p.so_far(bench)
    } else {
        p.so_far = None;
        p.so_far_at = None;
        None
    };
    let (graph, hero_v, tv): (GraphView, model::HeroVals, [TileVals; 4]);
    if let Some(r) = data {
        graph = model::run_board_graph(r, g0);
        hero_v = model::hero(ink::f0(r.avg_fps), d_or(r.low1), d_or(r.low01), Some(r), None, f64::NAN, theme::mode_color(r.mode_index), "", &all);
        tv = model::run_tiles(r);
    } else {
        let ctx = LiveCtx { latest: p.latest.as_ref(), ring: &p.ring, fan_ring: &p.fan_ring, fans: p.fans, rpl, ceil, so_far: so.as_ref(), accent };
        graph = model::live_board_graph(v, g0, &ctx);
        let setup = model::live_setup(v);
        if measuring {
            let avg = so.as_ref().map_or(v.live_fps, |s| s.avg_fps);
            let d = |x: Option<f64>| match x {
                Some(x) if !x.is_nan() => ink::f0(x),
                _ => "--".to_string(),
            };
            hero_v = model::hero(
                ink::f0(avg),
                d(so.as_ref().map(|s| s.low1)),
                d(so.as_ref().map(|s| s.low01)),
                None,
                setup.as_ref(),
                if so.is_none() { f64::NAN } else { avg },
                accent,
                if so.is_none() { "counting frames" } else { "so far" },
                &all,
            );
        } else {
            let note = if warming { "warming up, not counted" } else if v.phase == BenchPhase::Waiting { "waiting for a game" } else { "your runs show up here" };
            hero_v = model::hero(if warming && v.live_fps > 0.0 { ink::f0(v.live_fps) } else { "--".into() }, "--".into(), "--".into(), None, setup.as_ref(), f64::NAN, accent, note, &all);
        }
        let (f1, f2) = p.fans.map_or((-1.0, -1.0), |f| (f[0] as f64, f[1] as f64));
        let n = f64::NAN;
        tv = match p.latest.as_ref() {
            None => model::tiles(&TileIn { ct: n, cmax: n, cw: n, cmhz: n, gt: n, gmax: n, gw: n, gmhz: n, fpw: n, fan1: f1, fan2: f2, run: false, rpl, ceil }),
            Some(s) => model::tiles(&TileIn { ct: s.cpu_temp, cmax: n, cw: s.cpu_watts, cmhz: s.cpu_mhz, gt: s.gpu_temp, gmax: n, gw: s.gpu_watts, gmhz: s.gpu_mhz, fpw: n, fan1: f1, fan2: f2, run: false, rpl, ceil }),
        };
    }
    p.runs = Some(all);
    let fps_col = if data.is_some() || (measuring && so.is_some()) { theme::TEXT } else { theme::SUB };
    let mode_col = data.map_or(accent, |r| theme::mode_color(r.mode_index));

    // ---- the hero ----
    let dc = if hero_v.delta_own { hero_v.delta_color } else { theme::FOOT };
    let hero = div()
        .h_flex()
        .items_end()
        .justify_between()
        .gap_4()
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .h_flex()
                        .items_end()
                        .gap_2()
                        .child(div().text_size(px(56.)).line_height(px(60.)).font_weight(FontWeight::SEMIBOLD).text_color(hs(fps_col)).child(hero_v.fps.clone()))
                        .child(div().pb_2().text_sm().text_color(hs(theme::SUB)).child("fps")),
                )
                .child(mono_line(
                    &[(hero_v.low1.clone(), mode_col), (" 1% low \u{b7} ".into(), theme::FOOT), (hero_v.low01.clone(), theme::TEXT), (" 0.1%".into(), theme::FOOT)],
                    true,
                )),
        )
        .child(
            div()
                .v_flex()
                .items_end()
                .gap_2()
                .child(recent_bars(&hero_v.bars, hero_v.last_is_now, hero_v.bars_mode))
                .child(mono_line(&[(hero_v.delta_text.clone(), dc), (hero_v.delta_rest.clone(), theme::FOOT)], true)),
        );

    // ---- the graph, or the wait tile ----
    let middle = if waiting { wait_tile(accent, cx) } else { chart_tile(p, &graph, mode_col, g0, accent, cx) };

    // ---- the four sensors in one strip ----
    let mut tiles = div().h_flex().w_full();
    for (label, vals) in ["CPU", "GPU", "POWER", "FANS"].into_iter().zip(tv.iter()) {
        tiles = tiles.child(mini_tile(label, vals, cx));
    }
    div().v_flex().w_full().gap_3().child(hero).child(rule(cx)).child(middle).child(rule(cx)).child(tiles)
}

fn wait_tile(accent: Rgb, cx: &Context<Dashboard>) -> Div {
    div()
        .h_flex()
        .items_center()
        .gap_4()
        .py_6()
        .child(div().size(px(30.)).flex_shrink_0().rounded_full().border_2().border_color(hs(accent)))
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(div().text_base().child("Switch to your game"))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child("It starts once a game in front is drawing")),
        )
}

fn chart_tile(p: &Pg, g: &GraphView, mode_col: Rgb, g0: usize, accent: Rgb, cx: &Context<Dashboard>) -> Div {
    let cur = p.cur();
    let mut dots = div().h_flex().items_center().gap(px(5.));
    for i in 0..GRAPH_NAMES.len() as i32 {
        dots = dots.child(div().size(px(6.)).rounded_full().bg(hs(if i == cur { accent } else { ink::DOT })));
    }
    let top = div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .h_flex()
                .items_end()
                .gap_2()
                .min_w_0()
                .child(div().text_base().child(GRAPH_NAMES[g0.min(7)]))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(g.big.clone()))
                .child(div().text_sm().text_color(hs(theme::SUB)).child(g.unit.clone())),
        )
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .child(dots)
                .child(chev(-1, cx, || pg().flip(-1)))
                .child(chev(1, cx, || pg().flip(1))),
        );
    let sub_col = match g.sub_tone {
        SubTone::Text => theme::TEXT,
        SubTone::Mode => mode_col,
        SubTone::Accent => accent,
    };
    let mut parts: Vec<(String, Rgb)> = Vec::new();
    if !g.tag.is_empty() {
        parts.push((format!("{}  ", g.tag), accent));
    }
    if g0 == 0 && !g.ft_a.is_empty() {
        parts.push(("frame time ".into(), theme::FOOT));
        parts.push((g.ft_a.clone(), theme::TEXT));
        parts.push((g.ft_b.clone(), theme::FOOT));
    } else {
        if !g.sub_av.is_empty() {
            parts.push((format!("{} ", g.sub_av), sub_col));
        }
        if !g.sub_at.is_empty() {
            parts.push((g.sub_at.clone(), theme::FOOT));
        }
        if !g.note.is_empty() {
            parts.push((format!("{}{}", if g.sub_av.len() + g.sub_at.len() > 0 { " \u{b7} " } else { "" }, g.note), theme::FOOT));
        }
    }
    div().v_flex().w_full().gap_3().child(top).child(series_chart(&g.values, g.slots, g.ref_line, g.min_span, g.color, cx)).child(mono_line(&parts, true))
}

// ---------------------------------------------------------------- the bottom: two buttons, or a line with links while a run is going

fn bottom(p: &mut Pg, ctl: &Arc<Ctl>, state: &str, v: &BenchView, accent: Rgb, cx: &Context<Dashboard>) -> Div {
    let bench = &ctl.bench;
    let hk = ctl.stop_key();
    let buttons = matches!(state, "First" | "Ready" | "Result" | "Fetching");
    if !buttons {
        // running: a line and links (0 = Stop / Cancel, 1 = Skip)
        let (text, links): (String, Vec<(&'static str, u8)>) = match v.phase {
            BenchPhase::Waiting => (
                if hk.is_empty() { "Omen keeps running in the background".to_string() } else { format!("{hk} in the game stops it") },
                vec![("Cancel", 0)],
            ),
            BenchPhase::Warming => (
                if v.warm_choice == 0 { "until temperatures settle \u{b7} cap 5:00".to_string() } else { "counts only while the game is in front".to_string() },
                vec![("Skip", 1), ("Stop", 0)],
            ),
            BenchPhase::Countdown => ("hands on the game".to_string(), vec![("Stop", 0)]),
            _ => {
                let t = if v.paused {
                    format!("{} of {} \u{b7} resumes in the game", ink::clock(v.measured_sec), ink::clock(v.measure_target as f64))
                } else {
                    format!("{} frames so far", group(v.frames))
                };
                (t, if v.phase == BenchPhase::Measuring { vec![("Stop", 0)] } else { vec![] })
            }
        };
        let mut row = div().h_flex().items_center().gap_4();
        for (name, act) in links {
            let b = bench.clone();
            row = row.child(link(name, accent, cx, move || {
                if act == 1 {
                    b.skip_warm();
                } else {
                    b.stop();
                }
            }));
        }
        return div().v_flex().w_full().gap_3().child(rule(cx)).child(div().h_flex().items_center().justify_between().gap_3().child(mono_line(&[(text, theme::FOOT)], true)).child(row));
    }
    let err = if v.error.chars().count() > 34 { format!("{}\u{2026}", v.error.chars().take(34).collect::<String>()) } else { v.error.clone() };
    if state == "First" || state == "Fetching" {
        let busy = v.phase == BenchPhase::Fetching;
        let hint = format!("{:.1} MB \u{b7} Intel, signed", PresentMon::SIZE as f64 / 1e6);
        let shown = if !busy && !err.is_empty() { err.clone() } else { hint };
        let c = ctl.clone();
        return div().v_flex().w_full().gap_3().child(action_btn(
            if busy { "Downloading PresentMon\u{2026}" } else { "Get PresentMon" },
            &shown,
            false,
            !busy,
            !busy && !err.is_empty(),
            false,
            accent,
            cx,
            move || c.bench.fetch(),
        ));
    }
    let n = p.runs().len();
    let latest = p.shown.clone().is_some_and(|r| p.is_latest(&r));
    let ready = state == "Ready";
    let (main_text, main_hint) = if ready { ("Start", if !err.is_empty() { err.clone() } else { hk.clone() }) } else { ("Share card", "pick a layout".to_string()) };
    let c1 = ctl.clone();
    let main = action_btn(main_text, &main_hint, true, true, ready && !err.is_empty(), false, accent, cx, move || {
        pg().commit_settings(Some(&c1.engine));
        if c1.bench.snapshot().phase != BenchPhase::Idle {
            return;
        }
        if ready {
            c1.start();
        } else {
            let mut p = pg();
            let g = p.cur() as usize;
            p.share_graph = g;
            p.share_open = true;
        }
    });
    let c2 = ctl.clone();
    let count = n.to_string();
    let side = action_btn(if ready { count.as_str() } else if latest { "Run again" } else { "Back" }, "", false, if ready { n > 0 } else { true }, false, true, accent, cx, move || {
        pg().commit_settings(Some(&c2.engine));
        if c2.bench.snapshot().phase != BenchPhase::Idle {
            return;
        }
        if ready {
            let mut p = pg();
            p.show_runs = true;
            p.runs_game = None;
        } else if latest {
            c2.start();
        } else {
            let mut p = pg();
            p.shown = None;
            p.show_runs = true;
        }
    });
    div().v_flex().w_full().gap_3().child(rule(cx)).child(div().h_flex().gap_2().items_stretch().child(div().flex_1().min_w_0().child(main)).child(div().w(px(130.)).flex_shrink_0().child(side)))
}

#[allow(dead_code)]
const _PLOT: f32 = PLOT;
