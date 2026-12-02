//! Omen in the background, like Ohman in the tray. TWO shapes of the same exe (never both at once, only one may write to the laptop):
//!  * HOST (`--hidden`): no window and no window library at all (about the size of the engine, not 82 MB). It runs the engine, the
//!    hotkeys, the OMEN key, the benchmark pill and the tray's Omen menu (omen\headless.rs).
//!  * WINDOW (normal start): the dashboard with the Omen tab. When it opens it takes the engine over from the host; when it closes
//!    (and Omen is in control, or "Run Omen in the background" is on) it hands the engine back to a new host and ends, so the
//!    window memory is freed. The fans are handed to the firmware for a few seconds during each hand-over, then the saved Omen
//!    settings are applied again by the new side.
//!  * "Run Omen in the background" (Settings) makes two Windows scheduled tasks: "HP Charge Limit Omen" (at logon, starts the HOST,
//!    elevated, no question, battery start/stop allowed) and "HP Charge Limit Omen Window" (on demand, starts the WINDOW, used for
//!    the hand-over: a process started by a task would be ended with that task, a process started by a second task is not).
//!    A flag file `omen.bg` beside the exe says the switch is on. With it on, Omen takes control by itself once per start.
//!  * `gui.alive` ("<unix time>\n<host|window>\n", every 3 s) tells the tray and a second start which side is running.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TITLE: &str = "HP Charge Limit";
pub(super) const TASK: &str = "HP Charge Limit Omen";
pub(super) const TASK_WIN: &str = "HP Charge Limit Omen Window";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static QUIT: AtomicBool = AtomicBool::new(false);
static RELEASE: AtomicBool = AtomicBool::new(false);
static AUTO_ARMED: AtomicBool = AtomicBool::new(false);
/// Started by a hand-over (`--resume`) or as the host: Omen is wanted, whatever the flag file says.
static RESUME: AtomicBool = AtomicBool::new(false);
/// `--omen`: the window opens on the Omen tab.
static START_OMEN: AtomicBool = AtomicBool::new(false);
/// This process is the HOST (no window).
static HEADLESS: AtomicBool = AtomicBool::new(false);
static LAST_ALIVE: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Role {
    Host,
    Window,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn ShowWindow(h: isize, cmd: i32) -> i32;
    fn SetForegroundWindow(h: isize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn window() -> isize {
    let t = wide(TITLE);
    unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) }
}

/// The window goes away; the process keeps running (not used for closing any more, kept for the tray's "show").
pub(super) fn hide() {
    let h = window();
    if h != 0 {
        unsafe {
            ShowWindow(h, 0); // SW_HIDE
        }
    }
}

/// The window comes back (also from minimised).
pub(super) fn show() {
    let h = window();
    if h != 0 {
        unsafe {
            ShowWindow(h, 9); // SW_RESTORE
            SetForegroundWindow(h);
        }
    }
}

fn flag_path() -> std::path::PathBuf {
    ohman_rs::meta::exe_dir().join("omen.bg")
}

/// "Run Omen in the background" is on.
pub(super) fn enabled() -> bool {
    flag_path().exists()
}

pub(super) fn set_resume() {
    RESUME.store(true, Ordering::SeqCst);
}

/// Omen is wanted from the first moment of this start (the switch is on, or this start is a hand-over / the host).
pub(super) fn wants_omen() -> bool {
    enabled() || RESUME.load(Ordering::SeqCst)
}

pub(super) fn set_start_on_omen() {
    START_OMEN.store(true, Ordering::SeqCst);
}

/// True once: the window should open on the Omen tab.
pub(super) fn take_start_on_omen() -> bool {
    START_OMEN.swap(false, Ordering::SeqCst)
}

pub(super) fn set_headless() {
    HEADLESS.store(true, Ordering::SeqCst);
}

fn landing_path() -> std::path::PathBuf {
    ohman_rs::meta::exe_dir().join("open.page")
}

/// Remembers where the next dashboard window should open: Omen (the Omen menu, the OMEN key, a benchmark) or Battery (the tray's
/// "Open dashboard"). The host writes it before it hands over to the window, because the window is a new process.
pub(super) fn set_landing(omen: bool) {
    let _ = std::fs::write(landing_path(), format!("{}\n{}\n", now(), if omen { "omen" } else { "battery" }));
}

/// True when the window should open on the Omen tab. Reads and removes open.page; a missing or old (30 s) note means Battery.
pub(super) fn take_landing_omen() -> bool {
    let path = landing_path();
    let Ok(text) = std::fs::read_to_string(&path) else { return false };
    let _ = std::fs::remove_file(&path);
    let mut lines = text.lines();
    let stamp: u64 = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    if now().saturating_sub(stamp) > 30 {
        return false;
    }
    lines.next().map(str::trim) == Some("omen")
}

/// True once per start while Omen is wanted: Omen takes control by itself (the saved settings are applied).
pub(super) fn auto_arm_due() -> bool {
    wants_omen() && !AUTO_ARMED.swap(true, Ordering::SeqCst)
}

pub(super) fn request_quit() {
    QUIT.store(true, Ordering::SeqCst);
}

pub(super) fn quit_requested() -> bool {
    QUIT.swap(false, Ordering::SeqCst)
}

/// A new window asked the host to let go of the engine (it ends without starting a window).
pub(super) fn request_release() {
    RELEASE.store(true, Ordering::SeqCst);
}

pub(super) fn release_requested() -> bool {
    RELEASE.swap(false, Ordering::SeqCst)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn alive_path() -> std::path::PathBuf {
    ohman_rs::meta::exe_dir().join("gui.alive")
}

/// Called often: writes gui.alive at most every 3 s.
pub(super) fn alive_tick() {
    {
        let mut last = LAST_ALIVE.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let role = if HEADLESS.load(Ordering::SeqCst) { "host" } else { "window" };
    let _ = std::fs::write(alive_path(), format!("{}\n{role}\n", now()));
}

pub(super) fn clear_alive() {
    let _ = std::fs::remove_file(alive_path());
}

/// Which side of Omen runs right now (another process): None when nothing fresh is written (a crashed one leaves an old stamp).
pub(super) fn alive_role() -> Option<Role> {
    let text = std::fs::read_to_string(alive_path()).ok()?;
    let mut lines = text.lines();
    let stamp: u64 = lines.next()?.trim().parse().ok()?;
    if now().saturating_sub(stamp) > 8 {
        return None;
    }
    match lines.next().map(str::trim) {
        Some("host") => Some(Role::Host),
        _ => Some(Role::Window),
    }
}

/// Waits (at most `secs`) until the other side has ended and let go of the engine.
pub(super) fn wait_host_gone(secs: u64) {
    let t0 = Instant::now();
    while alive_role().is_some() && t0.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// One line for the other side, in the tray's own file format ("<unix time>\n<command>\n", read by tray_cmd::poll).
pub(super) fn send_command(command: &str) {
    let _ = std::fs::write(ohman_rs::meta::exe_dir().join("omen.cmd"), format!("{}\n{command}\n", now()));
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn schtasks(args: &[&str]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run schtasks: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(text.trim().to_string()) }
}

pub(super) fn task_exists() -> bool {
    schtasks(&["/Query", "/TN", TASK]).is_ok()
}

/// Starts the WINDOW side (after the host ended): through its own task when it exists (so it is not ended with the host's task),
/// else directly, detached from the old process.
pub(super) fn start_window() {
    if schtasks(&["/Run", "/TN", TASK_WIN]).is_ok() {
        ohman_rs::log::write("omen: dashboard window started (task)");
        return;
    }
    spawn_direct(&["--resume", "--omen"]);
}

/// Starts the HOST side (after the window ended).
pub(super) fn start_headless() {
    if schtasks(&["/Run", "/TN", TASK]).is_ok() {
        ohman_rs::log::write("omen: background host started (task)");
        return;
    }
    spawn_direct(&["--hidden"]);
}

fn spawn_direct(args: &[&str]) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let Ok(exe) = std::env::current_exe() else {
        ohman_rs::log::write("omen: could not find the exe to start the other side");
        return;
    };
    let first = std::process::Command::new(&exe).args(args).creation_flags(DETACHED_PROCESS | NEW_PROCESS_GROUP | BREAKAWAY_FROM_JOB).spawn();
    let result = match first {
        Ok(c) => Ok(c),
        // breakaway not allowed for this job: start it without
        Err(_) => std::process::Command::new(&exe).args(args).creation_flags(DETACHED_PROCESS | NEW_PROCESS_GROUP).spawn(),
    };
    match result {
        Ok(_) => ohman_rs::log::write(&format!("omen: started the other side directly ({})", args.join(" "))),
        Err(e) => ohman_rs::log::write(&format!("omen: could not start the other side: {e}")),
    }
}

fn task_xml(user: &str, exe: &str, args: &str, at_logon: bool, text: &str) -> String {
    let triggers = if at_logon {
        format!(
            "<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId><Delay>PT15S</Delay></LogonTrigger></Triggers>\r\n",
            user = xml_escape(user)
        )
    } else {
        String::new()
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\r\n\
<RegistrationInfo><Description>{text}</Description></RegistrationInfo>\r\n\
{triggers}\
<Principals><Principal id=\"Author\"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>\r\n\
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><AllowHardTerminate>true</AllowHardTerminate><StartWhenAvailable>true</StartWhenAvailable><AllowStartOnDemand>true</AllowStartOnDemand><Enabled>true</Enabled><Hidden>false</Hidden><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>7</Priority></Settings>\r\n\
<Actions Context=\"Author\"><Exec><Command>{cmd}</Command><Arguments>{args}</Arguments></Exec></Actions>\r\n\
</Task>\r\n",
        text = xml_escape(text),
        user = xml_escape(user),
        cmd = xml_escape(exe),
        args = xml_escape(args),
    )
}

fn create_task(name: &str, xml: &str) -> Result<(), String> {
    // schtasks wants UTF-16 with a byte order mark
    let mut bytes: Vec<u8> = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let path = std::env::temp_dir().join("hp-charge-limit-omen-task.xml");
    std::fs::write(&path, bytes).map_err(|e| format!("could not write the task file: {e}"))?;
    let result = schtasks(&["/Create", "/TN", name, "/XML", &path.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&path);
    result.map(|_| ())
}

/// On: the logon task (starts the host hidden with the highest rights), the on-demand window task, and the flag file.
/// Off: all removed. Needs administrator rights (the dashboard has them). Nothing else on the PC is touched.
pub(super) fn set_task(on: bool) -> Result<(), String> {
    if !on {
        let _ = std::fs::remove_file(flag_path());
        for name in [TASK, TASK_WIN] {
            if schtasks(&["/Query", "/TN", name]).is_ok() {
                schtasks(&["/Delete", "/TN", name, "/F"])?;
            }
        }
        ohman_rs::log::write("omen: background start at login switched off");
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| format!("could not find the exe: {e}"))?;
    let exe = exe.to_string_lossy().to_string();
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    create_task(
        TASK,
        &task_xml(&user, &exe, "--hidden", true, "Starts the HP Charge Limit Omen host (no window) at logon so Omen keeps running in the background."),
    )?;
    create_task(
        TASK_WIN,
        &task_xml(&user, &exe, "--resume --omen", false, "Opens the HP Charge Limit dashboard window with the highest rights (used when the Omen host hands over)."),
    )?;
    std::fs::write(flag_path(), "1\n").map_err(|e| format!("could not write the flag file: {e}"))?;
    ohman_rs::log::write("omen: background start at login switched on (scheduled tasks created)");
    Ok(())
}
