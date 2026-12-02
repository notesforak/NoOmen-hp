#![cfg_attr(windows, windows_subsystem = "windows")]

mod about;
mod assets;
mod backend;
mod insights;
mod laptop_ui;
mod omen;
mod reset;
mod screen_ui;
mod settings;
mod theme;
mod tools;

use backend::Snapshot;
use insights::{Accum, Day, Flow, Pt, Sample};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    progress::ProgressCircle,
    scroll::ScrollableElement,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hp_charge_limit_desktop::{self as desktop, Action, ChargeSettings, ServiceStatus};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STATUS_REFRESH: Duration = Duration::from_secs(5);
const COUNTDOWN_TICK: Duration = Duration::from_secs(1);

fn seconds_until_check(deadline: Option<u64>, now: SystemTime) -> Option<u64> {
    let now_ms = u64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    Some(deadline?.saturating_sub(now_ms).div_ceil(1_000))
}

fn next_check_copy(deadline: Option<u64>, now: SystemTime) -> String {
    match seconds_until_check(deadline, now) {
        Some(0) => "Waiting for the next service check… Battery readings may lag.".into(),
        Some(seconds) => format!("Next service check in {seconds}s. Battery readings may lag."),
        None => {
            "Mode changes are picked up on the service’s next check. Countdown unavailable.".into()
        }
    }
}

struct Dashboard {
    snapshot: Snapshot,
    loaded: bool,
    refreshing: bool,
    applying: Option<Action>,
    notice: Option<(bool, String)>,
    tool_report: Option<(Action, bool, String)>,
    watch_report: Option<(bool, String)>,
    watch_task: Option<Task<()>>,
    #[cfg(target_os = "linux")]
    notifications: Option<Task<()>>,
    #[cfg(target_os = "linux")]
    notification_error: Option<String>,
    advanced_open: bool,
    history: Vec<Sample>,
    live: Vec<Pt>,
    days: Vec<Day>,
    acc: Accum,
    insight_tab: u8,
    settings_revision: u64,
    diagnostics_passed: bool,
    setup_consent: bool,
    settings_draft: Option<ChargeSettings>,
    tray_autostart: bool,
    record_all_day: bool,
    screen: desktop::screen::Data,
    screen_overrides: std::collections::BTreeMap<String, desktop::screen::Category>,
    track_screen: bool,
    goal_min: u32,
    clear_armed: bool,
    screen_loaded_at: u64,
    refresh_task: Option<Task<()>>,
    /// 0 = dashboard, 1 = Laptop control page, 2 = Omen page, 3 = Screen time, 4 = About.
    page: u8,
    /// The theme list in the side panel is open.
    theme_open: bool,
    sys: Option<desktop::system::Reading>,
    sys_busy: bool,
    sys_task: Option<Task<()>>,
    /// Laptop, CPU and GPU names for the side panel (read once, in the background).
    hw: Option<desktop::system::Names>,
    hw_task: Option<Task<()>>,
    sys_at: Option<Instant>,
    cpu_hist: Vec<f32>,
    gpu_hist: Vec<f32>,
    cleaning: bool,
    clean_note: Option<(bool, String)>,
    power_busy: bool,
    power_note: Option<(bool, String)>,
    laptop_adv: bool,
    net_prev: Option<(Instant, u64, u64)>,
    net_down: Option<f32>,
    net_up: Option<f32>,
    net_hist: Vec<f32>,
    rate_busy: bool,
    rate_note: Option<(bool, String)>,
    temp_busy: bool,
    temp_note: Option<(bool, String)>,
    eff_hz: bool,
    perf_hz: bool,
    _poll: Task<()>,
}

impl Dashboard {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_bounds(window, |_, _, cx| cx.notify())
            .detach();
        // Counts screen time while this window is open, unless the tray is
        // already doing it (the same seconds are never counted twice).
        std::thread::spawn(|| desktop::screen::run(false, || true));
        let poll = cx.spawn(async move |this, cx| {
            let mut refresh_at = Instant::now();
            let mut requested_deadline = None;
            loop {
                if this
                    .update(cx, |view, cx| {
                        view.reload_screen(cx);
                        view.poll_system(cx);
                        view.omen_tick(cx);
                        if view.hw_task.is_none() {
                            view.load_names(cx);
                        }
                        let deadline = view.snapshot.next_check_unix_ms;
                        let due = deadline != requested_deadline
                            && seconds_until_check(deadline, SystemTime::now()) == Some(0);
                        let now = Instant::now();
                        if (now >= refresh_at || due) && !view.refreshing && view.applying.is_none()
                        {
                            view.refresh(cx);
                            refresh_at = now + STATUS_REFRESH;
                            if due {
                                requested_deadline = deadline;
                            }
                        }
                        if deadline.is_some() {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(COUNTDOWN_TICK).await;
            }
        });
        Self {
            tray_autostart: desktop::autostart_enabled(),
            record_all_day: desktop::recorder::enabled(),
            screen: desktop::screen::load(),
            screen_overrides: desktop::screen::load_overrides(),
            track_screen: desktop::screen::tracking_enabled(),
            goal_min: desktop::screen::goal_minutes(),
            history: insights::load_history(),
            days: insights::load_days(),
            ..Self::initial(poll)
        }
    }

    fn initial(poll: Task<()>) -> Self {
        Self {
            snapshot: Snapshot::default(),
            loaded: false,
            refreshing: false,
            applying: None,
            notice: None,
            tool_report: None,
            watch_report: None,
            watch_task: None,
            #[cfg(target_os = "linux")]
            notifications: None,
            #[cfg(target_os = "linux")]
            notification_error: None,
            advanced_open: false,
            history: Vec::new(),
            live: Vec::new(),
            days: Vec::new(),
            acc: Accum::default(),
            insight_tab: 0,
            settings_revision: 0,
            diagnostics_passed: false,
            setup_consent: false,
            settings_draft: None,
            tray_autostart: false,
            record_all_day: false,
            screen: Default::default(),
            screen_overrides: Default::default(),
            track_screen: false,
            goal_min: 0,
            clear_armed: false,
            screen_loaded_at: 0,
            refresh_task: None,
            page: 0,
            theme_open: false,
            sys: None,
            sys_busy: false,
            sys_task: None,
            hw: None,
            hw_task: None,
            sys_at: None,
            cpu_hist: Vec::new(),
            gpu_hist: Vec::new(),
            cleaning: false,
            clean_note: None,
            power_busy: false,
            power_note: None,
            laptop_adv: false,
            net_prev: None,
            net_down: None,
            net_up: None,
            net_hist: Vec::new(),
            rate_busy: false,
            rate_note: None,
            temp_busy: false,
            temp_note: None,
            eff_hz: hp_charge_limit_desktop::system::rate_ticks().0,
            perf_hz: hp_charge_limit_desktop::system::rate_ticks().1,
            _poll: poll,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.applying.is_some() {
            return;
        }
        self.refreshing = true;
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let snapshot = cx.background_spawn(async { Snapshot::read() }).await;
            let _ = this.update(cx, |view, cx| {
                view.update_snapshot(snapshot);
                view.loaded = true;
                view.refreshing = false;
                cx.notify();
            });
        }));
    }

    fn can_toggle_bypass(&self) -> bool {
        self.loaded
            && self.applying.is_none()
            && self.snapshot.service_state == ServiceStatus::Running
    }

    fn toggle_bypass(&mut self, cx: &mut Context<Self>) {
        if !self.can_toggle_bypass() {
            return;
        }
        self.run_action(Action::Bypass(!self.snapshot.bypass), cx);
    }

    fn can_install(&self) -> bool {
        self.loaded
            && self.applying.is_none()
            && self.snapshot.service_state == ServiceStatus::Missing
            && self.snapshot.prerequisite.is_none()
            && self.diagnostics_passed
            && self.setup_consent
            && self
                .settings_draft
                .is_none_or(|settings| settings.validate().is_ok())
    }

    fn can_start(&self) -> bool {
        self.loaded
            && self.applying.is_none()
            && self.snapshot.service_state == ServiceStatus::Stopped
            && self.snapshot.prerequisite.is_none()
    }

    fn charge_control_copy(&self) -> (&'static str, &'static str) {
        if !self.loaded {
            ("Connecting…", "Reading battery and service status.")
        } else if self.snapshot.service_state != ServiceStatus::Running {
            (
                "Charge controls unavailable",
                "The service must be running to change charge mode.",
            )
        } else if self.snapshot.bypass {
            (
                "Charge limiting paused",
                "Full charging is allowed until you resume limiting or reboot.",
            )
        } else {
            (
                "Charge limiting on",
                "Charging follows your configured thresholds.",
            )
        }
    }

    fn finish_action(
        &mut self,
        action: Action,
        result: Result<String, String>,
        snapshot: Snapshot,
    ) {
        self.update_snapshot(snapshot);
        self.applying = None;
        if action == Action::Diagnose {
            self.diagnostics_passed = result.is_ok();
        }
        let notice = match result {
            // The updated mode and button already confirm a successful toggle.
            Ok(_) if let Action::Bypass(enabled) = action => (self.snapshot.bypass != enabled)
                .then(|| (true, "Could not verify the requested charge mode.".into())),
            Ok(_) if matches!(action, Action::Setup(_) | Action::Start) => {
                match &self.snapshot.service_state {
                    ServiceStatus::Running => Some((
                        false,
                        if matches!(action, Action::Setup(_)) {
                            "Service installed and started.".into()
                        } else {
                            "Service started.".into()
                        },
                    )),
                    // The setup card shows live progress while startup is pending.
                    ServiceStatus::Starting => None,
                    ServiceStatus::Stopped => Some((
                        true,
                        "The service is not running. Check the service log before retrying.".into(),
                    )),
                    ServiceStatus::Missing => {
                        Some((true, "The service was not found after the request.".into()))
                    }
                    ServiceStatus::Unavailable(message) => Some((
                        true,
                        format!("Could not confirm that the service is running: {message}"),
                    )),
                }
            }
            Ok(_) if let Action::Configure(expected) = action => {
                if self.snapshot.settings.as_ref() == Some(&Ok(expected)) {
                    self.settings_draft = None;
                    Some((false, "Charging settings saved.".into()))
                } else {
                    Some((true, "Could not verify the saved charging settings. Refresh and check the service status.".into()))
                }
            }
            Ok(_) if action == Action::Stop => {
                Some(if self.snapshot.service_state == ServiceStatus::Stopped {
                    (false, "Service stopped.".into())
                } else {
                    (true, "Could not verify that the service stopped.".into())
                })
            }
            Ok(_) if let Action::Startup(enabled) = action => {
                Some(if self.snapshot.startup == Some(Ok(enabled)) {
                    (false, "Service startup updated.".into())
                } else {
                    (true, "Could not verify the new startup setting.".into())
                })
            }
            Ok(_) if action == Action::Uninstall => {
                Some(if self.snapshot.service_state == ServiceStatus::Missing {
                    (false, "Service removed.".into())
                } else {
                    (
                        true,
                        "The service still appears installed. Refresh and check its status.".into(),
                    )
                })
            }
            Ok(message) => Some((false, message)),
            Err(error) => Some((true, error)),
        };
        if tools::is_tool(action) || action == Action::Diagnose {
            self.tool_report = notice
                .clone()
                .map(|(error, message)| (action, error, message));
        }
        if !tools::is_tool(action) || self.snapshot.service_state == ServiceStatus::Missing {
            self.notice = notice;
        }
    }

    fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.applying.is_some()
            || (matches!(action, Action::Setup(_)) && !self.can_install())
            || (action == Action::Start && !self.can_start())
            || (matches!(action, Action::Configure(_)) && !self.can_save_settings())
            || (tools::is_tool(action) && !self.can_run_tool(action))
            || (matches!(action, Action::Bypass(_))
                && !matches!(
                    self.snapshot.service_state,
                    ServiceStatus::Running | ServiceStatus::Stopped
                ))
        {
            return;
        }
        let report = tools::is_tool(action) || action == Action::Diagnose;
        if let Some(message) = self.snapshot.action_blocker(action) {
            if report {
                self.tool_report = Some((action, true, message.clone()));
            }
            if !tools::is_tool(action) || self.snapshot.service_state == ServiceStatus::Missing {
                self.notice = Some((true, message));
            }
            cx.notify();
            return;
        }
        if report {
            self.tool_report = Some((
                action,
                false,
                "Waiting for authorization or a result…".into(),
            ));
        }
        // Discard any in-flight read so it cannot overwrite the action's newer state.
        self.refresh_task.take();
        self.refreshing = false;
        self.applying = Some(action);
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (result, snapshot) = cx
                .background_spawn(async move {
                    let result = desktop::perform(action);
                    (result, Snapshot::read())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.finish_action(action, result, snapshot);
                cx.notify();
            });
        })
        .detach();
    }

    fn setup_card(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let missing = self.snapshot.service_state == ServiceStatus::Missing;
        let stopped = self.snapshot.service_state == ServiceStatus::Stopped;
        let start_pending = self.snapshot.service_state == ServiceStatus::Starting;
        let busy = self.applying.is_some();
        let diagnosing = self.applying == Some(Action::Diagnose);
        #[cfg(target_os = "linux")]
        let needs_driver = self.snapshot.driver_hint.is_some();
        let installing = matches!(self.applying, Some(Action::Setup(_)));
        let starting = self.applying == Some(Action::Start);
        div().v_flex().gap_4().p_6().rounded_md().border_1().border_color(cx.theme().border)
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD)
                .child(if missing { "Set up charge limiting" } else if stopped { "Your service is stopped" } else if start_pending { "Your service is starting" } else { "Service status unavailable" }))
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                if missing {
                    "To enable automatic charge limiting, check your model and run read-only diagnostics. Installation starts the service now and at every boot."
                } else if stopped {
                    "Your existing installation and settings will be kept. Starting the service does not change whether it starts at boot."
                } else if start_pending {
                    "The dashboard checks the service status every five seconds."
                } else {
                    "Refresh after the service finishes transitioning, or check your operating system's service manager. Setup is disabled while status is uncertain."
                }))
            .when_some(self.snapshot.prerequisite.clone(), |this, message| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(message))
            })
            .when(missing, |this| {
                #[cfg(target_os = "linux")]
                let this = this.when(needs_driver, |this| this.child(Button::new("load-driver-setup").outline().label("Load ACPI driver")
                    .disabled(busy).on_click(cx.listener(|view, _, _, cx| view.run_action(Action::LoadDriver, cx)))));
                this.child(Button::new("compatibility-guide").ghost().icon(IconName::ExternalLink).label("Compatibility and verification guide")
                    .on_click(|_, _, cx| cx.open_url("https://github.com/kralonur/hp-charge-limit-rs#tested-models")))
                    .child(Button::new("diagnose").outline().icon(IconName::SquareTerminal).loading(diagnosing)
                        .label(if diagnosing { "Reading diagnostics…" } else { "Run read-only diagnostics" })
                        .disabled(busy && !diagnosing)
                        .on_click(cx.listener(|view, _, _, cx| view.run_action(Action::Diagnose, cx))))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground)
                        .child("Readback alone does not prove that firmware control is compatible or safe on your model. Hold behavior must be verified manually; on some boards it only slows charging."))
                    .child(self.charging_settings(window, cx))
                    .child(Checkbox::new("setup-consent").w_full().text_sm().checked(self.setup_consent)
                        .label("I checked compatibility and agree to install and enable the service.")
                        .disabled(busy)
                        .on_click(cx.listener(|view, checked, _, cx| { view.setup_consent = *checked; cx.notify(); })))
                    .child(Button::new("install-service").primary().icon(IconName::ShieldCheck).loading(installing)
                        .label(if installing { "Setting up service…" } else { "Install and enable service" })
                        .disabled(!self.can_install() && !installing)
                        .on_click(cx.listener(|view, _, _, cx| view.run_action(Action::Setup(view.settings_draft), cx))))
            })
            .when(stopped, |this| {
                this.child(Button::new("start-service").primary().icon(IconName::Play).loading(starting)
                    .label(if starting { "Starting service…" } else { "Start existing service" })
                    .disabled(!self.can_start() && !starting)
                    .on_click(cx.listener(|view, _, _, cx| view.run_action(Action::Start, cx))))
            })
            .when_some(self.notice.clone(), |this, (error, message)| {
                this.child(Self::feedback(error, message, cx))
            })
    }

    fn metric(label: &'static str, value: String, cx: &App) -> impl IntoElement {
        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .p_3()
            .rounded_md()
            .bg(cx.theme().muted)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label.to_uppercase()),
            )
            .child(
                div()
                    .text_xl()
                    .font_family(theme::display())
                    .child(value),
            )
    }

    fn feedback(error: bool, message: String, cx: &App) -> impl IntoElement {
        let color = if error {
            cx.theme().danger
        } else {
            cx.theme().success
        };
        div()
            .h_flex()
            .items_start()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(cx.theme().muted)
            .child(
                Icon::new(if error {
                    IconName::CircleAlert
                } else {
                    IconName::CircleCheck
                })
                .size_4()
                .text_color(color),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.5))
                    .text_color(color)
                    .whitespace_normal()
                    .child(message),
            )
    }

    fn detail(label: &'static str, value: String, cx: &App) -> impl IntoElement {
        div()
            .h_flex()
            .justify_between()
            .gap_4()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(relative(0.65))
                    .text_right()
                    .whitespace_normal()
                    .child(value),
            )
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Wide window: panel on the left. Narrow window (under 940 px): the old top bar.
        // The base size follows the theme (a narrow font needs a bigger one), so all small text and spacing scale with it.
        window.set_rem_size(px(theme::rem_px()));
        let compact = window.viewport_size().width < px(940.);
        let content = self.page_content(window, cx);
        if compact {
            div()
                .v_flex()
                .size_full()
                .overflow_hidden()
                .bg(cx.theme().background)
                .child(self.top_nav(compact, cx))
                .child(div().flex_1().min_h_0().w_full().child(content))
                .into_any_element()
        } else {
            div()
                .h_flex()
                .size_full()
                .overflow_hidden()
                .bg(cx.theme().background)
                .child(self.side_nav(cx))
                .child(div().flex_1().min_w_0().h_full().child(content))
                .into_any_element()
        }
    }
}

impl Dashboard {
    fn page_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let compact = window.viewport_size().width < px(940.);
        if self.page == 1 {
            return self.laptop_page(compact, cx).into_any_element();
        }
        if self.page == 2 {
            return self.omen_page(compact, cx).into_any_element();
        }
        if self.page == 3 {
            return self.wellbeing_page(compact, cx).into_any_element();
        }
        if self.page == 4 {
            return self.about_page(compact, cx).into_any_element();
        }
        let s = &self.snapshot;
        let active = self.loaded && s.service_state == ServiceStatus::Running;
        let toggling = matches!(self.applying, Some(Action::Bypass(_)));
        let primary = cx.theme().primary;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let card_bg = insights::alpha(cx.theme().muted, 0.3);
        let charge = if self.loaded {
            s.capacity.map_or_else(|| "—".into(), |v| format!("{v}%"))
        } else {
            "…".into()
        };
        let (state, description) = self.charge_control_copy();
        let (cycle_label, cycle_value) = self.cycle_count_display();
        let (band_start, band_stop) = self.band();
        let (pill_text, pill_color) = if !self.loaded {
            ("Reading…".to_string(), muted)
        } else if s.bypass {
            ("Charging to full".to_string(), insights::amber())
        } else if active {
            (format!("Limit active · {band_start}–{band_stop}%"), insights::green())
        } else {
            ("Limit not running".to_string(), cx.theme().danger)
        };
        let (health_pct, health_color) = match s.health_val {
            Some(h) if h >= 80.0 => (h as f32, insights::green()),
            Some(h) if h >= 60.0 => (h as f32, insights::amber()),
            Some(h) => (h as f32, cx.theme().danger),
            None => (0.0, muted),
        };
        let health_text = s.health_val.map_or_else(|| "—".to_string(), |h| format!("{h:.0}%"));
        let wear_text = s.health_val.map_or_else(|| "Health unavailable".to_string(), |h| format!("Battery health · {:.1}% worn", 100.0 - h));
        let ring_color = if !self.loaded || s.cli_error.is_some() {
            primary
        } else {
            match insights::flow_of(s.on_ac, &s.status, s.watts_val) {
                Flow::Charging => primary,
                Flow::Holding => insights::green(),
                Flow::Battery => insights::amber(),
            }
        };

        div()
            .id("dashboard")
            .size_full()
            .overflow_y_scrollbar()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_size(px(theme::body_px())).line_height(relative(1.5))
            .child(
                div().v_flex().w_full().min_w_0().max_w(px(theme::PAGE_MAX_W)).mx_auto().p_6().gap_5()
                    .when(compact, |this| this.p_4().gap_4())
                    .child(
                        div().h_flex().items_center().justify_between().gap_4()
                            .child(
                                div().h_flex().gap_3().flex_1().min_w_0()
                                    .child(div().v_flex().gap_1().flex_1().min_w_0()
                                        .child(div().text_3xl().font_family(theme::display()).child("BATTERY"))
                                        .child(div().text_xs().text_color(muted).child("A LITTLE LESS CHARGE. A LONGER BATTERY LIFE.")))
                            )
                            .child(Button::new("refresh").ghost().flex_shrink_0().icon(IconName::RefreshCw).label("Refresh")
                                .disabled(self.applying.is_some())
                                .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))))
                    )
                    .when_some(s.cli_error.clone(), |this, error| this.child(Self::feedback(true, error, cx)))
                    .when(self.loaded && !active && s.cli_error.is_none(), |this| this.child(self.setup_card(window, cx)))
                    .child(
                        div().h_flex().items_center().gap_5().p_5().rounded_md().border_1().border_color(border).bg(card_bg)
                            .when(compact, |this| this.flex_col().items_stretch().p_4())
                            .child(
                                div().v_flex().items_center().justify_center().gap_2().w(px(168.)).flex_shrink_0()
                                    .when(compact, |this| this.w_full())
                                    .child(ProgressCircle::new("battery-level")
                                        .value(s.capacity.unwrap_or(0) as f32)
                                        .with_size(px(160.)).color(ring_color)
                                        .child(div().text_3xl().font_family(theme::display()).child(charge.clone())))
                                    .child(div().h_flex().gap_2().text_sm().text_color(muted)
                                        .child(Icon::new(if s.on_ac { IconName::PlugZap } else { IconName::Battery }).size_4())
                                        .child(if !self.loaded { "Reading power source" } else if s.cli_error.is_some() { "Power source unavailable" } else if s.on_ac { "Plugged in" } else { "On battery" }))
                            )
                            .child(
                                div().v_flex().flex_1().min_w_0().justify_center().gap_3()
                                    .when(compact, |this| this.flex_none().w_full())
                                    .child(div().text_xs().text_color(muted).child("BATTERY STATUS \u{b7} REPORTED BY YOUR SYSTEM"))
                                    .child(div().text_xl().font_family(theme::display()).child(if self.loaded { s.status.to_uppercase() } else { "READING BATTERY…".into() }))
                                    .child(div().text_xs().text_color(muted).whitespace_normal().child(if !self.loaded { "Reading battery information…".into() } else if s.pack.is_empty() { "Battery model unavailable".into() } else { s.pack.clone() }))
                                    .child(div().h_flex().child(insights::chip(pill_text, pill_color, cx)))
                                    .child(div().h_flex().gap_3()
                                        .child(Self::metric("Health", if self.loaded { s.health.clone() } else { "—".into() }, cx))
                                        .child(Self::metric(cycle_label, if self.loaded { cycle_value } else { "—".into() }, cx)))
                            )
                            .when(self.loaded && s.cli_error.is_none() && !compact, |this| this.child(
                                div().v_flex().items_center().justify_center().gap_2().w(px(168.)).flex_shrink_0()
                                    .child(ProgressCircle::new("battery-health")
                                        .value(health_pct)
                                        .with_size(px(160.)).color(health_color)
                                        .child(div().text_3xl().font_family(theme::display()).child(health_text)))
                                    .child(div().text_xs().text_color(muted).child(wear_text))
                            ))
                    )
                    .when(self.loaded && s.cli_error.is_none(), |this| this.child(self.insights_card(compact, cx)))
                    .when(!self.loaded || active, |this| this.child(
                        div().v_flex().gap_3().p_5().rounded_md().border_1().border_color(border).bg(card_bg)
                            .when(compact, |this| this.p_4())
                            .child(div().h_flex().items_center().gap_4()
                                .when(compact, |this| this.flex_col().items_stretch())
                                .child(div().h_flex().items_start().gap_3().flex_1().min_w_0()
                                    .when(compact, |this| this.flex_none())
                                    .child(div().flex().items_center().justify_center().size_9().flex_shrink_0().rounded_lg().bg(cx.theme().muted)
                                        .child(Icon::new(if !self.loaded { IconName::LoaderCircle } else if !active { IconName::CircleAlert } else if s.bypass { IconName::BatteryFull } else { IconName::ShieldCheck })
                                            .size_5().text_color(if active && !s.bypass { cx.theme().success } else { primary })))
                                    .child(div().v_flex().gap_1().flex_1().min_w_0()
                                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(state))
                                        .child(div().text_sm().text_color(muted).child(description))))
                                .child(Button::new("bypass").primary().min_w(px(164.)).flex_shrink_0()
                                    .loading(toggling || !self.loaded)
                                    .icon(if s.bypass { IconName::ShieldCheck } else { IconName::BatteryFull })
                                    .label(if !self.loaded { "Reading service…" } else if toggling { "Authorizing…" } else if s.bypass { "Resume limiting" } else { "Charge to full" })
                                    .disabled(!active)
                                    .on_click(cx.listener(|view, _, _, cx| view.toggle_bypass(cx)))))
                            .when(active, |this| this.child(div().text_xs().text_color(muted)
                                .child(next_check_copy(s.next_check_unix_ms, SystemTime::now()))))
                            .when(active, |this| this.when_some(self.notice.clone(), |this, (error, message)| {
                                this.child(Self::feedback(error, message, cx))
                            }))
                    ))
                    .when(active || (self.loaded && s.service_state == ServiceStatus::Stopped), |this| {
                        this.child(div().p_5().rounded_md().border_1().border_color(border).bg(card_bg).child(self.charging_settings(window, cx)))
                    })
                    .child(
                        div().h_flex().items_start().gap_4()
                            .when(compact, |this| this.flex_col().items_stretch().gap_4())
                            .child(div().v_flex().flex_1().min_w_0().gap_3().p_5().rounded_md().border_1().border_color(border).bg(card_bg)
                                .when(compact, |this| this.flex_none().p_4())
                                .child(div().text_xs().text_color(muted).child("BATTERY DETAILS"))
                                .child(Self::detail("Stored energy", if self.loaded { s.energy.clone() } else { "—".into() }, cx))
                                .child(Self::detail("Power draw / input", if self.loaded { s.watts.clone() } else { "—".into() }, cx))
                                .child(Self::detail("Voltage", if self.loaded { s.voltage.clone() } else { "—".into() }, cx))
                                .child(Self::detail("Service", if self.loaded { s.service_state.label().into() } else { "…".into() }, cx)))
                            .child(div().v_flex().flex_1().min_w_0().gap_3().p_5().rounded_md().border_1().border_color(border).bg(card_bg)
                                .when(compact, |this| this.flex_none().p_4())
                                .child(div().h_flex().items_center().gap_2().font_weight(FontWeight::SEMIBOLD)
                                    .child(Icon::new(IconName::Settings2).size_4()).child("Preferences & help"))
                                .child(Checkbox::new("tray-autostart").w_full().text_sm().checked(self.tray_autostart).label("Start tray at login")
                                    .on_click(cx.listener(|view, checked, _, cx| {
                                        match desktop::set_autostart(*checked) {
                                            Ok(()) => { view.tray_autostart = *checked; view.notice = Some((false, "Tray login startup updated. The service is unchanged.".into())); }
                                            Err(error) => view.notice = Some((true, error)),
                                        }
                                        cx.notify();
                                    })))
                                .child(Checkbox::new("record-all-day").w_full().text_sm().checked(self.record_all_day).label("Record all day, even when this window is closed")
                                    .on_click(cx.listener(|view, checked, _, cx| {
                                        match desktop::recorder::set_enabled(*checked) {
                                            Ok(()) => { view.record_all_day = *checked; view.notice = Some((false, if *checked { "All-day recording is on. It needs the tray icon running.".into() } else { "All-day recording is off. Usage is counted only while this window is open.".into() })); }
                                            Err(error) => view.notice = Some((true, error)),
                                        }
                                        cx.notify();
                                    })))
                                .child(div().text_xs().text_color(muted).child("Uses the tray icon, about one small reading a minute. Turn it off to count only while this window is open."))
                                .child(div().text_sm().text_color(muted).child("Closing this window doesn’t stop the service."))
                                .child(Button::new("charging-guide").ghost().icon(IconName::ExternalLink).label("Charging & setup guide")
                                    .on_click(|_, _, cx| cx.open_url("https://github.com/kralonur/hp-charge-limit-rs/blob/main/docs/how-it-works.md"))))
                    )
                    .when(self.loaded && (matches!(s.service_state, ServiceStatus::Running | ServiceStatus::Stopped)
                        || self.tool_report.as_ref().is_some_and(|(action, _, _)| *action == Action::Uninstall)),
                        |this| this.child(self.service_tools(cx)))
                    .when(self.loaded && s.cli_error.is_none(), |this| this.child(self.diagnostic_tools(window, cx)))
                    .when_some(s.last_off.clone(), |this, last| {
                        this.child(div().text_sm().text_color(muted).child(format!("Last shutdown · {last}")))
                    })
                    .child(div().h_flex().justify_between().gap_4().text_xs().text_color(muted)
                        .when(compact, |this| this.flex_col().items_start().gap_2())
                        .child("Refreshes every 5 seconds · — = unavailable")
                        .child("Charge changes require authentication"))
            )
            .into_any_element()
    }
}

fn main() {
    // Omen needs administrator rights: ask Windows once (UAC) and let the elevated copy take over.
    if omen::relaunch_as_admin_if_needed() {
        return;
    }
    // `--hidden` (the logon task, or a hand-over after the window closed): the window-less Omen host. It never starts the window
    // library, so it stays small. It starts the dashboard window (a separate start of this exe) only when asked.
    if std::env::args().any(|a| a == "--hidden") {
        omen::run_headless();
        return;
    }
    // a window that is already open is asked to show itself; a running host is asked to let go of the engine
    if !omen::prepare_window_start() {
        return;
    }
    // The tray carries the Alt + + shortcut and all-day recording, so start it with the window (a second copy exits at once).
    desktop::start_tray();
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            // Fonts from the design, bundled in the exe (no download at run time): Anton for headings, Space Mono for text.
            let _ = cx.text_system().add_fonts(vec![
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/Anton-Regular.ttf").as_slice()),
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/SpaceMono-Regular.ttf").as_slice()),
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/SpaceMono-Bold.ttf").as_slice()),
                // Signal Green theme: stencil headings and condensed text.
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/BigShouldersStencilDisplay.ttf").as_slice()),
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/BarlowSemiCondensed-Regular.ttf").as_slice()),
                std::borrow::Cow::Borrowed(include_bytes!("../fonts/BarlowSemiCondensed-Bold.ttf").as_slice()),
            ]);
            Theme::change(ThemeMode::Dark, None, cx);
            // Ember theme from the design (design\tokens.css): near-black, bone text, ember orange accent.
            Theme::update(cx, |theme| {
                let c = &mut theme.colors;
                theme.font_family = "Space Mono".into();
                c.background = hsla(0.61, 0.13, 0.045, 1.0);
                c.foreground = hsla(0.09, 0.18, 0.80, 1.0);
                c.border = hsla(0.17, 0.02, 0.16, 1.0);
                c.muted = hsla(0.61, 0.05, 0.115, 1.0);
                c.muted_foreground = hsla(0.09, 0.06, 0.515, 1.0);
                c.primary = hsla(0.06, 0.81, 0.52, 1.0);
                c.primary_hover = hsla(0.063, 0.91, 0.57, 1.0);
                c.primary_active = hsla(0.06, 0.81, 0.46, 1.0);
                c.primary_foreground = hsla(0.61, 0.13, 0.045, 1.0);
                c.ring = hsla(0.06, 0.81, 0.52, 1.0);
                c.danger = hsla(0.02, 1.0, 0.61, 1.0);
                c.danger_foreground = hsla(0.08, 0.40, 0.93, 1.0);
                c.success = hsla(0.09, 0.18, 0.80, 1.0);
            });
            // The saved colour theme (Ember Black unless the user picked another one in the side panel).
            theme::load();
            theme::apply(cx);
            // Closing the window ends this process (its memory is freed). When Omen should go on, a window-less host takes over.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    omen::close_all();
                    cx.quit();
                }
            })
            .detach();
            // Fit the window to this screen: the old fixed 1240 x 820 pushed the title bar and close button off a smaller or
            // scaled display. Height leaves room for the title bar and the taskbar.
            let (screen_w, screen_h) = cx
                .primary_display()
                .map(|d| {
                    let b = d.bounds();
                    (f32::from(b.size.width), f32::from(b.size.height))
                })
                .unwrap_or((1920.0, 1080.0));
            let win_w = (screen_w * 0.92).min(1240.0).max(480.0);
            let win_h = (screen_h * 0.80).min(820.0).max(480.0);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(win_w), px(win_h)),
                    cx,
                ))),
                window_min_size: Some(size(px(480.), px(480.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("NoOmen".into()),
                    ..Default::default()
                }),
                app_id: Some("io.github.kralonur.HpChargeLimit.Gui".into()),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Dashboard::new(window, cx)))
                .expect("could not open the HP Charge Limit window");
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::{Dashboard, Snapshot};
    use gpui_kit::Task;

    fn view() -> Dashboard {
        Dashboard {
            loaded: true,
            ..Dashboard::initial(Task::ready(()))
        }
    }

    #[test]
    fn countdown_rounds_up_and_does_not_guess_when_missing() {
        use super::{Duration, UNIX_EPOCH, next_check_copy, seconds_until_check};
        let now = UNIX_EPOCH + Duration::from_millis(1_234);
        assert_eq!(seconds_until_check(Some(3_235), now), Some(3));
        assert_eq!(seconds_until_check(Some(1_235), now), Some(1));
        assert_eq!(seconds_until_check(Some(1_234), now), Some(0));
        assert_eq!(seconds_until_check(Some(1_233), now), Some(0));
        assert!(next_check_copy(Some(1_233), now).starts_with("Waiting"));
        assert!(next_check_copy(None, now).ends_with("Countdown unavailable."));
    }

    #[test]
    fn installing_requires_missing_service_diagnostics_and_explicit_consent() {
        let mut view = view();
        assert!(!view.can_install());
        view.diagnostics_passed = true;
        assert!(!view.can_install());
        view.setup_consent = true;
        assert!(view.can_install());
        view.snapshot.prerequisite = Some("module missing".into());
        assert!(!view.can_install());
        view.snapshot.prerequisite = None;
        for status in [
            super::ServiceStatus::Running,
            super::ServiceStatus::Stopped,
            super::ServiceStatus::Unavailable("unknown".into()),
        ] {
            view.snapshot.service_state = status;
            assert!(!view.can_install());
        }
        view.snapshot.service_state = super::ServiceStatus::Missing;
        view.applying = Some(super::Action::Setup(None));
        assert!(!view.can_install());
        view.applying = None;
        view.loaded = false;
        assert!(!view.can_install());
    }

    #[test]
    fn settings_draft_survives_refresh_but_not_changes_from_outside_the_app() {
        use super::{ChargeSettings, ServiceStatus};
        let mut view = view();
        let installed = ChargeSettings::default();
        let snapshot = |settings| Snapshot {
            service_state: ServiceStatus::Running,
            settings: Some(Ok(settings)),
            ..Default::default()
        };
        view.update_snapshot(snapshot(installed));
        view.settings_draft = Some(ChargeSettings {
            stop: installed.start,
            ..installed
        });
        assert!(!view.can_save_settings());
        view.settings_draft = Some(ChargeSettings {
            stop: 80,
            ..installed
        });
        view.update_snapshot(snapshot(installed));
        assert!(view.can_save_settings());
        view.update_snapshot(snapshot(ChargeSettings {
            stop: 70,
            ..installed
        }));
        assert!(!view.can_save_settings());
        assert!(view.settings_draft.is_none());
    }

    #[test]
    fn starting_an_existing_service_does_not_require_setup_consent_or_diagnostics() {
        let mut view = view();
        view.snapshot.service_state = super::ServiceStatus::Stopped;
        assert!(view.can_start());
        assert!(!view.can_install());
        view.snapshot.prerequisite = Some("authentication unavailable".into());
        assert!(!view.can_start());
    }

    #[test]
    fn background_refresh_does_not_disable_the_charge_button() {
        let mut view = view();
        view.snapshot.service_state = super::ServiceStatus::Running;
        assert!(view.can_toggle_bypass());
        view.refreshing = true;
        assert!(view.can_toggle_bypass());
        view.applying = Some(super::Action::Bypass(true));
        assert!(!view.can_toggle_bypass());
        view.applying = None;
        view.loaded = false;
        assert!(!view.can_toggle_bypass());
        view.loaded = true;
        view.snapshot.service_state = super::ServiceStatus::Stopped;
        assert!(!view.can_toggle_bypass());
    }

    #[test]
    fn charge_copy_follows_mode_not_the_battery_reading() {
        let mut view = view();
        view.snapshot.service_state = super::ServiceStatus::Running;
        view.snapshot.status = "Not charging".into();
        assert_eq!(view.charge_control_copy().0, "Charge limiting on");
        view.snapshot.bypass = true;
        assert_eq!(
            view.charge_control_copy(),
            (
                "Charge limiting paused",
                "Full charging is allowed until you resume limiting or reboot.",
            )
        );
        view.snapshot.service_state = super::ServiceStatus::Stopped;
        assert_eq!(view.charge_control_copy().0, "Charge controls unavailable");
        view.loaded = false;
        assert_eq!(view.charge_control_copy().0, "Connecting…");
    }

    #[test]
    fn successful_toggles_do_not_dump_cli_output_or_fake_charging() {
        let mut view = view();
        for bypass in [true, false] {
            view.applying = Some(super::Action::Bypass(bypass));
            view.finish_action(
                super::Action::Bypass(bypass),
                Ok("raw CLI output".into()),
                Snapshot {
                    bypass,
                    status: "Not charging".into(),
                    ..Default::default()
                },
            );
            assert!(view.notice.is_none());
            assert!(view.applying.is_none());
            assert_eq!(view.snapshot.bypass, bypass);
            assert_eq!(view.snapshot.status, "Not charging");
        }
    }

    #[test]
    fn action_feedback_preserves_errors_and_diagnostics() {
        let mut view = view();
        view.finish_action(
            super::Action::Bypass(true),
            Err("Authentication cancelled.".into()),
            Snapshot::default(),
        );
        assert_eq!(
            view.notice,
            Some((true, "Authentication cancelled.".into()))
        );
        view.finish_action(
            super::Action::Diagnose,
            Ok("Diagnostic report".into()),
            Snapshot::default(),
        );
        assert_eq!(view.notice, Some((false, "Diagnostic report".into())));
        assert!(view.diagnostics_passed);
        for (action, expected) in [
            (super::Action::Setup(None), "Service installed and started."),
            (super::Action::Start, "Service started."),
        ] {
            view.finish_action(
                action,
                Ok("raw CLI output".into()),
                Snapshot {
                    service_state: super::ServiceStatus::Running,
                    ..Default::default()
                },
            );
            assert_eq!(view.notice, Some((false, expected.into())));
        }
    }

    #[test]
    fn manual_mode_and_service_actions_follow_the_live_state() {
        use super::{Action, ServiceStatus};
        use hp_charge_limit_desktop::Mode;
        let mut view = view();
        assert!(view.can_run_tool(Action::SetMode(Mode::Auto)));
        assert!(!view.can_run_tool(Action::Uninstall));
        view.snapshot.service_state = ServiceStatus::Running;
        view.snapshot.removable = true;
        view.snapshot.startup = Some(Ok(false));
        assert!(!view.can_run_tool(Action::SetMode(Mode::Auto)));
        assert!(view.can_run_tool(Action::Stop));
        assert!(view.can_run_tool(Action::Uninstall));
        assert!(view.can_run_tool(Action::Startup(true)));
        assert!(!view.can_run_tool(Action::Startup(false)));
        view.applying = Some(Action::Stop);
        assert!(!view.can_run_tool(Action::Uninstall));
        view.finish_action(
            Action::Stop,
            Ok(String::new()),
            Snapshot {
                service_state: ServiceStatus::Stopped,
                ..Default::default()
            },
        );
        assert!(view.can_run_tool(Action::SetMode(Mode::Auto)));
        assert!(matches!(view.tool_report, Some((Action::Stop, false, _))));
    }

    #[test]
    fn lifecycle_messages_require_verified_results() {
        use super::{Action, ServiceStatus};
        let mut view = view();
        for action in [Action::Stop, Action::Startup(true), Action::Uninstall] {
            view.finish_action(
                action,
                Ok(String::new()),
                Snapshot {
                    service_state: ServiceStatus::Running,
                    startup: Some(Ok(false)),
                    ..Default::default()
                },
            );
            assert!(matches!(view.tool_report, Some((_, true, _))));
        }
    }

    #[test]
    fn saved_settings_must_match_the_requested_values() {
        use super::{Action, ChargeSettings, ServiceStatus};
        let mut view = view();
        let old = ChargeSettings::default();
        let desired = ChargeSettings { stop: 80, ..old };
        let snapshot = |settings| Snapshot {
            service_state: ServiceStatus::Stopped,
            settings: Some(Ok(settings)),
            ..Default::default()
        };
        view.update_snapshot(snapshot(old));
        view.settings_draft = Some(desired);
        view.finish_action(Action::Configure(desired), Ok(String::new()), snapshot(old));
        assert!(matches!(view.notice, Some((true, _))));
        assert_eq!(view.settings_draft, Some(desired));
        view.finish_action(
            Action::Configure(desired),
            Ok(String::new()),
            snapshot(desired),
        );
        assert!(matches!(view.notice, Some((false, _))));
        assert!(view.settings_draft.is_none());
    }

    #[test]
    fn a_successful_command_is_not_proof_that_the_service_started() {
        use super::ServiceStatus;

        let mut view = view();
        for action in [super::Action::Setup(None), super::Action::Start] {
            for service_state in [
                ServiceStatus::Stopped,
                ServiceStatus::Missing,
                ServiceStatus::Unavailable("unknown".into()),
            ] {
                view.finish_action(
                    action,
                    Ok(String::new()),
                    Snapshot {
                        service_state,
                        ..Default::default()
                    },
                );
                assert!(matches!(view.notice, Some((true, _))));
            }
            view.finish_action(
                action,
                Ok(String::new()),
                Snapshot {
                    service_state: ServiceStatus::Starting,
                    ..Default::default()
                },
            );
            assert!(view.notice.is_none());
            assert!(!view.can_start());
            assert!(!view.can_toggle_bypass());
        }
    }
}
