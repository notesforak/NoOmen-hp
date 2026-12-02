//! "Reset everything" (the Danger zone at the bottom of the About page): a clean slate. One button, two clicks. It stops everything
//! NoOmen runs and puts the laptop and Windows back as they were, then closes the app. Only the program files stay (plus a dated backup
//! folder and the log).
//!
//! Order matters (each step is shown live in the card, a failed step never stops the others, except the backup):
//!  1. Backup of the settings into `reset-backup-<date>` beside the exes. If this fails NOTHING else is done.
//!  2. Omen: the kill switch's reset (fans, lighting, mode, refresh rate, OMEN Gaming Hub tasks), engine stopped. First, so nothing
//!     running can save its old settings again.
//!  3. Omen background tasks removed. 4. Tray start-up entry removed.
//!  5. Battery: charging set back to normal when the service's stop mode could leave it held, then the service is removed.
//!  6. The tray is closed (it writes files while it runs). 7. Settings and helper files deleted. Then the app ends and a message
//!     box (a separate PowerShell, so it outlives this app) shows what happened.
//! Never deleted: the log (noomen.log), tray.log, the backup, benchmark runs, screen-time history (unless ticked).

use crate::Dashboard;
use crate::insights::{alpha, amber, green};
use crate::theme;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use hp_charge_limit_desktop::{self as desktop, Action, Mode, ServiceStatus, StopAction};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const NAMES: [&str; 8] = [
    "Save a backup of your settings",
    "Stop Omen and hand the laptop back",
    "Remove the PawnIO hardware driver",
    "Remove the Omen background tasks",
    "Remove the tray start-up entry",
    "Set charging back to normal and remove the battery service",
    "Close the tray",
    "Delete settings and helper files",
];

#[derive(Clone)]
enum St {
    Pending,
    Running,
    Done(String),
    Failed(String),
    Skipped(String),
}

#[derive(Clone)]
struct Step {
    name: &'static str,
    state: St,
}

static BUSY: AtomicBool = AtomicBool::new(false);
static ALSO_SCREEN: AtomicBool = AtomicBool::new(false);
/// "Also remove the hardware driver NoOmen installed" (off by default; only offered when this app installed it).
static ALSO_DRIVER: AtomicBool = AtomicBool::new(false);
static ARMED: Mutex<Option<Instant>> = Mutex::new(None);
static STEPS: Mutex<Vec<Step>> = Mutex::new(Vec::new());
/// A line under the button (why the reset did not start or stopped).
static NOTE: Mutex<Option<String>> = Mutex::new(None);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// True while the reset runs: the Omen tick stays quiet then, so nothing recreates the files being deleted.
pub(crate) fn busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

fn set(i: usize, state: St) {
    if let Some(step) = lk(&STEPS).get_mut(i) {
        step.state = state;
    }
}

fn finish(i: usize, result: Result<String, String>) {
    set(i, match result {
        Ok(text) => St::Done(text),
        Err(text) => St::Failed(text),
    });
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------------------------------------------------------------- small Windows helpers

#[repr(C)]
#[derive(Default)]
struct SysTime {
    year: u16,
    month: u16,
    dow: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    ms: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(t: *mut SysTime);
}

/// "2026-12-02_14-30-05" (local time).
fn stamp() -> String {
    let mut t = SysTime::default();
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// Runs a small Windows tool without a console window and returns what it printed.
fn tool(program: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new(program).args(args).creation_flags(0x0800_0000).output().ok()?;
    Some(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

const TRAY_EXE: &str = "hp-charge-limit-tray.exe";

fn tray_running() -> bool {
    tool("tasklist", &["/FI", &format!("IMAGENAME eq {TRAY_EXE}"), "/NH", "/FO", "CSV"])
        .is_some_and(|text| text.to_lowercase().contains(TRAY_EXE))
}

// ---------------------------------------------------------------- what the reset needs to know (read on the UI thread)

#[derive(Clone, Copy, PartialEq)]
enum Svc {
    Missing,
    Stopped,
    Running,
    Unclear,
}

struct Input {
    service: Svc,
    /// The service's stop mode could leave the battery held: set the firmware back to Auto by hand before removing the service.
    needs_auto: bool,
    battery_text: String,
    also_screen: bool,
    also_driver: bool,
}

// ---------------------------------------------------------------- the steps

fn backup(input: &Input) -> Result<(PathBuf, String), String> {
    let dir = ohman_rs::meta::exe_dir().join(format!("reset-backup-{}", stamp()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let mut count = 0usize;
    let state = ohman_rs::engine::settings::file_path();
    if state.is_file() {
        std::fs::copy(&state, dir.join("noomen.state")).map_err(|e| format!("could not copy noomen.state: {e}"))?;
        count += 1;
    }
    if let Some(data) = desktop::recorder::data_dir() {
        if let Ok(read) = std::fs::read_dir(&data) {
            for entry in read.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                // the heartbeat is not a setting; screen history is only saved when it is going to be deleted
                if lower == "tray_alive" || ((lower == "screen.csv" || lower == "screen_hours.csv") && !input.also_screen) {
                    continue;
                }
                std::fs::copy(&path, dir.join(&name)).map_err(|e| format!("could not copy {name}: {e}"))?;
                count += 1;
            }
        }
    }
    if !input.battery_text.is_empty() {
        std::fs::write(dir.join("battery-service-settings.txt"), format!("{}\r\n", input.battery_text))
            .map_err(|e| format!("could not write the battery settings: {e}"))?;
        count += 1;
    }
    Ok((dir.clone(), format!("{count} files saved in {}", dir.display())))
}

fn battery(input: &Input) -> St {
    match input.service {
        Svc::Missing => St::Skipped("the charge limit service is not installed".into()),
        Svc::Unclear => St::Failed("could not tell the service state; remove it later on the Battery page".into()),
        Svc::Stopped | Svc::Running => {
            let mut notes: Vec<&str> = Vec::new();
            if input.needs_auto {
                if input.service == Svc::Running {
                    if let Err(e) = desktop::perform(Action::Stop) {
                        return St::Failed(format!("could not stop the service, it was left as it is: {e}"));
                    }
                    notes.push("service stopped");
                }
                if let Err(e) = desktop::perform(Action::SetMode(Mode::Auto)) {
                    return St::Failed(format!(
                        "could not set normal charging ({e}); the service was left installed. Use Set Auto under Diagnostics on the Battery page, then remove the service"
                    ));
                }
                notes.push("charging set to normal");
            }
            match desktop::perform(Action::Uninstall) {
                Ok(_) => {
                    notes.push("service removed");
                    St::Done(notes.join(", "))
                }
                Err(e) => St::Failed(format!("could not remove the service: {e}")),
            }
        }
    }
}

fn close_tray() -> Result<String, String> {
    if !tray_running() {
        return Ok("the tray was not running".into());
    }
    let note = ohman_rs::meta::exe_dir().join("tray.quit");
    let _ = std::fs::write(&note, format!("{}\n", now_secs()));
    for _ in 0..24 {
        std::thread::sleep(Duration::from_millis(250));
        if !tray_running() {
            let _ = std::fs::remove_file(&note);
            return Ok("the tray closed".into());
        }
    }
    // an older tray does not read the note: end it
    let _ = tool("taskkill", &["/F", "/IM", TRAY_EXE]);
    std::thread::sleep(Duration::from_millis(700));
    let _ = std::fs::remove_file(&note);
    if tray_running() { Err("the tray is still running; close it from its icon".into()) } else { Ok("the tray was ended".into()) }
}

fn delete_files(input: &Input) -> Result<String, String> {
    // the engine thread, hotkeys and the status notes go first, so nothing writes while files are deleted
    crate::omen::shutdown();
    let mut removed = 0usize;
    let mut errors: Vec<String> = Vec::new();
    let (n, errs) = crate::omen::remove_omen_files();
    removed += n;
    errors.extend(errs);
    if let Some(data) = desktop::recorder::data_dir() {
        if let Ok(read) = std::fs::read_dir(&data) {
            for entry in read.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                if (lower == "screen.csv" || lower == "screen_hours.csv") && !input.also_screen {
                    continue; // screen-time history stays unless the box was ticked
                }
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
            }
        }
        let _ = std::fs::remove_dir(&data); // only works when it is empty
    }
    // the icons and logos the app wrote to the Temp folder
    if let Ok(read) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with("noomen-") && (name.ends_with(".ico") || name.ends_with(".png")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    if errors.is_empty() {
        Ok(format!("{removed} files deleted"))
    } else {
        Err(format!("{removed} files deleted, could not delete: {}", errors.join("; ")))
    }
}

fn report_text(backup_dir: &Path) -> String {
    let steps = lk(&STEPS).clone();
    let bad = steps.iter().any(|s| matches!(s.state, St::Failed(_)));
    let mut text = String::from('\u{feff}');
    text.push_str(if bad {
        "NoOmen was reset, but some steps did not work (see below).\r\n\r\n"
    } else {
        "NoOmen was reset to a fresh state.\r\n\r\n"
    });
    for s in &steps {
        let (word, detail) = match &s.state {
            St::Done(t) => ("done", t.as_str()),
            St::Failed(t) => ("FAILED", t.as_str()),
            St::Skipped(t) => ("skipped", t.as_str()),
            St::Running => ("running", ""),
            St::Pending => ("not run", ""),
        };
        text.push_str(&format!("[{word}] {}", s.name));
        if !detail.is_empty() {
            text.push_str(&format!(" - {detail}"));
        }
        text.push_str("\r\n");
    }
    text.push_str(&format!(
        "\r\nYour settings were saved in:\r\n{}\r\n\r\nNothing is running now. Open NoOmen again to start fresh. The charge limit works again after you set up the battery service on the Battery page.\r\n",
        backup_dir.display()
    ));
    text
}

/// A message box from a separate PowerShell (it stays on screen after this app has ended).
fn show_report(path: &Path) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let file = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; [void][System.Windows.Forms.MessageBox]::Show((Get-Content -Raw -LiteralPath '{file}'), 'NoOmen reset')"
    );
    let _ = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(DETACHED_PROCESS | NEW_PROCESS_GROUP)
        .spawn();
}

fn abort(why: String) {
    for step in lk(&STEPS).iter_mut() {
        if matches!(step.state, St::Pending) {
            step.state = St::Skipped("not run".into());
        }
    }
    *lk(&NOTE) = Some(why);
    BUSY.store(false, Ordering::SeqCst);
}

fn run(input: Input) {
    ohman_rs::log::write("reset: clean slate started (About page)");
    set(0, St::Running);
    let backup_dir = match backup(&input) {
        Ok((dir, text)) => {
            set(0, St::Done(text));
            dir
        }
        Err(e) => {
            set(0, St::Failed(e.clone()));
            ohman_rs::log::write(&format!("reset: backup failed, nothing was changed: {e}"));
            abort(format!("The backup failed, so nothing was changed: {e}"));
            return;
        }
    };
    set(1, St::Running);
    if input.also_driver {
        set(2, St::Running); // the driver goes right after the laptop is handed back, on the same engine thread
    }
    let (laptop, driver) = crate::omen::reset_laptop_side(input.also_driver);
    finish(1, laptop);
    set(2, match driver {
        Some(Ok(text)) => St::Done(text),
        Some(Err(text)) => St::Failed(text),
        None if input.also_driver => St::Failed("Omen did not start, so the driver was left installed".into()),
        None => St::Skipped("left installed (not ticked, or NoOmen did not install it)".into()),
    });
    set(3, St::Running);
    finish(3, crate::omen::remove_background_tasks().map(|()| "removed (or they were not there)".to_string()));
    set(4, St::Running);
    finish(4, desktop::set_autostart(false).map(|()| "the tray no longer starts at login".to_string()));
    set(5, St::Running);
    let battery_state = battery(&input);
    set(5, battery_state);
    set(6, St::Running);
    finish(6, close_tray());
    set(7, St::Running);
    finish(7, delete_files(&input));
    let report = report_text(&backup_dir);
    ohman_rs::log::write(&format!("reset: finished\r\n{}", report.trim_start_matches('\u{feff}').trim_end()));
    let report_path = backup_dir.join("reset-report.txt");
    if std::fs::write(&report_path, report).is_ok() {
        show_report(&report_path);
    }
    std::process::exit(0);
}

// ---------------------------------------------------------------- the card

fn bullet(text: &'static str, color: Hsla) -> Div {
    div()
        .h_flex()
        .items_start()
        .gap_2()
        .child(div().h(px(21.)).flex().items_center().flex_shrink_0().child(div().w(px(5.)).h(px(5.)).bg(color)))
        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
}

impl Dashboard {
    /// The first click arms the button (5 s), the second starts the reset.
    pub(crate) fn reset_click(&mut self, cx: &mut Context<Self>) {
        if busy() {
            return;
        }
        let armed = lk(&ARMED).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        if !armed {
            *lk(&ARMED) = Some(Instant::now());
            *lk(&NOTE) = None;
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(5200)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            return;
        }
        *lk(&ARMED) = None;
        let service = if matches!(self.snapshot.service_state, ServiceStatus::Running) {
            Svc::Running
        } else if matches!(self.snapshot.service_state, ServiceStatus::Stopped) {
            Svc::Stopped
        } else if matches!(self.snapshot.service_state, ServiceStatus::Missing) {
            Svc::Missing
        } else {
            Svc::Unclear
        };
        let (needs_auto, battery_text) = match self.current_settings() {
            // anything but "Allow normal charging" on stop could leave the battery held after the service is gone
            Some(s) => (!matches!(s.advanced.stop_mode, Some(StopAction::Auto)), format!("{s:?}")),
            None => (true, String::new()),
        };
        let input = Input {
            service,
            needs_auto,
            battery_text,
            also_screen: ALSO_SCREEN.load(Ordering::SeqCst),
            // only a driver this app installed may be removed (FanControl or LibreHardwareMonitor may use the same one)
            also_driver: ALSO_DRIVER.load(Ordering::SeqCst) && crate::omen::driver_ours(),
        };
        *lk(&NOTE) = None;
        *lk(&STEPS) = NAMES.iter().map(|name| Step { name, state: St::Pending }).collect();
        BUSY.store(true, Ordering::SeqCst);
        if std::thread::Builder::new().name("noomen-reset".into()).spawn(move || run(input)).is_err() {
            abort("Could not start the reset.".into());
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let keep_going = busy();
                if this.update(cx, |_, cx| cx.notify()).is_err() || !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn reset_card(&self, cx: &Context<Self>) -> Div {
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let running = busy();
        let armed = lk(&ARMED).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
        let also = ALSO_SCREEN.load(Ordering::SeqCst);
        let also_driver = ALSO_DRIVER.load(Ordering::SeqCst);
        let driver_offered = crate::omen::driver_ours();
        let steps = lk(&STEPS).clone();
        let note = lk(&NOTE).clone();

        let rows: Vec<Div> = steps
            .iter()
            .map(|s| {
                let (word, color, detail) = match &s.state {
                    St::Pending => ("waiting", muted, String::new()),
                    St::Running => ("working…", amber(), String::new()),
                    St::Done(t) => ("done", green(), t.clone()),
                    St::Failed(t) => ("failed", danger, t.clone()),
                    St::Skipped(t) => ("skipped", muted, t.clone()),
                };
                div()
                    .h_flex()
                    .items_start()
                    .gap_3()
                    .child(div().w(px(84.)).flex_shrink_0().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(color).child(word))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().whitespace_normal().child(s.name))
                            .when(!detail.is_empty(), |this| {
                                this.child(div().text_xs().text_color(muted).whitespace_normal().child(detail))
                            }),
                    )
            })
            .collect();

        div()
            .v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .p_5()
            .rounded_sm()
            .border_1()
            .border_color(danger)
            .bg(alpha(danger, 0.08))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(3.)).h(px(18.)).flex_shrink_0().bg(danger))
                    .child(Icon::new(IconName::CircleAlert).size_5().text_color(danger))
                    .child(div().text_xl().font_family(theme::display()).child("Reset all")),
            )
            .child(div().text_xs().text_color(muted).whitespace_normal().child("BACK TO A FRESH INSTALL"))
            .child(div().whitespace_normal().child(
                "One button stops everything NoOmen runs and puts your laptop back as it was before. Then the app closes. Only the program files stay, so the next start is like the first one.",
            ))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(bullet("Omen: fans, keyboard lighting, mode and screen refresh rate go back to the laptop, OMEN Gaming Hub's tasks are switched on again, and Omen's saved settings are deleted.", danger))
                    .child(bullet("Battery: charging is set back to normal, then the charge limit service is removed.", danger))
                    .child(bullet("The tray, the background tasks and the start-up entries are stopped and removed. Theme and options go back to their defaults.", danger))
                    .child(bullet("A dated backup folder next to the program keeps your settings. The log stays too.", danger)),
            )
            .child(div().text_xs().text_color(muted).whitespace_normal().child(
                "Afterwards nothing runs, and the charge limit does not work until you set it up again on the Battery page. Windows may ask for permission up to three times. The graphics mode (Hybrid / Discrete) is left as you set it, because changing it needs a restart.",
            ))
            .when(driver_offered, |this| {
                this.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("reset-also-driver")
                                .w_full()
                                .text_sm()
                                .checked(also_driver)
                                .label("Also remove the hardware driver NoOmen installed")
                                .disabled(running)
                                .on_click(cx.listener(|_, checked: &bool, _, cx| {
                                    ALSO_DRIVER.store(*checked, Ordering::SeqCst);
                                    cx.notify();
                                })),
                        )
                        .child(div().text_xs().text_color(muted).whitespace_normal().child(
                            "This is PawnIO. Leave it ticked off if FanControl or LibreHardwareMonitor use it. Without it Omen falls back to the temperature Windows reports. It is removed after the fans are handed back.",
                        )),
                )
            })
            .child(
                Checkbox::new("reset-also-screen")
                    .w_full()
                    .text_sm()
                    .checked(also)
                    .label("Also delete my screen-time history")
                    .disabled(running)
                    .on_click(cx.listener(|_, checked: &bool, _, cx| {
                        ALSO_SCREEN.store(*checked, Ordering::SeqCst);
                        cx.notify();
                    })),
            )
            .child(
                div().h_flex().child(
                    Button::new("reset-all")
                        .outline()
                        .icon(IconName::CircleAlert)
                        .label(if running {
                            "Resetting…"
                        } else if armed {
                            "Click again to reset everything and close"
                        } else {
                            "Reset everything and close NoOmen"
                        })
                        .disabled(running)
                        .on_click(cx.listener(|view, _, _, cx| view.reset_click(cx))),
                ),
            )
            .when_some(note, |this, text| this.child(div().text_sm().text_color(danger).whitespace_normal().child(text)))
            .when(!rows.is_empty(), |this| this.child(div().v_flex().gap_2().children(rows)))
    }
}
