//! Omen Settings page (stage S13), part 2: POWER (GPU power, eco on battery, Windows power mode, thermal guard), DISPLAY (graphics
//! mode, refresh rate), DRIVER (view only), APP and the footer links. Part 1 is settings.rs (helpers, frame, OMEN KEY, hotkeys).
//! Ohman's own rules are kept: the guard switch asks twice before it goes off, a graphics switch asks first, and nothing here
//! deletes the log or the state file (the "Reset" row is the kill switch).

use super::host::{self, Snap, State};
use super::settings::{OUT, Out, link, red, row, section, seg, stepper, switch, ui};
use crate::Dashboard;
use crate::insights::{alpha, amber};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::engine::GPU_MODE_NAMES;
use ohman_rs::engine::settings::GpuLevel;
use std::os::windows::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::Command;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000; // background tools must not flash a console window
const POLL_MS: [i32; 3] = [500, 1000, 2000];

fn hold_text(s: i32) -> String {
    if s % 60 == 0 && s >= 60 { format!("{} min", s / 60) } else { format!("{s} s") }
}

fn restart_windows(why: &str) -> std::io::Result<std::process::Child> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    Command::new(format!("{root}\\System32\\shutdown.exe"))
        .args(["/r", "/t", "5", "/c", &format!("Omen: {why}")])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

fn apply_gfx(m: i32, restart: bool) {
    host::run(move |e| {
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
    ui().gfx_ask = None;
}

fn banner(text: String, color: Hsla) -> Div {
    div().w_full().p_3().rounded_lg().border_1().border_color(color).bg(alpha(color, 0.12)).text_xs().whitespace_normal().child(text)
}

#[derive(PartialEq, Clone, Copy)]
enum Dr {
    Busy,
    Restart,
    NotInstalled,
    Off,
    Outdated,
    Ready,
    Broken,
}

/// What the DRIVER row's button does. Nothing installs, updates or removes unless this button is pressed.
fn drv_action(st: Dr, demo: bool) {
    match st {
        Dr::NotInstalled | Dr::Outdated => {
            if demo {
                host::run(|e| e.fire_toast("Simulated hardware: nothing to install", true));
            } else {
                // the download takes as long as it takes: its own thread, never the engine thread
                host::run_any(|e| {
                    let e = e.clone();
                    std::thread::spawn(move || e.install_driver());
                });
            }
        }
        Dr::Restart => ui().drv_ask = 1,
        Dr::Ready => ui().drv_ask = 2,
        Dr::Broken => {
            ui().busy_diag = true;
            host::run_any(|e| {
                let e = e.clone();
                std::thread::spawn(move || {
                    let t = catch_unwind(AssertUnwindSafe(|| ohman_rs::support::diagnostics(&e))).unwrap_or_else(|_| "diagnostics failed".to_string());
                    ohman_rs::log::write(&t);
                    OUT.lock().unwrap_or_else(|x| x.into_inner()).push(Out::Diag(t));
                });
            });
        }
        _ => {}
    }
}

impl Dashboard {
    pub(super) fn settings_power(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let sv = &snap.set;
        let ex = &snap.extra;
        let mut s = section("POWER", cx);
        if ex.has_gpu_power {
            let sel = if sv.gpu_auto { 3 } else { sv.gpu_level.clamp(0, 2) as usize };
            let sub = if sv.gpu_auto {
                "Follows the mode"
            } else if sv.gpu_level == 2 {
                "Custom TGP + PPAB"
            } else if sv.gpu_level == 1 {
                "PPAB"
            } else {
                "Base TGP"
            };
            s = s.child(row(
                "GPU power",
                Some(sub.to_string()),
                seg("omen-gpu", vec!["Base".into(), "Boost".into(), "Max".into(), "Auto".into()], Some(sel), enabled, cx, |i| {
                    host::run(move |e| {
                        if i == 3 {
                            let lvl = e.sg().cur().gpu;
                            e.set_gpu(lvl, true, false);
                        } else {
                            e.set_gpu(GpuLevel::from_int(i as i32), false, false);
                        }
                    });
                }),
                cx,
            ));
        }
        s = s
            .child(row(
                "Eco on battery",
                Some("Restores your mode when plugged in".to_string()),
                switch("sw-eco-batt", sv.eco_on_battery, enabled, acc, cx, |on| host::run(move |e| e.set_eco_on_battery(on))),
                cx,
            ))
            .child(row(
                "Sync Windows power mode",
                Some("Efficiency \u{b7} Balanced \u{b7} Best performance".to_string()),
                switch("sw-sync-pow", sv.sync_win_power, enabled, acc, cx, |on| host::run(move |e| e.set_sync_win_power(on))),
                cx,
            ));
        s.child(self.guard_row(snap, enabled, acc, cx)).child(self.chassis_row(snap, cx))
    }

    /// Live chassis temperature (read-only): the guard's own chassis reading, else the board's ambient sensor, with the limit it acts at.
    fn chassis_row(&self, snap: &Snap, cx: &Context<Self>) -> Div {
        let ex = &snap.extra;
        let reading = if ex.chassis_now > 0 {
            Some(ex.chassis_now)
        } else {
            snap.ambient.filter(|a| *a > 0)
        };
        let (text, sub) = match reading {
            Some(t) => (
                format!("{t}\u{b0}C"),
                if ex.use_chassis {
                    format!("The thermal guard watches it and acts at {}\u{b0}", ex.guard_chassis_hot)
                } else {
                    "Shown for information; this board's fan curve does not use it".to_string()
                },
            ),
            None => ("\u{2014}".to_string(), "This board does not report a chassis temperature".to_string()),
        };
        row("Chassis temperature", Some(sub), div().font_weight(FontWeight::SEMIBOLD).child(text), cx)
    }

    /// Ohman's thermal guard sentence: "When CPU 95 or chassis 62 turn fans max for 1 min", with the switch. Turning it off asks twice.
    fn guard_row(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sv = &snap.set;
        let (cpu, ch, lv, hd) = (sv.guard_cpu, sv.guard_chassis, sv.guard_level, sv.guard_hold);
        let ceiling = snap.extra.ceiling.max(1);
        let mut levels = vec![0];
        for pct in [90, 80, 70, 60, 50] {
            let l = (ceiling as f64 * pct as f64 / 100.0).round() as i32;
            if !levels.contains(&l) {
                levels.push(l);
            }
        }
        if lv > 0 && !levels.contains(&lv) {
            levels.push(lv);
            levels.sort_by(|a, b| b.cmp(a));
            levels.retain(|l| *l != 0);
            levels.insert(0, 0);
        }
        let mut holds = vec![30, 60, 120, 180, 300];
        if !holds.contains(&hd) {
            holds.push(hd);
            holds.sort();
        }
        let li = levels.iter().position(|l| *l == lv).unwrap_or(0) as i32;
        let hi = holds.iter().position(|s| *s == hd).unwrap_or(0) as i32;
        let level_text = if lv == 0 { "max".to_string() } else { format!("{} rpm", lv * 100) };
        let (cpu_lo, cpu_hi) = (cpu.min(70), cpu.max(95));
        let (ch_lo, ch_hi) = (ch.min(40), ch.max(75));
        let armed = ui().guard_off_at.is_some_and(|t| t.elapsed() < Duration::from_secs(4));
        let lv_list = levels.clone();
        let hd_list = holds.clone();

        let sentence = div()
            .h_flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .text_color(muted)
            .child("When CPU")
            .child(stepper("omen-g-cpu", format!("{cpu}\u{b0}"), enabled, cx, move |d| {
                let n = (cpu + d).clamp(cpu_lo, cpu_hi);
                host::run(move |e| e.set_guard_limits(n, ch, lv, hd));
            }))
            .child("or chassis")
            .child(stepper("omen-g-ch", format!("{ch}\u{b0}"), enabled, cx, move |d| {
                let n = (ch + d).clamp(ch_lo, ch_hi);
                host::run(move |e| e.set_guard_limits(cpu, n, lv, hd));
            }))
            .child("turn fans")
            .child(stepper("omen-g-lv", level_text, enabled, cx, move |d| {
                let i = (li + d).clamp(0, lv_list.len() as i32 - 1) as usize;
                let n = lv_list[i];
                host::run(move |e| e.set_guard_limits(cpu, ch, n, hd));
            }))
            .child("for")
            .child(stepper("omen-g-hd", hold_text(hd), enabled, cx, move |d| {
                let i = (hi + d).clamp(0, hd_list.len() as i32 - 1) as usize;
                let n = hd_list[i];
                host::run(move |e| e.set_guard_limits(cpu, ch, lv, n));
            }));

        let on = sv.guard;
        let switch_btn = {
            let id = "omen-guard-sw";
            let label = if !on { "Off" } else if armed { "Click again to turn off" } else { "On" };
            let b = if on && !armed { Button::new(id).primary() } else { Button::new(id).outline() };
            b.small().label(label).disabled(!enabled).on_click(cx.listener(move |_, _, _, cx| {
                if !on {
                    host::run(|e| e.set_guard(true));
                } else if armed {
                    ui().guard_off_at = None;
                    host::run(|e| e.set_guard(false));
                } else {
                    ui().guard_off_at = Some(Instant::now());
                }
                cx.notify();
            }))
        };
        let warn = armed.then(|| {
            banner(
                format!(
                    "Turn the thermal guard off? It forces both fans to maximum when the CPU passes {cpu}\u{b0}, the chassis sensor passes {ch}\u{b0}, or the fans read stalled while the machine is warm. With it off, nothing in Omen will step in. Click the button again within 4 seconds to turn it off."
                ),
                amber(),
            )
        });
        let _ = acc;
        div()
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .py_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().v_flex().flex_1().min_w_0().gap_2().child(div().child("Thermal guard")).child(sentence))
                    .child(div().flex_shrink_0().child(switch_btn)),
            )
            .when_some(warn, |d, w| d.child(w))
    }

    pub(super) fn settings_display(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let sv = &snap.set;
        let ex = &snap.extra;
        let have_gfx = sv.gfx_modes.len() >= 2;
        let have_hz = sv.hz_rates.len() >= 2;
        if !have_gfx && !have_hz {
            return div();
        }
        let mut s = section("DISPLAY", cx);
        if have_gfx {
            let shown = if ex.gpu_mode_pending >= 0 { ex.gpu_mode_pending } else { ex.gpu_mode };
            let names: Vec<String> = sv.gfx_modes.iter().map(|m| GPU_MODE_NAMES[*m as usize].to_string()).collect();
            let sel = sv.gfx_modes.iter().position(|m| *m == shown);
            let sub = if ex.gpu_mode_pending >= 0 && ex.gpu_mode_pending != ex.gpu_mode {
                format!("{} after the next restart", GPU_MODE_NAMES[ex.gpu_mode_pending as usize])
            } else {
                "Takes effect after a restart".to_string()
            };
            let modes = sv.gfx_modes.clone();
            s = s.child(row(
                "Graphics",
                Some(sub),
                seg("omen-gfx", names, sel, enabled, cx, move |i| {
                    let m = modes[i];
                    if m != shown {
                        ui().gfx_ask = Some(m); // asks first, like Ohman
                    }
                }),
                cx,
            ));
            let ask = ui().gfx_ask;
            if let Some(m) = ask {
                s = s.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .pb_2()
                        .child(banner(
                            format!("Switch graphics to {}? It is written now and takes effect after a restart, the same way OMEN Gaming Hub does it.", GPU_MODE_NAMES[m as usize]),
                            amber(),
                        ))
                        .child(
                            div()
                                .h_flex()
                                .gap_2()
                                .child(link("omen-gfx-yes", "Restart now", enabled, cx, move || apply_gfx(m, true)))
                                .child(link("omen-gfx-later", "Apply, restart later", enabled, cx, move || apply_gfx(m, false)))
                                .child(link("omen-gfx-no", "Cancel", true, cx, || ui().gfx_ask = None)),
                        ),
                );
            }
        }
        if have_hz {
            let names: Vec<String> = sv
                .hz_rates
                .iter()
                .enumerate()
                .map(|(i, r)| if i == sv.hz_rates.len() - 1 { format!("{r} Hz") } else { r.to_string() })
                .collect();
            let sel = sv.hz_rates.iter().position(|r| *r == sv.hz_now);
            let rates = sv.hz_rates.clone();
            s = s
                .child(row(
                    "Refresh rate",
                    Some("Built-in display".to_string()),
                    seg("omen-hz", names, sel, enabled, cx, move |i| {
                        let h = rates[i];
                        host::run(move |e| e.set_refresh_rate(h));
                    }),
                    cx,
                ))
                .child(row(
                    "Lowest refresh rate on battery",
                    Some("Back to your choice when plugged in".to_string()),
                    switch("sw-low-hz", sv.low_hz, enabled, acc, cx, |on| host::run(move |e| e.set_low_hz_on_battery(on))),
                    cx,
                ));
        }
        s
    }

    /// The DRIVER row, the same as Ohman's: Install / Update / Remove / Restart now / Troubleshoot, and the on-off switch.
    /// You decide: nothing is installed, updated or removed until you press the button. Remove is offered only for a driver Omen put there.
    pub(super) fn settings_driver(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let ex = &snap.extra;
        let muted = cx.theme().muted_foreground;
        let gains = format!(
            "{}{}",
            if ex.driver_intel { "more accurate CPU temperature, power limits & throttle reasons" } else { "a more accurate CPU temperature" },
            if ex.driver_fans_need { ", and fan levels on this board" } else { "" }
        );
        let (title, sub, state, label): (&str, String, Dr, Option<&'static str>) = if ex.driver_busy {
            let p = if ex.driver_progress.is_empty() { "Working\u{2026}".to_string() } else { ex.driver_progress.clone() };
            ("Hardware driver", p, Dr::Busy, None)
        } else if ex.driver_pending && !ex.driver_ready {
            ("Hardware driver", "Installed \u{b7} restart Windows to finish".to_string(), Dr::Restart, Some("Restart now"))
        } else if !ex.driver_installed {
            (
                "Hardware driver",
                format!("Adds {gains}. The same driver FanControl and LibreHardwareMonitor install, removable any time."),
                Dr::NotInstalled,
                Some("Install"),
            )
        } else if !ex.driver_use {
            ("Hardware driver", format!("Off \u{b7} adds {gains}"), Dr::Off, None)
        } else if ex.driver_outdated {
            ("Hardware driver", format!("{} \u{b7} needs {} or newer", ex.driver_name, ex.driver_min), Dr::Outdated, Some("Update"))
        } else if ex.driver_ready {
            let mut does = if ex.driver_route_ec { Some("fan levels".to_string()) } else { None };
            if ex.driver_has_cpu {
                let c = if ex.driver_intel { "CPU temperature and power limits" } else { "CPU temperature" };
                does = Some(match does {
                    Some(d) => format!("{d} and {c}"),
                    None => c.to_string(),
                });
            }
            let what = if ex.demo { "simulated".to_string() } else { does.unwrap_or_else(|| "open".to_string()) };
            ("Hardware driver", format!("{} \u{b7} {what}", ex.driver_name), Dr::Ready, if !ex.demo && ex.driver_by_us { Some("Remove") } else { None })
        } else {
            ("Hardware driver not detected", ex.driver_why.clone(), Dr::Broken, Some("Troubleshoot"))
        };

        let demo = ex.demo;
        let mut right = div().h_flex().items_center().gap_3();
        if ex.driver_installed && !ex.driver_busy {
            right = right.child(switch("sw-driver", ex.driver_use, enabled, acc, cx, |on| host::run(move |e| e.set_driver_use(on))));
        }
        if let Some(l) = label {
            right = right.child(link("omen-drv-act", l, enabled, cx, move || drv_action(state, demo)));
        }
        if !enabled {
            right = right.child(div().text_xs().text_color(muted).child("Take control first"));
        }

        let mut s = section("DRIVER", cx).child(row(title, Some(sub), right, cx));
        let ask = ui().drv_ask;
        if ask == 1 && state == Dr::Restart {
            s = s.child(
                div()
                    .v_flex()
                    .gap_2()
                    .pb_2()
                    .child(banner("Restart Windows now to finish installing the driver?".to_string(), amber()))
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .child(link("omen-drv-restart", "Restart now", true, cx, || {
                                ui().drv_ask = 0;
                                if restart_windows("finishing the driver install").is_err() {
                                    host::run(|e| e.fire_toast("Restart failed", true));
                                }
                            }))
                            .child(link("omen-drv-restart-no", "Cancel", true, cx, || ui().drv_ask = 0)),
                    ),
            );
        }
        if ask == 2 && state == Dr::Ready {
            s = s.child(
                div()
                    .v_flex()
                    .gap_2()
                    .pb_2()
                    .child(banner(
                        "Remove the driver Omen installed? Say Cancel if another program (FanControl, LibreHardwareMonitor) uses it. Without it, Omen falls back to the temperature Windows reports.".to_string(),
                        amber(),
                    ))
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .child(link("omen-drv-remove", "Remove it", enabled, cx, || {
                                ui().drv_ask = 0;
                                host::run_any(|e| {
                                    let e = e.clone();
                                    std::thread::spawn(move || {
                                        e.remove_driver(true);
                                    });
                                });
                            }))
                            .child(link("omen-drv-remove-no", "Cancel", true, cx, || ui().drv_ask = 0)),
                    ),
            );
        }
        s
    }

    pub(super) fn settings_app(&self, snap: &Snap, enabled: bool, acc: Hsla, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sv = &snap.set;
        let mut s = section("APP", cx)
            .child(row(
                "Temperature in the tray",
                Some("CPU temperature drawn on the tray icon".to_string()),
                switch("sw-tray", sv.tray_temp, enabled, acc, cx, |on| host::run(move |e| e.set_tray_temp(on))),
                cx,
            ))
            .child(row(
                "Benchmark overlay",
                Some("Warm-up, countdown and result over the game".to_string()),
                switch("sw-pill", sv.bench_pill, enabled, acc, cx, |on| host::run(move |e| e.set_bench_pill(on))),
                cx,
            ));
        if snap.light_present || sv.hide_light {
            let sub = if !sv.hide_light && !snap.light_present { "Back when Omen next starts" } else { "Turn off for a white-only backlight. Fn still switches it" };
            s = s.child(row(
                "Keyboard lighting controls",
                Some(sub.to_string()),
                switch("sw-light-page", !sv.hide_light, enabled, acc, cx, |on| host::run(move |e| e.set_hide_light(!on))),
                cx,
            ));
        }
        let poll_sel = if sv.poll_ms <= 500 { 0 } else if sv.poll_ms <= 1000 { 1 } else { 2 };
        let can_reset = matches!(snap.state, State::Active | State::ReadOnly);
        let reset_label = if host::kill_armed() { "Click again to confirm" } else { "Reset" };
        s.child(row(
            "Run Omen in the background",
            Some("Starts at login with no window and administrator rights (no question) and takes control by itself. Closing the window ends the heavy window program; a small background part keeps Omen running (fans go back to the laptop for a few seconds while it switches over).".to_string()),
            switch("sw-bg", super::background::enabled(), true, acc, cx, |on| {
                std::thread::spawn(move || {
                    if let Err(e) = super::background::set_task(on) {
                        ohman_rs::log::write(&format!("omen background task: {e}"));
                        host::run_any(move |en| en.fire_toast(&format!("Background start failed: {e}"), true));
                    }
                });
            }),
            cx,
        ))
        .child(row(
            "Exit Omen",
            Some("Stops Omen completely (fans go back to the laptop), also when it runs hidden. The battery limiter is not affected.".to_string()),
            link("omen-exit", "Exit", true, cx, super::background::request_quit),
            cx,
        ))
        .child(row(
            "Start with Windows",
            Some("Uses the limiter's own autostart setting, so there is only one".to_string()),
            div().text_color(muted).child("Limiter"),
            cx,
        ))
        .child(row(
            "Sensor refresh",
            Some("Faster costs a little battery".to_string()),
            seg("omen-poll", vec!["0.5s".into(), "1s".into(), "2s".into()], Some(poll_sel), enabled, cx, |i| {
                let ms = POLL_MS[i];
                host::run(move |e| {
                    let mut s = e.sg();
                    s.poll_ms = ms;
                    s.save();
                });
            }),
            cx,
        ))
        .child(row(
            "Reset",
            Some("Hands the laptop back to the firmware and turns Omen off, the same as the kill switch. The log is kept.".to_string()),
            link("omen-reset", reset_label, can_reset, cx, host::kill_click),
            cx,
        ))
        .child(row("Version", Some(ohman_rs::meta::VERSION.to_string()), div(), cx))
    }

    pub(super) fn settings_footer(&self, snap: &Snap, acc: Hsla, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let running = matches!(snap.state, State::Active | State::ReadOnly);
        let (diag, report, busy_d, busy_r) = {
            let u = ui();
            (u.diag.clone(), u.report.clone(), u.busy_diag, u.busy_report)
        };
        let has_diag = diag.is_some();
        let _ = acc;
        let mut d = div().v_flex().gap_3().pt_4().border_t_1().border_color(cx.theme().border);
        d = d.child(
            div()
                .h_flex()
                .items_center()
                .gap_3()
                .flex_wrap()
                .child(link("omen-diag", if has_diag { "Hide diagnostics" } else if busy_d { "running\u{2026}" } else { "Diagnostics" }, running && !busy_d, cx, move || {
                    let mut u = ui();
                    if u.diag.is_some() {
                        u.diag = None;
                        u.report = None;
                    } else {
                        u.busy_diag = true;
                        drop(u);
                        host::run_any(|e| {
                            let e = e.clone();
                            std::thread::spawn(move || {
                                let t = catch_unwind(AssertUnwindSafe(|| ohman_rs::support::diagnostics(&e))).unwrap_or_else(|_| "diagnostics failed".to_string());
                                ohman_rs::log::write(&t);
                                OUT.lock().unwrap_or_else(|x| x.into_inner()).push(Out::Diag(t));
                            });
                        });
                    }
                }))
                .child(link("omen-report", if busy_r { "collecting\u{2026}" } else { "Report Issue" }, running && !busy_r, cx, || {
                    ui().busy_report = true;
                    host::run_any(|e| {
                        let e = e.clone();
                        std::thread::spawn(move || {
                            let text = catch_unwind(AssertUnwindSafe(|| ohman_rs::support::report(&e))).unwrap_or_else(|_| "support report failed".to_string());
                            let path = ohman_rs::log::path()
                                .parent()
                                .map(|p| p.join("support-info.txt"))
                                .and_then(|p| std::fs::write(&p, &text).ok().map(|_| p.to_string_lossy().to_string()))
                                .unwrap_or_default();
                            let url = ohman_rs::support::issue_url(&e, Some(&text));
                            OUT.lock().unwrap_or_else(|x| x.into_inner()).push(Out::Report { text, path, url });
                        });
                    });
                }))
                .child(link("omen-log", "Log", true, cx, || {
                    let _ = Command::new("explorer.exe").arg(ohman_rs::log::path()).spawn();
                })),
        );
        if let Some((text, path_url)) = report {
            let mut it = path_url.splitn(2, '\n');
            let path = it.next().unwrap_or("").to_string();
            let url = it.next().unwrap_or("").to_string();
            let t2 = text.clone();
            d = d.child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(Button::new("omen-rep-copy").outline().small().label("Copy report").on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(t2.clone()));
                        cx.notify();
                    })))
                    .child(Button::new("omen-rep-open").outline().small().label("Open GitHub issue").on_click(cx.listener(move |_, _, _, cx| {
                        if !path.is_empty() {
                            let _ = Command::new("explorer.exe").arg(format!("/select,{path}")).spawn();
                        }
                        cx.open_url(&url);
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(muted).child("Copy it, then paste it into the issue, or drag support-info.txt in.")),
            );
        }
        if let Some(t) = diag {
            d = d.child(
                div()
                    .id("omen-diag-text")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(hsla(0.0, 0.0, 0.0, 0.25))
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(t),
            );
        }
        let _ = red();
        d
    }
}
