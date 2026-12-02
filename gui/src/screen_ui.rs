//! Screen time section of the dashboard: today's ring, top programs, the last
//! 7 days, hours of the day and a daily goal.
//!
//! Like the battery graphs, everything is drawn with plain rectangles. The
//! numbers come from `hp_charge_limit_desktop::screen`, which the tray (or the
//! dashboard, when no tray is running) fills in once a minute.
//!
//! Look (ember theme): flat square panels, hairline grids, flat square bars,
//! Anton for the big numbers. Ember orange marks "now" and the main value,
//! bone is the normal colour, amber means "more than your goal / more screen
//! time". No rounded bars, no purple or pink.

use super::Dashboard;
use super::theme;
use super::insights::{alpha, amber, blue, chip, green};
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    progress::ProgressCircle,
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hp_charge_limit_desktop::screen;

/// One id per row of the programs list (the tag buttons need fixed ids).
const TAG_IDS: [&str; 6] = [
    "app-tag-0",
    "app-tag-1",
    "app-tag-2",
    "app-tag-3",
    "app-tag-4",
    "app-tag-5",
];
/// Height in px of the bars in the 7-day graph.
const BAR_H: f32 = 120.0;
/// Height in px of the 24-hour graph.
const HOUR_H: f32 = 74.0;

/// Dim text colour of the theme (secondary values, other days).
fn dim() -> Hsla {
    super::theme::color(super::theme::current().muted)
}

fn palette(i: usize) -> Hsla {
    match i % 5 {
        0 => blue(),
        1 => green(),
        2 => dim(),
        3 => amber(),
        _ => alpha(green(), 0.45),
    }
}

/// The flat square panel used by every block of this section.
macro_rules! card {
    ($cx:expr) => {
        div()
            .v_flex()
            .gap_3()
            .p_5()
            .rounded_sm()
            .border_1()
            .border_color($cx.theme().border)
            .bg(alpha($cx.theme().muted, 0.3))
    };
}

fn eyebrow(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// A thin horizontal bar filled up to `frac` (0 to 1). Flat and square.
fn meter(frac: f32, color: Hsla, height: f32, track: Hsla) -> impl IntoElement {
    div().w_full().h(px(height)).bg(track).child(
        div()
            .h(px(height))
            .w(relative(frac.clamp(0.0, 1.0)))
            .bg(color),
    )
}

/// A 1 px line across a plot, `top` px from its top edge.
fn hairline(top: f32, color: Hsla) -> impl IntoElement {
    div()
        .absolute()
        .top(px(top))
        .left_0()
        .right_0()
        .h(px(1.))
        .bg(color)
}

/// Bars standing on a hairline grid (top, middle and a stronger baseline).
/// Every bar must be a column that is `flex_1` wide and as tall as its value.
fn plot<I, E>(height: f32, bars: I, cx: &App) -> impl IntoElement
where
    I: IntoIterator<Item = E>,
    E: IntoElement,
{
    let theme = cx.theme();
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(hairline(0.0, alpha(theme.border, 0.9)))
        .child(hairline(height / 2.0, alpha(theme.border, 0.5)))
        .child(hairline(
            height - 1.0,
            alpha(theme.muted_foreground, 0.45),
        ))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .h_flex()
                .items_end()
                .children(bars),
        )
}

/// Two blocks side by side, or one under the other in a narrow window.
fn columns(compact: bool, left: impl IntoElement, right: impl IntoElement) -> impl IntoElement {
    div()
        .h_flex()
        .items_start()
        .gap_4()
        .when(compact, |this| this.flex_col().items_stretch())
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

impl Dashboard {
    /// Re-reads the saved screen time now and then (the tray writes it).
    pub(super) fn reload_screen(&mut self, cx: &mut Context<Self>) {
        let now = hp_charge_limit_desktop::recorder::now_secs();
        if now < self.screen_loaded_at + 20 {
            return;
        }
        self.screen_loaded_at = now;
        let fresh = screen::load();
        if fresh != self.screen {
            self.screen = fresh;
            cx.notify();
        }
    }

    fn set_goal(&mut self, minutes: u32) {
        match screen::set_goal_minutes(minutes) {
            Ok(()) => self.goal_min = minutes,
            Err(error) => self.notice = Some((true, error)),
        }
    }

    fn cycle_category(&mut self, app: &str) {
        let next = screen::category_of(app, &self.screen_overrides).next();
        match screen::set_category(app, next) {
            Ok(()) => {
                self.screen_overrides.insert(app.to_string(), next);
            }
            Err(error) => self.notice = Some((true, error)),
        }
    }

    /// The Screen time tab: screen time and its two controls (track on/off, erase history). Quick clean now lives on the Omen home.
    pub(super) fn wellbeing_page(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .id("wellbeing")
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
                    .child(self.screen_section(compact, cx))
                    .child(
                        card!(cx)
                            .child(eyebrow("SCREEN TIME SETTINGS", cx))
                            .child(
                                Checkbox::new("track-screen")
                                    .w_full()
                                    .text_sm()
                                    .checked(self.track_screen)
                                    .label("Track screen time (which program is in front)")
                                    .on_click(cx.listener(|view, checked, _, cx| {
                                        match screen::set_tracking(*checked) {
                                            Ok(()) => {
                                                view.track_screen = *checked;
                                                view.notice = Some((
                                                    false,
                                                    if *checked {
                                                        "Screen time tracking is on.".into()
                                                    } else {
                                                        "Screen time tracking is off. Nothing new is counted.".into()
                                                    },
                                                ));
                                            }
                                            Err(error) => view.notice = Some((true, error)),
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(div().text_xs().text_color(muted).whitespace_normal().child("Only the program's file name (for example chrome) is saved, on this PC. It counts while your screen is in use, also when you only read or watch. It pauses when the PC is locked or asleep, or after 30 minutes with no keyboard or mouse."))
                            .child(
                                div().h_flex().child(
                                    Button::new("clear-screen")
                                        .ghost()
                                        .label(if self.clear_armed {
                                            "Click again to erase screen-time history"
                                        } else {
                                            "Erase screen-time history"
                                        })
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            if view.clear_armed {
                                                screen::clear();
                                                view.screen = Default::default();
                                                view.clear_armed = false;
                                                view.notice = Some((false, "Screen-time history erased.".into()));
                                            } else {
                                                view.clear_armed = true;
                                            }
                                            cx.notify();
                                        })),
                                ),
                            ),
                    )
                    .when_some(
                        self.notice.clone().filter(|(error, _)| *error),
                        |this, (error, message)| this.child(Self::feedback(error, message, cx)),
                    ),
            )
    }

    pub(super) fn screen_section(&self, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let today = screen::local_day_now();
        div()
            .v_flex()
            .gap_4()
            .child(self.screen_header(today, cx))
            .child(self.screen_ring_card(today, compact, cx))
            .child(columns(
                compact,
                self.screen_week_card(today, cx),
                div()
                    .v_flex()
                    .gap_4()
                    .child(self.screen_top_app_card(today, cx))
                    .child(self.screen_goal_card(today, cx)),
            ))
            .child(self.screen_hours_card(today, cx))
            .child(self.screen_apps_card(today, cx))
    }

    fn screen_header(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (_, month, day) = screen::date_of(today);
        let greeting = match screen::hour_now() {
            5..=11 => "GOOD MORNING",
            12..=16 => "GOOD AFTERNOON",
            17..=21 => "GOOD EVENING",
            _ => "GOOD NIGHT",
        };
        div()
            .v_flex()
            .gap_1()
            .child(div().text_3xl().font_family(theme::display()).child("SCREEN TIME"))
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · {}, {} {} · YOUR SCREEN TIME AT A GLANCE",
                greeting,
                screen::weekday_full(today),
                screen::month_name(month),
                day
            ).to_uppercase()))
            .when(!self.track_screen, |this| {
                this.child(div().h_flex().child(chip(
                    "Screen time tracking is off".to_string(),
                    amber(),
                    cx,
                )))
            })
    }

    /// Big ring with today's total, comparisons and the split across top programs.
    fn screen_ring_card(&self, today: u32, compact: bool, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let total = self.screen.day_seconds(today);
        let goal_secs = self.goal_min * 60;
        let basis = if goal_secs > 0 {
            goal_secs as f32
        } else {
            8.0 * 3600.0
        };
        let percent = (total as f32 / basis * 100.0).clamp(0.0, 100.0);
        let over = goal_secs > 0 && total > goal_secs;
        // Ember normally, amber once the goal is passed.
        let color = if over { amber() } else { blue() };
        let under_ring = if goal_secs > 0 {
            format!("of {} goal", screen::fmt_duration(goal_secs))
        } else {
            "No goal set".to_string()
        };

        // Today is still running, so compare with the other days at the same
        // time of day, not with their full total.
        let now_hour = screen::hour_now();
        let into_hour = screen::secs_into_hour_now();
        let yesterday =
            self.screen
                .seconds_until(today.saturating_sub(1), now_hour, into_hour);
        let last_week =
            self.screen
                .seconds_until(today.saturating_sub(7), now_hour, into_hour);
        // More screen time than before = amber, less = bone, no data = grey.
        let (vs_yesterday, vs_yesterday_color) = if yesterday == 0 {
            ("No data for yesterday".to_string(), muted)
        } else if total >= yesterday {
            (
                format!("+{} vs yesterday so far", screen::fmt_duration(total - yesterday)),
                amber(),
            )
        } else {
            (
                format!("−{} vs yesterday so far", screen::fmt_duration(yesterday - total)),
                green(),
            )
        };
        let (vs_week, vs_week_color) = if last_week == 0 {
            ("No data for last week".to_string(), muted)
        } else {
            let change = (total as f32 - last_week as f32) / last_week as f32 * 100.0;
            if change >= 0.0 {
                (
                    format!("{change:.0}% more than last {} so far", screen::weekday_name(today)),
                    amber(),
                )
            } else {
                (
                    format!("{:.0}% less than last {} so far", -change, screen::weekday_name(today)),
                    green(),
                )
            }
        };

        let apps = self.screen.top_apps(today);
        let top: Vec<(String, u32)> = apps.iter().take(3).cloned().collect();
        let shown: u32 = top.iter().map(|app| app.1).sum();
        let other = total.saturating_sub(shown);
        let mut segments: Vec<(u32, Hsla)> = top
            .iter()
            .enumerate()
            .map(|(i, app)| (app.1, palette(i)))
            .collect();
        if other > 0 {
            segments.push((other, alpha(muted, 0.5)));
        }
        let bar_total = total.max(1) as f32;
        let split = segments.into_iter().map(move |(secs, segment_color)| {
            div()
                .h(px(10.))
                .w(relative(secs as f32 / bar_total))
                .bg(segment_color)
        });
        let legend = top.iter().enumerate().map(|(i, app)| {
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .child(div().w(px(8.)).h(px(8.)).bg(palette(i)))
                .child(screen::pretty_name(&app.0))
                .child(
                    div()
                        .text_color(muted)
                        .child(screen::fmt_duration(app.1)),
                )
        });
        let hint = if self.screen.has_any() {
            None
        } else if self.track_screen {
            Some("Nothing counted yet. Screen time is recorded while the tray (or this window) is running and you are using your PC. Programs appear within a minute or two.")
        } else {
            Some("Screen time tracking is off. Turn it on under Preferences & help to start counting.")
        };

        div()
            .h_flex()
            .items_center()
            .gap_5()
            .p_5()
            .rounded_sm()
            .border_1()
            .border_color(border)
            .bg(alpha(cx.theme().muted, 0.3))
            .when(compact, |this| this.flex_col().items_stretch().p_4())
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .w(px(168.))
                    .flex_shrink_0()
                    .when(compact, |this| this.w_full())
                    .child(
                        ProgressCircle::new("screen-ring")
                            .value(percent)
                            .with_size(px(160.))
                            .color(color)
                            .child(
                                div()
                                    .v_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_2xl()
                                            .line_height(relative(1.0))
                                            .font_family(theme::display())
                                            .whitespace_nowrap()
                                            .child(screen::fmt_duration(total)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .whitespace_nowrap()
                                            .text_color(muted)
                                            .child(under_ring),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_center()
                    .gap_3()
                    .when(compact, |this| this.flex_none().w_full())
                    .child(eyebrow("TODAY · SCREEN TIME", cx))
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(chip(vs_yesterday, vs_yesterday_color, cx))
                            .child(chip(vs_week, vs_week_color, cx)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Split across your top apps"),
                    )
                    .child(div().h_flex().w_full().children(split))
                    .when(total == 0, |this| {
                        this.child(div().h(px(10.)).w_full().bg(alpha(muted, 0.25)))
                    })
                    .child(div().h_flex().gap_4().flex_wrap().children(legend))
                    .when_some(hint, |this, text| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(text),
                        )
                    }),
            )
    }

    /// Bars for the last 7 days, today on the right (ember). Hairline grid behind.
    fn screen_week_card(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let foreground = cx.theme().foreground;
        let days: Vec<(u32, u32)> = (0..7u32)
            .map(|i| {
                let day = today.saturating_sub(6 - i);
                (day, self.screen.day_seconds(day))
            })
            .collect();
        let week_total: u32 = days.iter().map(|d| d.1).sum();
        let active_days = days.iter().filter(|d| d.1 > 0).count().max(1) as u32;
        let average = week_total / active_days;
        let max = days.iter().map(|d| d.1).max().unwrap_or(0).max(3600) as f32;
        let values: Vec<_> = days
            .iter()
            .map(|(_, secs)| {
                div()
                    .h_flex()
                    .justify_center()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(screen::fmt_compact(*secs))
            })
            .collect();
        let bars: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, (_, secs))| {
                let is_today = i == 6;
                let height = if *secs == 0 {
                    2.0
                } else {
                    (*secs as f32 / max * (BAR_H - 2.0)).max(6.0)
                };
                let bar_color = if is_today { blue() } else { alpha(dim(), 0.55) };
                div()
                    .flex_1()
                    .min_w_0()
                    .px_3()
                    .child(div().w_full().h(px(height)).bg(bar_color))
            })
            .collect();
        let labels: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, (day, _))| {
                div()
                    .h_flex()
                    .justify_center()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(if i == 6 { foreground } else { muted })
                    .child(screen::weekday_name(*day).to_uppercase())
            })
            .collect();
        card!(cx)
            .child(eyebrow("LAST 7 DAYS", cx))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_2xl()
                            .font_family(theme::display())
                            .child(screen::fmt_duration(week_total)),
                    )
                    .child(div().text_sm().text_color(muted).child(format!(
                        "· {} a day on average",
                        screen::fmt_duration(average)
                    ))),
            )
            .child(div().h_flex().w_full().children(values))
            .child(plot(BAR_H, bars, cx))
            .child(div().h_flex().w_full().children(labels))
    }

    fn screen_top_app_card(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let total = self.screen.day_seconds(today);
        let apps = self.screen.top_apps(today);
        let empty = apps.is_empty();
        let first = apps.first().cloned();
        card!(cx)
            .child(eyebrow("MOST USED TODAY", cx))
            .when_some(first, |this, (name, secs)| {
                let pretty = screen::pretty_name(&name);
                let initial = pretty
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                let share = if total > 0 {
                    secs as f32 / total as f32
                } else {
                    0.0
                };
                this.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size_12()
                                .flex_shrink_0()
                                .rounded_sm()
                                .border_1()
                                .border_color(alpha(blue(), 0.6))
                                .bg(alpha(blue(), 0.15))
                                .child(div().text_xl().font_family(theme::display()).child(initial)),
                        )
                        .child(
                            div()
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(pretty))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("{:.0}% of today", share * 100.0)),
                                ),
                        )
                        .child(
                            div()
                                .text_xl()
                                .font_family(theme::display())
                                .child(screen::fmt_duration(secs)),
                        ),
                )
                .child(meter(share, blue(), 6.0, alpha(muted, 0.25)))
            })
            .when(empty, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("No programs counted yet today."),
                )
            })
    }

    fn screen_goal_card(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let total = self.screen.day_seconds(today);
        let goal_secs = self.goal_min * 60;
        let fraction = if goal_secs > 0 {
            total as f32 / goal_secs as f32
        } else {
            0.0
        };
        // Bone while under the goal, amber once it is passed.
        let color = if goal_secs > 0 && total > goal_secs {
            amber()
        } else {
            green()
        };
        let status = if goal_secs == 0 {
            "No goal set. Add one to follow your progress.".to_string()
        } else if total >= goal_secs {
            format!("Goal passed by {}", screen::fmt_duration(total - goal_secs))
        } else {
            format!("{} left today", screen::fmt_duration(goal_secs - total))
        };
        card!(cx)
            .child(eyebrow("DAILY GOAL", cx))
            .child(meter(fraction, color, 8.0, alpha(muted, 0.25)))
            .child(div().text_sm().text_color(muted).child(status))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("goal-less")
                            .ghost()
                            .label("− 30 min")
                            .disabled(self.goal_min == 0)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.set_goal(view.goal_min.saturating_sub(30));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("goal-more")
                            .ghost()
                            .label("+ 30 min")
                            .on_click(cx.listener(|view, _, _, cx| {
                                let next = if view.goal_min == 0 {
                                    240
                                } else {
                                    (view.goal_min + 30).min(960)
                                };
                                view.set_goal(next);
                                cx.notify();
                            })),
                    ),
            )
    }

    /// 24 thin bars: how much screen time in each hour of today. The current hour is ember.
    fn screen_hours_card(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let hours = self.screen.hour_seconds(today);
        let max = hours.iter().copied().max().unwrap_or(0).max(600) as f32;
        let current = usize::from(screen::hour_now());
        let bars: Vec<_> = (0..24usize)
            .map(|hour| {
                let secs = hours[hour];
                let height = if secs == 0 {
                    2.0
                } else {
                    (secs as f32 / max * (HOUR_H - 2.0)).max(4.0)
                };
                let color = if hour == current {
                    blue()
                } else if secs > 0 {
                    alpha(dim(), 0.75)
                } else {
                    alpha(muted, 0.3)
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .px_0p5()
                    .child(div().w_full().h(px(height)).bg(color))
            })
            .collect();
        card!(cx)
            .child(eyebrow("TODAY BY HOUR", cx))
            .child(plot(HOUR_H, bars, cx))
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .child("12 AM")
                    .child("6 AM")
                    .child("12 PM")
                    .child("6 PM")
                    .child("11 PM"),
            )
    }

    /// Programs used today, with a tag you click to change the category.
    fn screen_apps_card(&self, today: u32, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let apps = self.screen.top_apps(today);
        let max = apps.first().map_or(1, |app| app.1).max(1) as f32;
        let rows: Vec<_> = apps
            .iter()
            .take(TAG_IDS.len())
            .enumerate()
            .map(|(i, app)| {
                let category = screen::category_of(&app.0, &self.screen_overrides);
                let key = app.0.clone();
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(8.)).h(px(8.)).flex_shrink_0().bg(palette(i)))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().child(screen::pretty_name(&app.0)))
                            .child(meter(app.1 as f32 / max, palette(i), 4.0, alpha(muted, 0.25))),
                    )
                    .child(
                        div()
                            .w(px(84.))
                            .text_right()
                            .whitespace_nowrap()
                            .text_color(muted)
                            .child(screen::fmt_duration(app.1)),
                    )
                    .child(
                        Button::new(TAG_IDS[i])
                            .ghost()
                            .label(category.label())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.cycle_category(&key);
                                cx.notify();
                            })),
                    )
            })
            .collect();
        let empty = rows.is_empty();
        card!(cx)
            .child(eyebrow("PROGRAMS TODAY", cx))
            .children(rows)
            .when(empty, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Programs you use will be listed here."),
                )
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child("Click a tag to switch a program between Neutral, Work and Entertainment. Time counts while your screen is in use, also when you only read or watch. It pauses when the PC is locked or asleep, or after 30 minutes with no keyboard or mouse (video players: 2 hours), or when your screen-off time runs out, whichever comes first."),
            )
    }
}
