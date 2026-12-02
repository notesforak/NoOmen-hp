//! Omen Benchmark page (stage S15), part 4: the Runs view and the Share view, in GPUI.
//! After ohman-rs\src\ui\bench_runs.rs and bench_share.rs (egui). The data work (runs list, CSV, delete, share card file, Copy, Save)
//! is in bench_state.rs; this file only draws and wires the clicks. Called by bench_page.rs `omen_bench`.
//! Differences from Ohman: the delete bin is a small "delete" link (click, then "click again"), because there is no hover state to
//! show the bin on; the share preview is the card's PNG shown from a temp file; Copy goes through Windows' own clipboard (PowerShell).

use super::bench_ctl::Ctl;
use super::bench_state::{Pg, pg};
use super::bench_ui::{action_btn, chev, hs, link, mono_line, rule};
use crate::Dashboard;
use crate::insights::alpha;
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::bench::BenchRun;
use ohman_rs::lighting::Rgb;
use ohman_rs::ui::bench_ink as ink;
use ohman_rs::ui::bench_model::{self as model, GRAPH_NAMES};
use ohman_rs::ui::card;
use ohman_rs::ui::theme;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DARK: Rgb = Rgb { r: 0x10, g: 0x0E, b: 0x0C };
const LAYOUT_TIPS: [&str; 3] = ["The numbers and one graph, 1080 x 1350", "All eight graphs, 1080 x 1350", "The numbers and one graph, 1080 x 1080"];

fn span(text: String, c: Rgb) -> Div {
    div().text_color(hs(c)).whitespace_nowrap().child(text)
}

// ---------------------------------------------------------------- Runs

/// The big BEST / LAST tile: "86 fps" and "● Best · 71 low · 29 Nov".
fn big_tile(r: &BenchRun, what: &str, tail: &str, d: Option<f64>, left: bool, cx: &Context<Dashboard>) -> Div {
    let mut sub = div().h_flex().flex_wrap().items_center().gap_1().text_sm();
    sub = sub
        .child(div().text_xs().text_color(hs(theme::mode_color(r.mode_index))).child("\u{25cf}"))
        .child(span(format!("{what} \u{b7}"), theme::SUB))
        .child(span(if r.low1.is_nan() { "\u{2014}".to_string() } else { ink::f0(r.low1) }, theme::TEXT))
        .child(span(format!("low{tail}"), theme::SUB));
    if let Some(d) = d {
        sub = sub.child(span("\u{b7}".into(), theme::SUB)).child(span(format!("{} fps", ink::delta(d)), ink::delta_color(d)));
    }
    div()
        .v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .py_3()
        .px_4()
        .when(left, |d| d.border_r_1().border_color(cx.theme().border))
        .child(
            div()
                .h_flex()
                .items_end()
                .gap_2()
                .child(div().text_size(px(42.)).line_height(px(46.)).font_weight(FontWeight::SEMIBOLD).child(ink::f0(r.avg_fps)))
                .child(div().pb_1().text_sm().text_color(hs(theme::SUB)).child("fps")),
        )
        .child(sub)
}

/// One bar per run of a game, oldest on the left, in its mode's colour; the newest at full strength.
fn run_bars(newest_first: &[BenchRun]) -> Div {
    let runs: Vec<&BenchRun> = newest_first.iter().take(7).rev().collect();
    let n = runs.len();
    let hi = runs.iter().fold(0.0f64, |m, r| m.max(r.avg_fps)) * 1.12;
    let mut row = div().h_flex().items_end().justify_center().gap_3().w_full().h(px(96.));
    for (i, r) in runs.iter().enumerate() {
        let h = if hi > 0.0 && r.avg_fps > 0.0 { ((r.avg_fps / hi * 50.0).min(50.0)) as f32 } else { 0.0 };
        let col = hs(theme::mode_color(r.mode_index));
        let col = if i + 1 == n { col } else { alpha(col, 0.6) };
        row = row.child(
            div()
                .v_flex()
                .items_center()
                .gap(px(3.))
                .w(px(44.))
                .child(div().font_family(crate::theme::current().body).text_size(px(10.)).text_color(hs(Rgb { r: 0xC9, g: 0xC4, b: 0xC0 })).child(ink::f0(r.avg_fps)))
                .child(div().w(px(34.)).h(px(h)).rounded_sm().bg(col))
                .child(div().font_family(crate::theme::current().body).text_size(px(9.)).text_color(hs(theme::FOOT)).child(r.day())),
        );
    }
    row
}

pub(super) fn runs_view(p: &mut Pg, ctl: &Arc<Ctl>, accent: Rgb, cx: &Context<Dashboard>) -> AnyElement {
    let border = cx.theme().border;
    let all = p.runs().clone();
    let mut games: Vec<String> = Vec::new();
    for r in &all {
        if !games.contains(&r.game) {
            games.push(r.game.clone());
        }
    }
    if p.runs_game.as_ref().is_none_or(|g| !games.contains(g)) {
        p.runs_game = games.first().cloned();
    }
    let total = format!(
        "{} {} \u{b7} {} {}",
        all.len(),
        if all.len() == 1 { "run" } else { "runs" },
        games.len(),
        if games.len() == 1 { "game" } else { "games" }
    );
    let head = div()
        .h_flex()
        .items_center()
        .gap_3()
        .child(chev(-1, cx, || pg().show_runs = false))
        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Runs"))
        .child(div().flex_1())
        .child(mono_line(&[(total, theme::STATUS)], true));

    // one link per game
    let mut gl = div().h_flex().flex_wrap().gap_x_4().gap_y_2();
    for g in &games {
        let sel = p.runs_game.as_ref() == Some(g);
        let shown = if g.chars().count() > 24 { format!("{}\u{2026}", g.chars().take(23).collect::<String>()) } else { g.clone() };
        let gg = g.clone();
        gl = gl.child(
            div()
                .cursor_pointer()
                .pb_1()
                .border_b_1()
                .border_color(if sel { hs(accent) } else { hsla(0.0, 0.0, 0.0, 0.0) })
                .text_color(hs(if sel { theme::TEXT_HI } else { theme::DESC }))
                .child(shown)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        pg().runs_game = Some(gg.clone());
                        cx.notify();
                    }),
                ),
        );
    }
    let mine: Vec<BenchRun> = all.iter().filter(|r| Some(&r.game) == p.runs_game.as_ref()).cloned().collect();

    let mut page = div().v_flex().w_full().max_w(px(780.)).mx_auto().gap_4().child(head).child(gl).child(rule(cx));
    if !mine.is_empty() {
        let best = mine.iter().fold(&mine[0], |b, r| if r.avg_fps > b.avg_fps { r } else { b });
        let last = &mine[0];
        let prev = model::previous(last, &all);
        page = page
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .child(big_tile(best, "Best", &format!(" \u{b7} {}", best.day()), None, true, cx))
                    .child(big_tile(last, "Last", "", prev.map(|x| last.avg_fps - x.avg_fps), false, cx)),
            )
            .child(run_bars(&mine))
            .child(rule(cx));
    }

    // the rows
    let mut rows = div().v_flex().w_full();
    for (i, r) in mine.iter().enumerate() {
        let dv = model::previous(r, &all).map(|x| r.avg_fps - x.avg_fps);
        let flag = r.flag();
        let mut l2 = vec![(format!("{}{}", ink::clock(r.measured_sec), if r.res().is_empty() { String::new() } else { format!(" \u{b7} {}", r.res()) }), theme::FOOT)];
        if !flag.is_empty() {
            l2.push((format!(" \u{b7} {flag}"), ink::WARN_TEXT));
        }
        let armed = p.del_armed.as_ref().is_some_and(|(id, at)| *id == r.id && at.elapsed() < Duration::from_secs(4));
        let (open_r, c_open) = (r.clone(), ctl.clone());
        let (del_r, c_del) = (r.clone(), ctl.clone());
        let nums = div()
            .h_flex()
            .items_end()
            .gap_1()
            .w(px(96.))
            .flex_shrink_0()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(ink::f0(r.avg_fps)))
            .child(div().pb_0p5().text_sm().text_color(hs(theme::STATUS)).child(format!("/ {}", if r.low1.is_nan() { "\u{2014}".to_string() } else { ink::f0(r.low1) })));
        let mid = div()
            .v_flex()
            .min_w_0()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_xs().text_color(hs(theme::mode_color(r.mode_index))).child("\u{25cf}"))
                    .child(div().child(r.mode.clone()))
                    .child(span(format!("\u{b7} {}", r.day()), theme::FOOT)),
            )
            .child(mono_line(&l2, true));
        let right = div()
            .h_flex()
            .items_center()
            .gap_3()
            .flex_shrink_0()
            .when_some(dv, |d, x| d.child(div().font_family(crate::theme::current().body).text_xs().text_color(hs(ink::delta_color(x))).child(ink::delta(x))))
            .child(
                div()
                    .font_family(crate::theme::current().body)
                    .text_xs()
                    .cursor_pointer()
                    .text_color(hs(if armed { ink::WARN_TEXT } else { theme::FOOT }))
                    .child(if armed { "click again" } else { "delete" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, _, _, cx| {
                            let mut p = pg();
                            match p.del_armed.clone() {
                                Some((id, at)) if id == del_r.id && at.elapsed() >= Duration::from_millis(500) && at.elapsed() < Duration::from_secs(4) => {
                                    p.delete_run(&del_r, &c_del.engine)
                                }
                                Some((id, at)) if id == del_r.id && at.elapsed() < Duration::from_millis(500) => {}
                                _ => p.del_armed = Some((del_r.id.clone(), Instant::now())),
                            }
                            cx.notify();
                        }),
                    ),
            );
        rows = rows.child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .id(("omen-run", i))
                        .h_flex()
                        .items_center()
                        .gap_4()
                        .flex_1()
                        .min_w_0()
                        .cursor_pointer()
                        .child(nums)
                        .child(mid)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, _, cx| {
                                let mut p = pg();
                                p.commit_settings(Some(&c_open.engine));
                                p.shown = Some(open_r.clone());
                                p.show_runs = false;
                                p.gi = 0;
                                p.gi_for = "Result".into();
                                cx.notify();
                            }),
                        ),
                )
                .child(right),
        );
    }
    let eng = ctl.engine.clone();
    page.child(rows)
        .child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(mono_line(&[("fps avg / 1% low".to_string(), theme::FOOT)], true))
                .child(link("Export CSV", accent, cx, move || pg().export_csv(&eng))),
        )
        .into_any_element()
}

// ---------------------------------------------------------------- Share

pub(super) fn share_view(p: &mut Pg, ctl: &Arc<Ctl>, accent: Rgb, cx: &Context<Dashboard>) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let layout = ctl.engine.sg().share_layout.clamp(0, 2) as usize;
    p.share_render(layout); // closes the view itself when there is no run on show
    if !p.share_open {
        return div().into_any_element();
    }
    let (cw, ch) = card::size_of(layout);
    let file = p.share_file.clone();
    let ready = p.share_png.is_some();
    let gname = GRAPH_NAMES[p.share_graph.min(GRAPH_NAMES.len() - 1)];

    let head = div()
        .h_flex()
        .items_center()
        .gap_3()
        .child(chev(-1, cx, || pg().share_open = false))
        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("Share"))
        .child(div().flex_1())
        .child(mono_line(&[(format!("{cw} \u{d7} {ch} PNG"), theme::STATUS)], true));

    let well = div()
        .w_full()
        .h(px(330.))
        .p(px(14.))
        .rounded_sm().bg(hs(theme::SUNKEN))
        .when_some(file, |d, f| d.child(img(f).size_full().object_fit(ObjectFit::Contain)))
        .when(!ready, |d| d.flex().items_center().justify_center().text_color(muted).child("The card could not be drawn"));

    // Layout: the three choices
    let mut seg = div().h_flex().gap_1();
    for (i, name) in card::LAYOUTS.iter().enumerate() {
        let e = ctl.engine.clone();
        let on = i == layout;
        seg = seg.child(
            div()
                .px_3()
                .py_1()
                .rounded_lg()
                .cursor_pointer()
                .text_sm()
                .bg(hs(if on { accent } else { theme::PILL }))
                .text_color(hs(if on { DARK } else { theme::SEG_TEXT }))
                .child(*name)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        {
                            let mut sg = e.sg();
                            sg.share_layout = i as i32;
                            sg.save();
                        }
                        cx.notify();
                    }),
                ),
        );
    }
    let layout_row = div()
        .v_flex()
        .gap_1()
        .child(div().h_flex().items_center().justify_between().gap_3().child(div().child("Layout")).child(seg))
        .child(div().text_xs().text_color(muted).child(LAYOUT_TIPS[layout]));

    // Graph: which of the eight goes on the card (the Graphs layout has all of them)
    let graph_row = (layout != 1).then(|| {
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().child("Graph"))
            .child(div().h_flex().items_center().gap_2().child(div().text_sm().child(gname)).child(chev(-1, cx, || pg().flip(-1))).child(chev(1, cx, || pg().flip(1))))
    });

    let (e1, e2) = (ctl.engine.clone(), ctl.engine.clone());
    let buttons = div()
        .h_flex()
        .gap_2()
        .items_stretch()
        .child(div().flex_1().min_w_0().child(action_btn("Copy", "to the clipboard", true, ready, false, false, accent, cx, move || pg().copy_card(&e1))))
        .child(div().w(px(130.)).flex_shrink_0().child(action_btn("Save", "", false, ready, false, true, accent, cx, move || pg().save_card(&e2))));

    div()
        .v_flex()
        .w_full()
        .max_w(px(780.))
        .mx_auto()
        .gap_4()
        .child(head)
        .child(well)
        .child(layout_row)
        .when_some(graph_row, |d, g| d.child(g))
        .child(buttons)
        .into_any_element()
}
