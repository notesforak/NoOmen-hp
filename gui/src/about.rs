//! About page (page 4, last row of the nav): what NoOmen is, what each part (Battery, Screen time, Omen) does and where its
//! limits are, and the "use at your own risk" notice. Text only, no readings, so it costs nothing while it is open.

use crate::Dashboard;
use crate::insights::{alpha, amber, blue, green};
use crate::theme;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, StyledExt,
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

fn card(cx: &App) -> Div {
    div()
        .v_flex()
        .w_full()
        .min_w_0()
        .gap_3()
        .p_5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(alpha(cx.theme().muted, 0.3))
}

fn label(text: &'static str, color: Hsla) -> Div {
    div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(color).child(text)
}

fn bullet(text: &'static str, color: Hsla) -> Div {
    div()
        .h_flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .h(px(21.))
                .flex()
                .items_center()
                .flex_shrink_0()
                .child(div().w(px(5.)).h(px(5.)).bg(color)),
        )
        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
}

fn bullets(items: &[&'static str], color: Hsla) -> Div {
    div().v_flex().gap_2().children(items.iter().map(|t| bullet(*t, color)))
}

/// One section card: title with an accent bar, a one-line tagline, a short intro, what it does, and where it stops.
fn block(
    cx: &App,
    color: Hsla,
    title: &'static str,
    tagline: &'static str,
    intro: &'static str,
    good: &[&'static str],
    limits: &[&'static str],
) -> Div {
    let muted = cx.theme().muted_foreground;
    card(cx)
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(color))
                .child(div().text_xl().font_family(theme::display()).child(title)),
        )
        .child(div().text_xs().text_color(muted).whitespace_normal().child(tagline))
        .child(div().whitespace_normal().child(intro))
        .child(label("WHAT IT DOES", green()))
        .child(bullets(good, green()))
        .child(label("LIMITS", amber()))
        .child(bullets(limits, amber()))
}

impl Dashboard {
    pub(crate) fn about_page(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));

        let app = card(cx)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(blue()))
                    .child(div().text_xl().font_family(theme::display()).child("NoOmen")),
            )
            .child(
                img(theme::wordmark_file())
                    .w(px(150.))
                    .h(px(147.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain),
            )
            .child(div().text_xs().text_color(muted).whitespace_normal().child(
                "BATTERY, SCREEN TIME AND OMEN CONTROL \u{b7} FREE \u{b7} NO ADS \u{b7} NO PAID VERSION \u{b7} NO LOGIN",
            ))
            .child(div().whitespace_normal().child(
                "One window with three tools for an HP laptop: a battery charge limiter, a screen-time tracker and OMEN-style performance control. No account, no ads, no sign-in. Pick a page on the left.",
            ))
            .child(bullets(
                &[
                    "Where it comes from: Omen is Ohman, which was written in C#, ported to Rust. The battery limiter comes from hp-charge-limit-rs, also Rust. NoOmen brings both into one app with a new interface built on GPUI, and adds Screen time. It was built with help from Claude, an AI assistant.",
                    "Six colour themes, switched from the bottom of the side panel.",
                    "Closing the window does not stop the battery service. When Omen is in control, a small background host can keep it running after you close the window.",
                ],
                blue(),
            ))
            .child(
                div().h_flex().flex_wrap().gap_2().child(
                    Button::new("about-link-repo-top")
                        .ghost()
                        .icon(IconName::ExternalLink)
                        .label("github.com/notesforak/NoOmen-hp")
                        .on_click(|_, _, cx| cx.open_url("https://github.com/notesforak/NoOmen-hp")),
                ),
            );

        let battery = block(
            cx,
            green(),
            "Battery",
            "CHARGE LIMITER \u{b7} KEEPS THE BATTERY FROM SITTING AT 100%",
            "Charging is held between a stop level and a start level that you choose (for example stop at 80%, start again at 70%). Less time at a full charge means less battery wear. A small background service does the work and starts with Windows.",
            &[
                "Shows charge, health, cycle count, power in and out, voltage and stored energy, as your system reports them.",
                "Charge to full pauses limiting until you press Resume or restart the PC.",
                "Choose what the battery does while the laptop is shut down, asleep, or when the service is stopped.",
                "Graphs of recent charge and usage history.",
                "Read-only diagnostics, and tools to start, stop or remove the service.",
            ],
            &[
                "It needs a laptop whose firmware allows charge control. Not every HP model does, and on some boards the hold only slows charging. Run the diagnostics and check it yourself.",
                "It only acts while the charger is plugged in. On battery it leaves the charge mode alone.",
                "The service checks about every 30 seconds, so the level can pass your limit slightly and readings can lag.",
                "Between the start and stop levels it holds, it does not charge. After sleep or a restart it applies this again: with a 70\u{2013}80% band, a battery at 75% stays at 75%. To charge from a higher level, raise the start level.",
                "Changing charge settings asks for administrator approval.",
                "While the service is stopped or removed, nothing limits charging.",
                "Anything your laptop does not report shows as \u{2014}.",
            ],
        );

        let screen_time = block(
            cx,
            blue(),
            "Screen time",
            "SCREEN TIME \u{b7} A QUIET LOOK AT HOW YOU USE THE LAPTOP",
            "Screen time adds up how long the laptop is in use each day, sorts the time by kind of app, and compares it with a daily goal you set.",
            &[
                "Today's total, your daily goal and your recent days.",
                "You can move an app to a different category.",
                "Counting runs while this window is open. \u{201c}Record all day\u{201d} on the Battery page keeps counting with the window closed, using the tray icon.",
            ],
            &[
                "Time is counted only while the window or the tray is running, so a day can show less than you really used.",
                "It is a rough guide for habits, not an exact record.",
                "Apps it does not recognise may land in the wrong category until you move them.",
            ],
        );

        let omen = block(
            cx,
            theme::accent(),
            "Omen",
            "PERFORMANCE \u{b7} MODES, FANS, POWER AND LIGHTING FOR OMEN AND VICTUS",
            "Omen talks to the laptop's firmware the same way OMEN Gaming Hub does, without the extra app. Take control once and it applies your saved settings; the kill switch hands everything back.",
            &[
                "Modes: Eco, Balanced and Performance, each remembering its own fans and power settings. Eco and Performance can also switch the screen to 60 Hz or its highest refresh rate.",
                "Alt + + changes the mode from anywhere and shows a small pop-up.",
                "Fans: Auto, Max, Manual, or your own curve. A thermal guard forces full fan speed if the CPU or chassis gets hot or the fans stall.",
                "Power gain, GPU power level and graphics mode (Hybrid, Discrete or integrated only), where your laptop offers them.",
                "Keyboard lighting editor.",
                "Live CPU and GPU temperature, fan speed and power, plus a game benchmark (Ctrl + Alt + R in a game) with average FPS, 1% lows and stutter.",
            ],
            &[
                "Built for HP OMEN and Victus laptops. Controls your firmware does not offer are hidden or read-only, and not every model has been tested.",
                "Taking control turns off OMEN Gaming Hub's background tasks. The kill switch undoes this.",
                "It needs administrator rights.",
                "Fan levels are held only while Omen is running, because the firmware forgets them after about two minutes.",
                "The screen refresh rate follows the mode only while the NoOmen window is open.",
                "Closing or reopening the window hands Omen between the window and the background host. Fans may run a little faster for a moment during the handover. This is normal.",
                "The Alt + + pop-up cannot show over a game in exclusive full screen. Use borderless or windowed full screen to see it; the mode still changes.",
                "Some boards can use an optional driver for the real CPU temperature or for fan control. It is offered in Omen Settings and never installs on its own.",
            ],
        );

        let risk = card(cx)
            .border_color(amber())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(amber()))
                    .child(div().text_xl().font_family(theme::display()).child("Use at your own risk")),
            )
            .child(div().whitespace_normal().child(
                "NoOmen changes how your laptop charges, cools and uses power by sending commands to its firmware. It is free software provided as it is, with no warranty of any kind.",
            ))
            .child(div().whitespace_normal().child(
                "The author and contributors are not responsible for any damage, data loss, extra battery wear, overheating, lost warranty or other consequence of using it. Checking that it suits your laptop is up to you.",
            ))
            .child(bullets(
                &[
                    "Try new settings while you are watching the laptop, not when you leave it unattended.",
                    "Keep the vents clear and the thermal guard on.",
                    "Back up your work before changing the graphics mode or installing a driver.",
                    "If something behaves oddly, use the kill switch in Omen, or remove the service on the Battery page.",
                    "To undo everything NoOmen did and start fresh, use Reset everything at the bottom of this page.",
                ],
                amber(),
            ))
            .child(div().text_xs().text_color(muted).whitespace_normal().child(
                "NoOmen is an independent, unofficial project. It is not affiliated with, made by, sponsored by or endorsed by HP Inc. HP, OMEN and Victus are trademarks of HP Inc. and are used only to say which laptops NoOmen is meant for.",
            ));

        let project = card(cx)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(green()))
                    .child(div().text_base().font_family(theme::display()).child("Source code and help")),
            )
            .child(div().text_sm().text_color(muted).whitespace_normal().child(
                "NoOmen is free and open source. Downloads, the source code and the place to report a problem are on GitHub.",
            ))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("about-link-repo")
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("NoOmen on GitHub")
                            .on_click(|_, _, cx| cx.open_url("https://github.com/notesforak/NoOmen-hp")),
                    )
                    .child(
                        Button::new("about-link-issues")
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("Report an issue")
                            .on_click(|_, _, cx| cx.open_url("https://github.com/notesforak/NoOmen-hp/issues")),
                    ),
            );

        let credits = card(cx)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(blue()))
                    .child(div().text_base().font_family(theme::display()).child("Credits")),
            )
            .child(div().text_sm().text_color(muted).whitespace_normal().child(
                "Omen is based on Ohman by the Ohman authors (GPL-3.0-or-later). The battery limiter is based on hp-charge-limit-rs by kralonur (MIT or Apache-2.0). NoOmen is free software under GPL-3.0-or-later.",
            ))
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("about-link-limiter")
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("hp-charge-limit-rs")
                            .on_click(|_, _, cx| cx.open_url("https://github.com/kralonur/hp-charge-limit-rs")),
                    )
                    .child(
                        Button::new("about-link-ohman")
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("Ohman")
                            .on_click(|_, _, cx| cx.open_url("https://github.com/P4R1H/Ohman")),
                    ),
            );

        div()
            .id("about")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(theme::body_px()))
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
                    .child(
                        div()
                            .h_flex()
                            .items_end()
                            .justify_between()
                            .gap_4()
                            .child(
                                div()
                                    .v_flex()
                                    .gap_1()
                                    .min_w_0()
                                    .child(div().text_3xl().font_family(theme::display()).child("ABOUT"))
                                    .child(div().text_xs().text_color(muted).child("WHAT NOOMEN DOES, AND WHERE IT STOPS")),
                            )
                            .child(div().text_xs().text_color(muted).whitespace_nowrap().child(version)),
                    )
                    .child(app)
                    .child(battery)
                    .child(screen_time)
                    .child(omen)
                    .child(risk)
                    .child(project)
                    .child(credits)
                    .child(self.reset_card(cx)),
            )
    }
}
