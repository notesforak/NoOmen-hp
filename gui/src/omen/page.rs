//! Omen page shell (stage S3): the kill-switch bar at the top (not working
//! yet, comes in S5), the title, and a placeholder card. Later stages fill in
//! Home, Fans, Lighting and Settings. Nothing here talks to the laptop.

use crate::Dashboard;
use super::host::{self, State};
use crate::insights::{alpha, amber, chip, green};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

/// The 100 ms repaint ticker for the Lighting page's live effect preview is started once.
static ANIM: AtomicBool = AtomicBool::new(false);

/// Which Omen sub-page is open: 0 Home, 1 Fans, 2 Lighting, 3 Settings, 4 Benchmark.
pub(super) static SUB: AtomicI32 = AtomicI32::new(0);

/// When this window started (first Omen tick or first draw of the Omen page): the "Starting Omen…" screen is shown only for the
/// first seconds, so a board that really stays read-only still gets its normal screen and its real error afterwards.
static BOOT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
const BOOT_SCREEN: Duration = Duration::from_secs(8);

fn temp(x: f64) -> String {
    if x.is_nan() { "—".to_string() } else { format!("{x:.0} °C") }
}

fn status_texts(snap: &host::Snap) -> (String, String) {
    match &snap.state {
        State::NotStarted | State::Starting => ("Omen is starting".into(), "Connecting to the laptop in read-only mode…".into()),
        State::Arming => ("Omen is taking control".into(), "Starting the engine and applying your Omen settings… this takes a few seconds.".into()),
        State::Active => ("Omen is active".into(), String::new()),
        State::Resetting => ("Omen is resetting".into(), "Kill switch pressed: handing the laptop back to the firmware…".into()),
        State::Off => ("Omen is off".into(), "The kill switch was used. Omen stays off until it is turned on again.".into()),
        State::Blocked(m) => ("Omen cannot start".into(), m.clone()),
        State::Failed(m) => ("Omen failed to start".into(), m.clone()),
        State::ReadOnly => {
            let Some(st) = &snap.status else {
                return ("Omen is read-only".into(), "Reading the laptop…".into());
            };
            let mut parts = vec![format!("{} · board {} · {}", st.model, st.board, st.profile)];
            if st.read_only {
                parts.push("This board is not on the verified list, so it stays read-only.".into());
            }
            if let Some(f) = snap.fans {
                parts.push(format!("Fans {} / {} (x100 rpm)", f[0], f[1]));
            }
            if let Some(s) = &snap.sensors {
                parts.push(format!("CPU {} · GPU {}", temp(s.cpu_temp), temp(s.gpu_temp)));
            }
            if let Some(a) = snap.ambient {
                parts.push(format!("Ambient {a} °C"));
            }
            parts.push("Read-only: nothing is written to your laptop.".into());
            ("Omen is connected (read-only)".into(), parts.join(" · "))
        }
    }
}

impl Dashboard {
    /// Called every second by the dashboard's poll loop: starts the engine when the Omen tab is open and keeps it redrawing.
    pub(crate) fn omen_tick(&mut self, cx: &mut Context<Self>) {
        // "Reset everything" is running (About page): nothing may start the engine again or write the status files being deleted
        if crate::reset::busy() {
            return;
        }
        // background: tell the tray we are alive (window side), and honour "Exit Omen" from Settings or the tray
        super::background::alive_tick();
        BOOT.get_or_init(std::time::Instant::now);
        // a start with --omen is a hand-over from the host: it opens where the tray asked (Battery for "Open dashboard", the Omen tab
        // for the Omen menu, the OMEN key or a benchmark). Omen itself starts and takes control either way (wants_omen below).
        if super::background::take_start_on_omen() {
            self.page = if super::background::take_landing_omen() { 2 } else { 0 };
        }
        // S16: commands from the tray's Omen menu (omen.cmd) and the status line the tray shows (omen.status)
        let tray_show = super::tray_cmd::poll();
        if super::background::quit_requested() {
            super::exit_all();
            cx.quit();
            return;
        }
        super::tray_cmd::write_status();
        // The screen's refresh rate follows the Omen mode (tick boxes under Eco and Performance on Home), whatever changed the mode:
        // the buttons, a hotkey, the OMEN key or the tray menu. The first reading after taking control never changes the screen.
        {
            static LAST_MODE: AtomicI32 = AtomicI32::new(-1);
            let s = host::snapshot();
            if s.state == State::Active {
                let last = LAST_MODE.swap(s.mode_index, Ordering::Relaxed);
                if last != -1 && last != s.mode_index {
                    use hp_charge_limit_desktop::system::PowerMode;
                    let mode = match s.mode_index {
                        0 => Some(PowerMode::Efficiency),
                        2 => Some(PowerMode::Performance),
                        _ => None,
                    };
                    if let Some(mode) = mode {
                        std::thread::spawn(move || {
                            let _ = hp_charge_limit_desktop::system::apply_rate_for_mode(mode);
                        });
                    }
                }
            } else {
                LAST_MODE.store(-1, Ordering::Relaxed);
            }
        }
        // Omen is wanted from the start (switch on, or a hand-over from the host): it starts by itself and takes control once per start
        if super::background::wants_omen() {
            host::ensure_started();
            if host::snapshot().state == State::ReadOnly && super::background::auto_arm_due() {
                host::arm();
            }
        }
        // S14: the OMEN key was set to "Show": bring the dashboard to the front on the Omen tab
        // S15: a benchmark start that could not begin (PresentMon missing) does the same, on the Benchmark sub-page
        let nav = super::bench_ctl::take_nav();
        let omen_asked = super::keys::take_show() || nav;
        if omen_asked || tray_show {
            super::background::show(); // it may be hidden
            // "Open dashboard" only brings the window to the front; the Omen menu, the OMEN key and benchmarks go to the Omen tab
            if super::background::take_landing_omen() || omen_asked {
                self.page = 2;
            }
            cx.activate(true);
            cx.notify();
        }
        if self.page == 2 {
            host::ensure_started();
            if !ANIM.swap(true, Ordering::SeqCst) {
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_millis(100)).await;
                        let gone = this
                            .update(cx, |_, cx| {
                                if super::keymap::want_fast() {
                                    cx.notify();
                                }
                            })
                            .is_err();
                        if gone {
                            break;
                        }
                    }
                })
                .detach();
            }
            cx.notify();
        }
    }

    pub(crate) fn omen_page(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let border = cx.theme().border;
        let card_bg = alpha(cx.theme().muted, 0.3);

        let snap = host::snapshot();
        let (mut state_text, mut state_color) = match &snap.state {
            State::NotStarted | State::Starting => ("Starting", muted),
            State::ReadOnly => ("Read-only", green()),
            State::Resetting => ("Resetting", amber()),
            State::Arming => ("Taking control", amber()),
            State::Active => ("Active", green()),
            State::Off => ("Off", muted),
            State::Blocked(_) => ("Blocked", amber()),
            State::Failed(_) => ("Failed", danger),
        };
        let (mut title_text, mut body_text) = status_texts(&snap);
        // The hand-over (tray, OMEN key, logon task) opens the window read-only for a second or two, then Omen takes control by itself.
        // Until then show "Starting Omen…" instead of Read-only, the empty BIOS banner and the Take control button. After a few seconds
        // (or when Omen is not wanted, or it failed) the normal screen and its real message come back: that is the fallback.
        let booting = super::background::wants_omen()
            && matches!(snap.state, State::NotStarted | State::Starting | State::ReadOnly | State::Arming)
            && BOOT.get_or_init(std::time::Instant::now).elapsed() < BOOT_SCREEN;
        if booting {
            state_text = "Starting";
            state_color = muted;
            title_text = "Starting Omen…".into();
            body_text = "Taking control and applying your saved Omen settings. This takes a second or two.".into();
        }
        let can_kill = matches!(snap.state, State::ReadOnly | State::Active) && !booting;
        let is_off = snap.state == State::Off;
        let kill_label = if host::kill_armed() { "Click again to confirm" } else { "Kill switch - reset and turn Omen off" };

        // Always the last thing on every Omen page (below the sub-page), no longer on top.
        let kill_bar = div()
            .h_flex()
            .items_center()
            .gap_4()
            .p_4()
            .rounded_sm()
            .border_1()
            .border_color(danger)
            .bg(alpha(danger, 0.1))
            .when(compact, |this| this.flex_col().items_stretch())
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
                            .size_10()
                            .flex_shrink_0()
                            .rounded_lg()
                            .bg(alpha(danger, 0.25))
                            .child(Icon::new(IconName::CircleAlert).size_5().text_color(danger)),
                    )
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child("Kill switch"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child("Resets Omen to a safe state and turns it off. The log is kept. Needs a second click to confirm."),
                            ),
                    ),
            )
            .child(
                Button::new("omen-kill")
                    .outline()
                    .flex_shrink_0()
                    .icon(IconName::CircleAlert)
                    .label(kill_label)
                    .disabled(!can_kill)
                    .on_click(cx.listener(|_, _, _, cx| {
                        host::kill_click();
                        cx.notify();
                    })),
            );

        let header = div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_3xl().font_family(crate::theme::display()).child("OMEN"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("MODES, FANS AND LIGHTING FOR HP OMEN AND VICTUS LAPTOPS"),
                    ),
            )
            .child(chip(state_text.to_string(), state_color, cx));

        let placeholder = div()
            .v_flex()
            .w_full()
            .gap_3()
            .p_5()
            .rounded_xl()
            .border_1()
            .border_color(border)
            .bg(card_bg)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .when(booting, |this| this.child(Icon::new(IconName::LoaderCircle).size_5().text_color(muted)))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title_text),
                    ),
            )
            .child(
                div()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(body_text),
            )
            .when(is_off, |this| {
                this.child(
                    Button::new("omen-on")
                        .primary()
                        .icon(IconName::Play)
                        .label("Turn Omen on")
                        .on_click(cx.listener(|_, _, _, cx| {
                            host::turn_on();
                            cx.notify();
                        })),
                )
            });

        div()
            .id("omen")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(crate::theme::body_px()))
            .line_height(relative(1.5))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .min_w_0()
                    .max_w(px(crate::theme::PAGE_MAX_W))
                    .mx_auto()
                    .p_6()
                    .gap_5()
                    .when(compact, |this| this.p_4().gap_4())
                    .child(header)
                    .when(!can_kill, |this| this.child(placeholder))
                    .when(can_kill, |this| {
                        let sub = SUB.load(Ordering::Relaxed);
                        let mut tabs = div().h_flex().gap_2();
                        for (i, (id, name)) in [("omen-sub-home", "Home"), ("omen-sub-fans", "Fans"), ("omen-sub-light", "Lighting"), ("omen-sub-set", "Settings"), ("omen-sub-bench", "Benchmark")].into_iter().enumerate() {
                            let b = if sub == i as i32 { Button::new(id).primary() } else { Button::new(id).outline() };
                            tabs = tabs.child(b.label(name).on_click(cx.listener(move |_, _, _, cx| {
                                SUB.store(i as i32, Ordering::Relaxed);
                                cx.notify();
                            })));
                        }
                        let body = match sub {
                            1 => self.omen_fans(&snap, compact, cx).into_any_element(),
                            2 => self.omen_lighting(&snap, compact, cx).into_any_element(),
                            3 => self.omen_settings(&snap, compact, cx).into_any_element(),
                            4 => self.omen_bench(&snap, compact, cx),
                            _ => self.omen_home(&snap, compact, cx).into_any_element(),
                        };
                        this.child(tabs).child(body)
                    })
                    .child(kill_bar),
            )
    }
}
