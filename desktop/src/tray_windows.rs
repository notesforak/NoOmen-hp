//! Windows tray via `tray-icon`/`muda` and a plain Win32 message loop.
//! No winit, tao or GPUI: the tray's hidden window is pumped directly.

use crate::{Controller, Snapshot, TrayUi, battery_icon};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_APP, WM_HOTKEY,
    WM_QUIT,
};
use windows::core::w;

// The small popup at the bottom of the screen (only used by the Alt + + shortcut).
#[path = "toast_windows.rs"]
mod toast;

/// Same icon file as the dashboard window and the exe (gui/assets/icon.ico).
const APP_ICON: &[u8] = include_bytes!("../../gui/assets/icon.ico");

/// One tray icon per colour theme (same ids as gui/src/theme.rs). Made by APPLY_NOOMEN_ICONS.bat into gui/assets.
const THEME_ICONS: [(&str, &[u8]); 5] = [
    ("ember_black", include_bytes!("../../gui/assets/icon_ember_black.ico")),
    ("neon_mint", include_bytes!("../../gui/assets/icon_neon_mint.ico")),
    ("electric_cyan", include_bytes!("../../gui/assets/icon_electric_cyan.ico")),
    ("cinema_crimson", include_bytes!("../../gui/assets/icon_cinema_crimson.ico")),
    ("ultraviolet", include_bytes!("../../gui/assets/icon_ultraviolet.ico")),
];

/// The theme the dashboard saved (its side-panel picker writes theme.txt); Ember Black when there is none.
fn saved_theme() -> String {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    let text = base
        .map(|b| b.join("hp-charge-limit-desktop").join("theme.txt"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let id = text.trim();
    THEME_ICONS
        .iter()
        .find(|(name, _)| *name == id)
        .map_or("ember_black", |(name, _)| *name)
        .to_string()
}

/// The app icon for the tray, in the colours of the chosen theme. Windows needs a file to read it from, so the
/// bytes are written to the Temp folder first.
fn app_icon() -> Option<Icon> {
    let id = saved_theme();
    let bytes = THEME_ICONS
        .iter()
        .find(|(name, _)| *name == id)
        .map_or(APP_ICON, |(_, bytes)| *bytes);
    let path = std::env::temp_dir().join(format!("noomen-tray-{id}.ico"));
    std::fs::write(&path, bytes).ok()?;
    Icon::from_path(&path, Some((32, 32))).ok()
}

/// The app icon; if it cannot be loaded, the old drawn battery icon.
fn tray_image(snapshot: &Snapshot) -> Result<Icon, String> {
    app_icon()
        .or_else(|| {
            let icon = battery_icon(snapshot.tray.capacity, snapshot.tray.bypass);
            Icon::from_rgba(icon.data, icon.width, icon.height).ok()
        })
        .ok_or_else(|| "Could not create the tray icon.".to_string())
}

/// Keyboard shortcut Alt + "+" switches the power mode (the Fn key itself is
/// invisible to Windows, so it cannot be used). Two keys work: the "+" key on
/// the main row (the = key) and the + key on the number pad.
const HOTKEYS: [(i32, u32); 2] = [(1, 0xBB), (2, 0x6B)];

/// Efficiency -> Balanced -> Performance -> Efficiency. The popup tells which
/// one was set (no sound).
/// The mode Omen sent last from this shortcut (and when): a quick second press starts from it, because the dashboard's status
/// file only refreshes about once a second.
static LAST_OMEN_MODE: std::sync::Mutex<Option<(i32, std::time::Instant)>> = std::sync::Mutex::new(None);

/// The mode (0 Eco, 1 Balanced, 2 Performance) Omen holds right now, only while Omen is IN CONTROL (active). None = Omen is not
/// running or is read-only, and the shortcut then works on the Windows slider alone, as before.
fn omen_active_mode() -> Option<i32> {
    if !omen_status_text().starts_with("Omen active") {
        return None;
    }
    if let Ok(last) = LAST_OMEN_MODE.lock() {
        if let Some((mode, at)) = *last {
            if at.elapsed() < std::time::Duration::from_secs(3) {
                return Some(mode);
            }
        }
    }
    let shown = omen_info()?.mode;
    (0..=2).contains(&shown).then_some(shown)
}

fn omen_to_power(mode: i32) -> hp_charge_limit_desktop::system::PowerMode {
    use hp_charge_limit_desktop::system::PowerMode;
    match mode {
        0 => PowerMode::Efficiency,
        2 => PowerMode::Performance,
        _ => PowerMode::Balanced,
    }
}

fn power_to_omen(mode: hp_charge_limit_desktop::system::PowerMode) -> i32 {
    use hp_charge_limit_desktop::system::PowerMode;
    match mode {
        PowerMode::Efficiency => 0,
        PowerMode::Balanced => 1,
        PowerMode::Performance => 2,
    }
}

fn cycle_power_mode(controller: &Arc<Controller>) {
    let controller = Arc::clone(controller);
    std::thread::spawn(move || {
        use hp_charge_limit_desktop::system::{self, PowerMode};
        // One mode for everything: while Omen is in control, ITS mode is the master. The shortcut cycles from Omen's mode and asks
        // Omen to switch (it saves the mode, applies it, and the dashboard shows it). The Windows slider is set to match below.
        let omen = omen_active_mode();
        let next = match omen {
            Some(mode) => omen_to_power(mode).next(),
            None => system::power_mode().unwrap_or(PowerMode::Balanced).next(),
        };
        if omen.is_some() {
            let index = power_to_omen(next);
            if let Ok(mut last) = LAST_OMEN_MODE.lock() {
                *last = Some((index, std::time::Instant::now()));
            }
            send_omen(&controller, &format!("mode {index}"));
        }
        match system::set_power_mode(next) {
            Ok(()) => {
                let accent = match next {
                    PowerMode::Efficiency => toast::accent_efficiency(),
                    PowerMode::Balanced => toast::accent_balanced(),
                    PowerMode::Performance => toast::accent_performance(),
                };
                // Same tick boxes as the dashboard (saved in a small file).
                let rate = system::apply_rate_for_mode(next);
                let second_line = match &rate {
                    Ok(Some(hz)) => format!("Screen set to {hz} Hz"),
                    Ok(None) => "Power mode changed".to_string(),
                    Err(_) => "Screen rate not changed".to_string(),
                };
                // While Omen is in control it shows its own pop-up for this mode, so the tray's one would be a second box on top.
                if omen.is_none() {
                    toast::show(format!("Switched to {}", next.label()), second_line, accent);
                }
                let notice = match rate {
                    Ok(Some(hz)) => format!("Power mode: {} · Screen {hz} Hz", next.label()),
                    Ok(None) => format!("Power mode: {}", next.label()),
                    Err(error) => format!(
                        "Power mode: {} · Screen rate not changed: {error}",
                        next.label()
                    ),
                };
                controller.set_notice(notice);
            }
            Err(error) => controller.set_notice(error),
        }
    });
}

const ID_OPEN: &str = "open-dashboard";
const ID_BYPASS: &str = "toggle-bypass";
const ID_AUTOSTART: &str = "toggle-autostart";
const ID_QUIT: &str = "quit";

/// Wakes a blocked `GetMessageW` when a background thread has a new snapshot.
const WAKE_MESSAGE: u32 = WM_APP + 1;

/// One tray per user session; a second launch exits immediately.
struct SingleInstance(HANDLE);

impl SingleInstance {
    fn acquire() -> Result<Option<Self>, String> {
        let handle = unsafe { CreateMutexW(None, true, w!("Local\\hp-charge-limit-tray")) }
            .map_err(|error| format!("Could not create the tray mutex: {error}"))?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            Ok(None)
        } else {
            Ok(Some(Self(handle)))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

enum UiMessage {
    Refresh,
}

struct WindowsUi {
    sender: Sender<UiMessage>,
    thread_id: u32,
}

impl TrayUi for WindowsUi {
    fn refresh(&self) {
        // The channel carries the work; the posted message only wakes the
        // blocking Win32 pump.
        let _ = self.sender.send(UiMessage::Refresh);
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WAKE_MESSAGE, WPARAM(0), LPARAM(0));
        }
    }

    fn quit(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------------------------------------------------------------- Omen (stage S16)
// Omen lives inside the dashboard (admin); this tray is a normal program. They talk through two small files beside the exes:
// `omen.cmd` (written here, read and deleted by the dashboard once a second) and `omen.status` (written by the dashboard, shown here).
// The dashboard does the work, only while Omen is in control, and ignores a command older than 20 s.

fn omen_file(name: &str) -> Option<std::path::PathBuf> {
    std::env::current_exe().ok()?.parent().map(|dir| dir.join(name))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The Omen line of the menu: what the dashboard last wrote, or "not running" when it is old or missing.
fn omen_status_text() -> String {
    let stale = "Omen: not running".to_string();
    let Some(path) = omen_file("omen.status") else {
        return stale;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return stale;
    };
    let mut lines = text.lines();
    let stamp: u64 = lines.next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    if unix_now().saturating_sub(stamp) > 20 {
        return stale;
    }
    lines.next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).unwrap_or(stale)
}

/// Hands one command to the dashboard ("mode 1", "fan 0", "light 2", "gfx 3", "show").
fn send_omen(controller: &Controller, command: &str) {
    let Some(path) = omen_file("omen.cmd") else {
        controller.set_notice("Could not find the install folder".to_string());
        return;
    };
    match std::fs::write(&path, format!("{}\n{command}\n", unix_now())) {
        Ok(()) => controller.set_notice(format!("Sent to Omen: {command}")),
        Err(error) => controller.set_notice(format!("Could not reach Omen: {error}")),
    }
}

// ---------------------------------------------------------------- Omen in the background
// The dashboard (admin) can run hidden: it writes `gui.alive` every 3 s. Then "Open dashboard" must not start a second copy: it sends
// `show`. If it is not running but the logon task exists (Omen settings: Run Omen in the background), the task is started (no UAC
// question, the task has the highest rights) and `show` follows; the dashboard reads the command a moment after it is up.
const BG_TASK: &str = "HP Charge Limit Omen";
const BG_TASK_WINDOW: &str = "HP Charge Limit Omen Window";

/// gui.alive is "<unix time>\n<host|window>\n": the first line tells if Omen's exe runs (without a window, or with one).
fn gui_alive() -> bool {
    let Some(path) = omen_file("gui.alive") else { return false };
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    let stamp: u64 = text.lines().next().and_then(|l| l.trim().parse().ok()).unwrap_or(0);
    unix_now().saturating_sub(stamp) <= 15
}

fn schtasks_ok(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("schtasks")
        .args(args)
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Tells the dashboard where its next window should open ("battery" or "omen"): the window is a new process and reads this note
/// (open.page beside the exes) when it starts. The dashboard ignores a note older than 30 s.
fn write_landing(omen: bool) {
    if let Some(path) = omen_file("open.page") {
        let _ = std::fs::write(path, format!("{}\n{}\n", unix_now(), if omen { "omen" } else { "battery" }));
    }
}

/// True when the click was handled here (the dashboard runs hidden, or the logon task was started); false = start it the old way.
pub(crate) fn show_background(controller: &Controller) -> bool {
    if gui_alive() {
        send_omen(controller, "show"); // the window-less host starts the window (on Battery); an open window comes to the front
        return true;
    }
    // nothing runs: the on-demand window task (highest rights, no question), else the logon task (host) plus `show`
    if schtasks_ok(&["/Query", "/TN", BG_TASK_WINDOW]) {
        write_landing(false); // the window opens on Battery
        if schtasks_ok(&["/Run", "/TN", BG_TASK_WINDOW]) {
            controller.set_notice("Opening the dashboard...".to_string());
            return true;
        }
    }
    if schtasks_ok(&["/Query", "/TN", BG_TASK]) && schtasks_ok(&["/Run", "/TN", BG_TASK]) {
        send_omen(controller, "show");
        controller.set_notice("Starting Omen in the background...".to_string());
        return true;
    }
    false
}

/// A click in the Omen submenu: the item id is "omen-" + the command.
fn omen_menu_click(controller: &Controller, id: &str) {
    let command = id.trim_start_matches("omen-");
    if command == "show" {
        // "Open Omen tab": the window opens on Omen, not on Battery
        controller.open_dashboard(); // starts the dashboard when it is not running
        write_landing(true);
        send_omen(controller, "show-omen");
        return;
    }
    send_omen(controller, command);
}

fn add_omen_items(omen: &Submenu, items: &[(&str, &str)]) -> Result<(), String> {
    for (id, label) in items {
        omen.append(&MenuItem::with_id(*id, *label, true, None))
            .map_err(|error| format!("Could not build the Omen menu: {error}"))?;
    }
    omen.append(&PredefinedMenuItem::separator())
        .map_err(|error| format!("Could not build the Omen menu: {error}"))
}

/// One group of the Omen menu ("mode", "fan", "light", "gfx"): every entry is a tick box, the one that matches the dashboard is ticked.
/// The id is "omen-<group> <value>" and `value` is what the dashboard's status line reports for that group.
fn add_omen_checks(
    omen: &Submenu,
    group: &'static str,
    items: &[(i32, &str)],
    checks: &mut Vec<(&'static str, i32, CheckMenuItem)>,
) -> Result<(), String> {
    for (value, label) in items {
        let item = CheckMenuItem::with_id(format!("omen-{group} {value}"), *label, true, false, None);
        omen.append(&item).map_err(|error| format!("Could not build the Omen menu: {error}"))?;
        checks.push((group, *value, item));
    }
    omen.append(&PredefinedMenuItem::separator())
        .map_err(|error| format!("Could not build the Omen menu: {error}"))
}

/// What the dashboard wrote on the third line of omen.status ("m=1 f=0 l=1 g=0 t=63 tt=1"): the current mode, fan choice, lighting
/// mode, graphics mode, CPU temperature and whether the tray icon should show it. None when the file is old or missing.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OmenInfo {
    mode: i32,
    fan: i32,
    light: i32,
    gfx: i32,
    temp: i32,
    show_temp: bool,
}

impl OmenInfo {
    fn value_of(&self, group: &str) -> i32 {
        match group {
            "mode" => self.mode,
            "fan" => self.fan,
            "light" => self.light,
            _ => self.gfx,
        }
    }
}

fn omen_info() -> Option<OmenInfo> {
    let text = std::fs::read_to_string(omen_file("omen.status")?).ok()?;
    let mut lines = text.lines();
    let stamp: u64 = lines.next()?.trim().parse().ok()?;
    if unix_now().saturating_sub(stamp) > 20 {
        return None;
    }
    lines.next()?;
    let mut info = OmenInfo { mode: -1, fan: -1, light: -1, gfx: -1, temp: -1, show_temp: false };
    for token in lines.next()?.split_whitespace() {
        let Some((key, value)) = token.split_once('=') else { continue };
        let Ok(number) = value.parse::<i32>() else { continue };
        match key {
            "m" => info.mode = number,
            "f" => info.fan = number,
            "l" => info.light = number,
            "g" => info.gfx = number,
            "t" => info.temp = number,
            "tt" => info.show_temp = number != 0,
            _ => {}
        }
    }
    Some(info)
}

/// 3 x 5 digits for the temperature on the icon.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// Accent, caution and hot colours (R, G, B) of a theme: the same values as gui/src/theme.rs.
fn theme_rgb(id: &str) -> [(u8, u8, u8); 3] {
    let hex: [u32; 3] = match id {
        "neon_mint" => [0x1DB954, 0xFACC15, 0xFF5A36],
        "electric_cyan" => [0x25D1DA, 0xFBBF24, 0xF43F5E],
        "cinema_crimson" => [0xE50914, 0xFB8500, 0xFF2A2A],
        "ultraviolet" => [0x9146FF, 0xFACC15, 0xF43F5E],
        _ => [0xF04E18, 0xF59E0B, 0xDC2626],
    };
    hex.map(|h| ((h >> 16) as u8, (h >> 8) as u8, h as u8))
}

/// The tray icon as the CPU temperature: near-black tile with a frame and digits in the theme's accent colour (caution colour
/// from 70 degrees, hot colour from 85), like Ohman's "Temperature in the tray" but in the NoOmen colours.
fn temp_icon(temp: i32) -> Option<Icon> {
    let t = temp.clamp(0, 99);
    let [accent, caution, hot] = theme_rgb(&saved_theme());
    let (r, g, b) = if t < 70 { accent } else if t < 85 { caution } else { hot };
    let mut px = vec![0u8; 32 * 32 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            if (x < 2 || x > 29) && (y < 2 || y > 29) {
                continue;
            }
            // a 2 px frame in the accent colour around a near-black inside
            let edge = x < 2 || x > 29 || y < 2 || y > 29;
            let (pr, pg, pb) = if edge { (r, g, b) } else { (12u8, 12u8, 14u8) };
            let i = (y * 32 + x) * 4;
            px[i] = pr;
            px[i + 1] = pg;
            px[i + 2] = pb;
            px[i + 3] = 255;
        }
    }
    let digits: Vec<usize> = if t >= 10 { vec![(t / 10) as usize, (t % 10) as usize] } else { vec![t as usize] };
    let scale = 4usize;
    let width = 3 * scale;
    let gap = 2usize;
    let total = digits.len() * width + (digits.len() - 1) * gap;
    let x0 = (32 - total) / 2;
    let y0 = (32 - 5 * scale) / 2;
    for (n, digit) in digits.iter().enumerate() {
        for row in 0..5usize {
            for col in 0..3usize {
                if (DIGITS[*digit][row] >> (2 - col)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let x = x0 + n * (width + gap) + col * scale + sx;
                            let y = y0 + row * scale + sy;
                            let i = (y * 32 + x) * 4;
                            px[i] = r;
                            px[i + 1] = g;
                            px[i + 2] = b;
                            px[i + 3] = 255;
                        }
                    }
                }
            }
        }
    }
    Icon::from_rgba(px, 32, 32).ok()
}

struct MenuHandles {
    status: MenuItem,
    omen_status: MenuItem,
    bypass: MenuItem,
    autostart: CheckMenuItem,
    /// (group, value, item): the tick boxes of the Omen submenu.
    omen_checks: Vec<(&'static str, i32, CheckMenuItem)>,
    /// The temperature drawn on the icon now (None = the normal app icon).
    shown_temp: std::cell::Cell<Option<i32>>,
    /// The theme whose icon is on the tray now; when the dashboard saves another one, the icon follows.
    shown_theme: std::cell::RefCell<String>,
}

/// Ticks the entries that match the dashboard (nothing ticked while the dashboard is not running).
fn apply_omen_checks(handles: &MenuHandles) {
    let info = omen_info();
    for (group, value, item) in &handles.omen_checks {
        item.set_checked(info.is_some_and(|i| i.value_of(group) == *value));
    }
}

fn build_menu(snapshot: &Snapshot) -> Result<(Menu, MenuHandles), String> {
    let status = MenuItem::with_id("status", snapshot.menu_status(), false, None);
    let open = MenuItem::with_id(ID_OPEN, "Open dashboard", true, None);
    let bypass = MenuItem::with_id(
        ID_BYPASS,
        snapshot.bypass_label(),
        snapshot.can_toggle_bypass(),
        None,
    );
    let autostart = CheckMenuItem::with_id(
        ID_AUTOSTART,
        "Start tray at login",
        true,
        snapshot.autostart,
        None,
    );
    let quit = MenuItem::with_id(ID_QUIT, "Quit tray", true, None);
    let separator_1 = PredefinedMenuItem::separator();
    let separator_2 = PredefinedMenuItem::separator();
    let separator_3 = PredefinedMenuItem::separator();

    // Omen submenu: modes, fan modes, keyboard lighting, graphics (asked in the dashboard first), open the tab
    let omen_status = MenuItem::with_id("omen-status", omen_status_text(), false, None);
    let omen = Submenu::with_id("omen-menu", "Omen", true);
    omen.append(&omen_status)
        .map_err(|error| format!("Could not build the Omen menu: {error}"))?;
    omen.append(&PredefinedMenuItem::separator())
        .map_err(|error| format!("Could not build the Omen menu: {error}"))?;
    let mut omen_checks: Vec<(&'static str, i32, CheckMenuItem)> = Vec::new();
    add_omen_checks(&omen, "mode", &[(0, "Eco mode"), (1, "Balanced mode"), (2, "Performance mode")], &mut omen_checks)?;
    add_omen_checks(&omen, "fan", &[(0, "Fans: Auto"), (1, "Fans: Max"), (2, "Fans: Curve")], &mut omen_checks)?;
    add_omen_checks(&omen, "light", &[(0, "Keyboard lighting: Off"), (1, "Keyboard lighting: Omen"), (2, "Keyboard lighting: Windows")], &mut omen_checks)?;
    add_omen_checks(
        &omen,
        "gfx",
        &[(0, "Graphics: Hybrid (asks first)"), (1, "Graphics: Discrete (asks first)"), (3, "Graphics: iGPU only (asks first)")],
        &mut omen_checks,
    )?;
    omen.append(&MenuItem::with_id("omen-show", "Open Omen tab", true, None))
        .map_err(|error| format!("Could not build the Omen menu: {error}"))?;
    omen.append(&MenuItem::with_id("omen-quit", "Exit Omen completely", true, None))
        .map_err(|error| format!("Could not build the Omen menu: {error}"))?;

    let menu = Menu::new();
    menu.append_items(&[
        &status,
        &separator_1,
        &open,
        &bypass,
        &omen,
        &separator_2,
        &autostart,
        &separator_3,
        &quit,
    ])
    .map_err(|error| format!("Could not build the tray menu: {error}"))?;

    Ok((
        menu,
        MenuHandles {
            status,
            omen_status,
            bypass,
            autostart,
            omen_checks,
            shown_temp: std::cell::Cell::new(None),
            shown_theme: std::cell::RefCell::new(saved_theme()),
        },
    ))
}

fn update_menu(handles: &MenuHandles, tray: &mut TrayIcon, controller: &Controller) {
    let snapshot = controller.snapshot();
    handles.status.set_text(snapshot.menu_status());
    handles.omen_status.set_text(omen_status_text());
    handles.bypass.set_text(snapshot.bypass_label());
    handles.bypass.set_enabled(snapshot.can_toggle_bypass());
    handles.autostart.set_checked(snapshot.autostart);
    apply_omen_checks(handles);
    // the CPU temperature on the icon (Omen's "Temperature in the tray" switch), else the normal icon
    let info = omen_info();
    let want = info.filter(|i| i.show_temp && i.temp >= 0).map(|i| i.temp.clamp(0, 99));
    let theme_now = saved_theme();
    let theme_changed = *handles.shown_theme.borrow() != theme_now;
    if theme_changed {
        // another colour theme was picked in the dashboard: repaint the tray icon in its colours (the number icon too)
        *handles.shown_theme.borrow_mut() = theme_now;
        handles.shown_temp.set(Some(-1));
    }
    if want != handles.shown_temp.get() {
        match want {
            Some(t) => {
                if let Some(icon) = temp_icon(t) {
                    let _ = tray.set_icon(Some(icon));
                    handles.shown_temp.set(want);
                }
            }
            None => {
                if let Ok(icon) = tray_image(&snapshot) {
                    let _ = tray.set_icon(Some(icon));
                    handles.shown_temp.set(None);
                }
            }
        }
    }
    // the tooltip gets the Omen line too when it fits (Windows cuts a tooltip at 127 characters)
    let mut tip: String = snapshot.tooltip().to_string();
    if info.is_some() {
        let line = omen_status_text();
        if tip.chars().count() + 1 + line.chars().count() <= 120 {
            tip.push('\n');
            tip.push_str(&line);
        }
    }
    let _ = tray.set_tooltip(Some(tip));
}

pub fn run(controller: Arc<Controller>) -> Result<(), String> {
    let _instance = match SingleInstance::acquire()? {
        Some(instance) => instance,
        None => return Ok(()),
    };

    let snapshot = controller.snapshot();
    let (menu, handles) = build_menu(&snapshot)?;
    let icon = tray_image(&snapshot)?;

    let mut tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .with_tooltip(snapshot.tooltip())
        // Left click opens the dashboard; right click still opens the menu.
        .with_menu_on_left_click(false)
        .build()
        .map_err(|error| format!("Could not create the tray icon: {error}"))?;

    let (sender, receiver) = mpsc::channel();
    let ui = Arc::new(WindowsUi {
        sender,
        thread_id: unsafe { GetCurrentThreadId() },
    });
    controller.set_ui(ui);
    controller.spawn_refresh_loop();

    let registered: Vec<i32> = HOTKEYS
        .iter()
        .copied()
        .filter(|&(id, key)| {
            unsafe { RegisterHotKey(None, id, MOD_ALT | MOD_NOREPEAT, key) }.is_ok()
        })
        .map(|(id, _)| id)
        .collect();
    if registered.is_empty() {
        controller.set_notice("Shortcut Alt+Plus is used by another app".to_string());
    }

    let menu_events = MenuEvent::receiver();
    let tray_events = TrayIconEvent::receiver();

    loop {
        let mut message = MSG::default();
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
        if message.message == WM_HOTKEY
            && HOTKEYS
                .iter()
                .any(|&(id, _)| message.wParam.0 == id as usize)
        {
            cycle_power_mode(&controller);
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        // Both crates send events synchronously from the window procedures
        // dispatched above, so draining now is race-free.
        while let Ok(event) = menu_events.try_recv() {
            match event.id.as_ref() {
                ID_OPEN => controller.open_dashboard(),
                ID_BYPASS => controller.toggle_bypass(),
                ID_AUTOSTART => controller.toggle_autostart(),
                ID_QUIT => controller.request_quit(),
                id if id.starts_with("omen-") => {
                    omen_menu_click(&controller, id);
                    apply_omen_checks(&handles); // a tick box flips itself on click: put it back to what the dashboard says
                }
                _ => {}
            }
        }
        while let Ok(event) = tray_events.try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                controller.open_dashboard();
            }
        }
        while receiver.try_recv().is_ok() {
            update_menu(&handles, &mut tray, &controller);
        }

        if !controller.is_running() {
            break;
        }
    }

    for id in registered {
        unsafe {
            let _ = UnregisterHotKey(None, id);
        }
    }
    controller.shutdown_ui();
    // Dropping the tray removes the icon and its hidden window. The dashboard
    // is intentionally left running.
    drop(tray);
    Ok(())
}
