// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs part 4 (lines 570-760 in the C#): which game (deny list, names, the window in front, the screen it is on), the machine
// the run was made on, and the two short cue tones.
//
// PORT-NOTE: C# passed window and process handles as IntPtr; here both are `isize` (`Hwnd`, `Handle`), so they can sit in structures
// shared between threads. 0 = none, as IntPtr.Zero was.
// PORT-NOTE: C# read the game names from an embedded resource (Ohman.games.txt); here `include_str!` of third_party\CapFrameX\games.txt,
// which COPY_ASSETS.bat puts next to Cargo.toml.
// PORT-NOTE: the exe's FileDescription (FileVersionInfo in C#) is read with version.dll, trying the file's own translation first.
// PORT-NOTE: C# Cues played its two tones with System.Media.SoundPlayer. Same here, with winmm PlaySoundW from memory, asynchronous,
// SND_NODEFAULT (so a failure never falls back to a system beep). The tones are the only sound Ohman makes, exactly as in C#.

use crate::log;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// A window handle (HWND); 0 = none.
pub type Hwnd = isize;
/// A process handle; 0 = none.
pub type Handle = isize;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[allow(dead_code)]
struct MonitorInfoEx {
    size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
    device: [u16; 32],
}

/// DEVMODEW, display variant (220 bytes).
#[repr(C)]
#[allow(dead_code)]
struct DevMode {
    device_name: [u16; 32],
    spec_version: u16,
    driver_version: u16,
    size: u16,
    driver_extra: u16,
    fields: u32,
    position_orientation_union: [i32; 4], // POINTL + orientation + fixed output (the printer variant shares the 16 bytes)
    color: i16,
    duplex: i16,
    y_resolution: i16,
    tt_option: i16,
    collate: i16,
    form_name: [u16; 32],
    log_pixels: u16,
    bits_per_pel: u32,
    pels_width: u32,
    pels_height: u32,
    display_flags: u32,
    display_frequency: u32,
    icm_method: u32,
    icm_intent: u32,
    media_type: u32,
    dither_type: u32,
    reserved1: u32,
    reserved2: u32,
    panning_width: u32,
    panning_height: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> *mut c_void;
    fn GetAncestor(h: *mut c_void, flags: u32) -> *mut c_void;
    fn GetWindowThreadProcessId(h: *mut c_void, pid: *mut u32) -> u32;
    fn GetClassNameW(h: *mut c_void, buf: *mut u16, max: i32) -> i32;
    fn GetWindowTextW(h: *mut c_void, buf: *mut u16, max: i32) -> i32;
    fn EnumChildWindows(parent: *mut c_void, cb: unsafe extern "system" fn(*mut c_void, isize) -> i32, l: isize) -> i32;
    fn MonitorFromWindow(h: *mut c_void, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(m: *mut c_void, mi: *mut MonitorInfoEx) -> i32;
    fn EnumDisplaySettingsW(dev: *const u16, mode: u32, dm: *mut DevMode) -> i32;
    fn GetClientRect(h: *mut c_void, r: *mut Rect) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(h: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(path: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(path: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(block: *const c_void, sub: *const u16, buf: *mut *mut c_void, len: *mut u32) -> i32;
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u8, module: *mut c_void, flags: u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ================================================================== which game ================================
/// Finding the game: the process that owns the window in front and is drawing frames. Launchers, browsers, overlays and the shell draw
/// frames too, so they are never candidates.
pub struct Games;

/// A curated union of OCAT's deny list, PresentMon's TargetBlockList.txt and CapFrameX's ignore list: exe names, lower case, no
/// extension. Real games that ended up on those lists (Minecraft's javaw, VRChat, Roblox) are left off on purpose.
const DENY: &[&str] = &[
    "dwm", "explorer", "applicationframehost", "shellexperiencehost", "startmenuexperiencehost", "searchhost", "searchapp", "searchui", "minisearchhost",
    "textinputhost", "lockapp", "logonui", "csrss", "svchost", "dllhost", "conhost", "taskhostw", "backgroundtaskhost", "taskmgr", "systemsettings",
    "screenclippinghost", "screensketch", "snippingtool", "credentialuibroker", "gamebar", "gamebar_widget", "gamebarftserver", "desktopoverlayhost",
    "windowsterminal", "openconsole", "cmd", "powershell", "pwsh", "notepad", "mspaint", "photos", "video.ui",
    "chrome", "msedge", "msedgewebview2", "microsoftedge", "firefox", "opera", "opera_gx", "brave", "vivaldi", "arc", "comet",
    "steam", "steamwebhelper", "steamtours", "epicgameslauncher", "epicwebhelper", "epiconlineservicesuihelper", "eadesktop", "eabackgroundservice", "origin",
    "battle.net", ".battle.net", "galaxyclient", "galaxyclient helper", "gog galaxy notifications renderer", "upc", "uplay", "uplaywebcore", "ubisoftgamelauncher", "ubisoftconnect",
    "riot client", "riotclientux", "riotclientuxrender", "leagueclientux", "leagueclientuxrender", "bethesdanetlauncher", "rsi launcher", "starcitizen_launcher",
    "paradox launcher", "xboxapp", "xboxpcapp", "gamingservices", "playnite.desktopapp", "playnite.fullscreenapp", "launchbox", "skif", "launcher", "setup", "updater",
    "nvidia overlay", "nvidia share", "nvidia app", "nvidia geforce experience", "nvcplui", "radeonsoftware", "radeonsettings", "amdrsserv", "intelgraphicssoftware", "arccontrol",
    "rtss", "msiafterburner", "obs64", "obs32", "streamlabs obs", "medal", "medalencoder", "discord", "wgc_renderer", "wgc_renderer_host", "losslessscaling", "magpie",
    "wallpaper32", "wallpaper64", "livelywpf", "slack", "teams", "ms-teams", "telegram", "whatsapp", "spotify", "code", "devenv",
    "armourycrate", "icue", "lghub", "steelseriesgg", "nzxt cam", "fancontrol", "hwinfo64", "omen command center", "omencommandcenterbackground", "hp.omen.omencommandcenter",
    "presentmon", "capframex", "ocat", "ohman", "noomen", "hp-charge-limit-gui", "hp-charge-limit-tray", "vrcompositor", "vrmonitor", "oculusclient",
];

static GAME_NAMES: &str = include_str!("../../third_party/CapFrameX/games.txt");
static NAMES: OnceLock<HashMap<String, String>> = OnceLock::new();

fn names() -> &'static HashMap<String, String> {
    NAMES.get_or_init(|| {
        let mut d: HashMap<String, String> = HashMap::new();
        let text = GAME_NAMES.strip_prefix('\u{feff}').unwrap_or(GAME_NAMES);
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(t) = line.find('\t').filter(|t| *t > 0) {
                d.entry(line[..t].to_lowercase()).or_insert_with(|| line[t + 1..].trim().to_string());
            }
        }
        d
    })
}

fn cut(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() > 40 {
        s.chars().take(40).collect::<String>().trim_end().to_string()
    } else {
        s.to_string()
    }
}

fn class_of(h: *mut c_void) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.clamp(0, 64) as usize])
}

/// EnumChildWindows callback: `l` points at a u32 that receives the pid of the first Windows.UI.Core.CoreWindow; stops there.
unsafe extern "system" fn find_core_window(h: *mut c_void, l: isize) -> i32 {
    unsafe {
        if class_of(h) == "Windows.UI.Core.CoreWindow" {
            GetWindowThreadProcessId(h, l as *mut u32);
            return 0;
        }
    }
    1
}

/// The FileDescription string of an exe's version resource.
fn file_description(path: &str) -> Option<String> {
    let p = wide(path);
    unsafe {
        let mut dummy = 0u32;
        let size = GetFileVersionInfoSizeW(p.as_ptr(), &mut dummy);
        if size == 0 {
            return None;
        }
        // u64 cells so the block is 8-aligned: the strings and the translation table inside it are read as 16-bit values
        let mut data = vec![0u64; (size as usize).div_ceil(8) + 1];
        if GetFileVersionInfoW(p.as_ptr(), 0, size, data.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        let mut langs: Vec<String> = Vec::new();
        let sub = wide(r"\VarFileInfo\Translation");
        let mut buf: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if VerQueryValueW(data.as_ptr() as *const c_void, sub.as_ptr(), &mut buf, &mut len) != 0 && !buf.is_null() && len >= 4 {
            let n = (len / 4) as usize;
            let words = std::slice::from_raw_parts(buf as *const u16, n * 2);
            for i in 0..n {
                langs.push(format!("{:04x}{:04x}", words[i * 2], words[i * 2 + 1]));
            }
        }
        for fallback in ["040904b0", "040904e4", "000004b0"] {
            if !langs.iter().any(|l| l.eq_ignore_ascii_case(fallback)) {
                langs.push(fallback.to_string());
            }
        }
        for l in langs {
            let q = wide(&format!(r"\StringFileInfo\{l}\FileDescription"));
            let mut sb: *mut c_void = std::ptr::null_mut();
            let mut sl = 0u32;
            if VerQueryValueW(data.as_ptr() as *const c_void, q.as_ptr(), &mut sb, &mut sl) != 0 && !sb.is_null() && sl > 0 {
                let chars = std::slice::from_raw_parts(sb as *const u16, sl as usize);
                return Some(String::from_utf16_lossy(chars).trim_end_matches('\0').to_string());
            }
        }
        None
    }
}

impl Games {
    pub fn denied(stem: &str) -> bool {
        if stem.is_empty() {
            return true;
        }
        let lower = stem.to_lowercase();
        if DENY.contains(&lower.as_str()) {
            return true;
        }
        lower.starts_with("presentmon")
    }

    /// The name people know a game by, from CapFrameX's list (third_party\CapFrameX), else the exe's own description, else its window
    /// title, else the exe name.
    pub fn name(stem: &str, exe_path: Option<&str>, hwnd: Hwnd) -> String {
        if let Some(n) = names().get(&stem.to_lowercase()) {
            return n.clone();
        }
        if let Some(d) = exe_path.and_then(file_description) {
            let d = d.trim().to_string();
            let low = d.to_lowercase();
            if d.chars().count() > 1 && !d.eq_ignore_ascii_case(stem) && !low.contains("launcher") && !low.contains("bootstrap") {
                return cut(&d);
            }
        }
        let title = Self::title(hwnd);
        if title.chars().count() > 1 {
            return cut(&title);
        }
        stem.to_string()
    }

    // ---------- the window in front ----------
    /// The process behind the window in front, and that window's root: (0, 0) when there is none. A store app's frame belongs to
    /// ApplicationFrameHost; the game is the process of the CoreWindow inside it (OCAT does the same).
    pub fn foreground() -> (i32, Hwnd) {
        unsafe {
            let h = GetForegroundWindow();
            if h.is_null() {
                return (0, 0);
            }
            let mut root = GetAncestor(h, 2); // GA_ROOT
            if root.is_null() {
                root = h;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(root, &mut pid);
            if class_of(root) == "ApplicationFrameWindow" {
                let mut inner = 0u32;
                EnumChildWindows(root, find_core_window, &mut inner as *mut u32 as isize);
                if inner > 0 {
                    pid = inner;
                }
            }
            (pid as i32, root as isize)
        }
    }

    pub fn title(h: Hwnd) -> String {
        if h == 0 {
            return String::new();
        }
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(h as *mut c_void, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n.clamp(0, 256) as usize]).trim().to_string()
    }

    /// A handle we can wait on (SYNCHRONIZE) and ask the path of; 0 when the process is gone or not ours to open.
    pub fn open(pid: i32) -> Handle {
        unsafe { OpenProcess(0x0010_0000 | 0x1000, 0, pid as u32) as isize }
    }
    pub fn path_of(h: Handle) -> Option<String> {
        if h == 0 {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h as *mut c_void, 0, buf.as_mut_ptr(), &mut n) };
        if ok != 0 { Some(String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())])) } else { None }
    }
    pub fn close_handle(h: Handle) {
        if h != 0 {
            unsafe { CloseHandle(h as *mut c_void) };
        }
    }
    /// WaitForSingleObject: 0 = signalled (the process ended), 0x102 = timeout.
    pub fn wait_for(h: Handle, ms: u32) -> u32 {
        unsafe { WaitForSingleObject(h as *mut c_void, ms) }
    }
    /// Exe name without extension for a pid, or "" (the cache keeps the per-second check cheap).
    pub fn stem(pid: i32, cache: &mut HashMap<i32, String>) -> String {
        if let Some(s) = cache.get(&pid) {
            return s.clone();
        }
        let mut s = String::new();
        let h = unsafe { OpenProcess(0x1000, 0, pid as u32) } as isize;
        if h != 0 {
            if let Some(p) = Self::path_of(h) {
                s = Path::new(&p).file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            }
            Self::close_handle(h);
        }
        if cache.len() > 500 {
            cache.clear();
        }
        if !s.is_empty() {
            cache.insert(pid, s.clone());
        }
        s
    }

    // ---------- the screen it is on ----------
    /// The monitor a window is on, in physical pixels (Ohman is per-monitor DPI aware), with its refresh rate (0 when unknown).
    /// None when the monitor cannot be read.
    pub fn monitor(hwnd: Hwnd) -> Option<(Rect, i32)> {
        unsafe {
            let m = MonitorFromWindow(hwnd as *mut c_void, 2); // MONITOR_DEFAULTTONEAREST
            let mut mi: MonitorInfoEx = std::mem::zeroed();
            mi.size = std::mem::size_of::<MonitorInfoEx>() as u32;
            if m.is_null() || GetMonitorInfoW(m, &mut mi) == 0 {
                return None;
            }
            let rc = mi.monitor;
            let mut hz = 0;
            let mut dm: DevMode = std::mem::zeroed();
            dm.size = std::mem::size_of::<DevMode>() as u16;
            if EnumDisplaySettingsW(mi.device.as_ptr(), 0xFFFF_FFFF, &mut dm) != 0 {
                hz = dm.display_frequency as i32; // ENUM_CURRENT_SETTINGS
            }
            Some((rc, hz))
        }
    }

    /// What the game draws into: its client area in physical pixels.
    pub fn client_size(hwnd: Hwnd) -> (i32, i32) {
        if hwnd == 0 {
            return (0, 0);
        }
        let mut r = Rect::default();
        if unsafe { GetClientRect(hwnd as *mut c_void, &mut r) } != 0 {
            (r.right - r.left, r.bottom - r.top)
        } else {
            (0, 0)
        }
    }
}

// ================================================================== the machine ===============================
/// What the share card and the run file say the run was made on. Read once, off the UI thread; never the user or the PC name.
#[derive(Clone, Debug, Default)]
pub struct MachineInfo {
    pub cpu: String,
    pub gpu: String,
    pub gpu_driver: String,
}

static MACHINE: Mutex<MachineInfo> = Mutex::new(MachineInfo { cpu: String::new(), gpu: String::new(), gpu_driver: String::new() });
static MACHINE_READ: AtomicBool = AtomicBool::new(false);

pub struct Machine;

fn tidy(s: &str) -> String {
    // the same replacements in the same order as the C#: "(TM)" goes before "AMD Radeon(TM) " could match
    let mut s = s.replace("(R)", "").replace("(TM)", "").replace("NVIDIA GeForce ", "").replace("AMD Radeon(TM) ", "Radeon ").replace(" Processor", "").replace(" GPU", "");
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    if let Some(at) = s.to_ascii_lowercase().find(" with radeon").filter(|at| *at > 0) {
        s.truncate(at);
    }
    s.trim().to_string()
}

/// NVIDIA's own driver number from the Windows one: 32.0.16.1088 is 610.88.
fn nvidia_driver(v: &str) -> String {
    let digits: Vec<char> = v.chars().filter(|c| *c != '.').collect();
    if digits.len() < 5 {
        return v.to_string();
    }
    let last: Vec<char> = digits[digits.len() - 5..].to_vec();
    let head: String = last[..3].iter().collect();
    let tail: String = last[3..].iter().collect();
    format!("{}.{}", head.trim_start_matches('0'), tail)
}

impl Machine {
    pub fn read() {
        if MACHINE_READ.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut info = MachineInfo::default();
        if let Some(n) = crate::driver::hklm_string(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString") {
            info.cpu = tidy(&n);
        }
        let gpu = (|| -> anyhow::Result<()> {
            let ns = crate::wmi::Namespace::connect(r"root\cimv2")?;
            let rows = ns.query("SELECT Name, PNPDeviceID, DriverVersion FROM Win32_VideoController")?;
            let mut amd: Option<(String, String)> = None;
            let mut other: Option<(String, String)> = None;
            for o in &rows {
                let id = o.string("PNPDeviceID").unwrap_or_default().to_ascii_uppercase();
                let name = o.string("Name").unwrap_or_default().trim().to_string();
                let drv = o.string("DriverVersion").unwrap_or_default();
                if id.contains("VEN_10DE") {
                    info.gpu = tidy(&name);
                    info.gpu_driver = nvidia_driver(&drv);
                    break;
                }
                if id.contains("VEN_1002") {
                    // an APU's own Radeon and a Radeon dGPU: the dGPU (an RX) is the one games run on
                    let better = match &amd {
                        None => true,
                        Some((n, _)) => !n.contains("RX") && name.contains("RX"),
                    };
                    if better {
                        amd = Some((name, drv));
                    }
                } else if other.is_none() && !name.is_empty() && !name.to_ascii_lowercase().contains("microsoft") {
                    other = Some((name, drv));
                }
            }
            let pick = amd.or(other);
            if info.gpu.is_empty() {
                if let Some((n, d)) = pick {
                    info.gpu = tidy(&n);
                    info.gpu_driver = d;
                }
            }
            Ok(())
        })();
        if let Err(e) = gpu {
            log::write(&format!("machine: {e}"));
        }
        *MACHINE.lock().unwrap_or_else(|e| e.into_inner()) = info;
    }

    pub fn get() -> MachineInfo {
        MACHINE.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

// ================================================================== sound =====================================
/// Two short tones, made here rather than shipped: one when measuring starts, one when it is done. The pill cannot be seen over a game
/// in exclusive fullscreen; a sound can. Played as the app's own audio, not as a system sound, so the sound scheme cannot mute it.
pub struct Cues;

static START_WAV: OnceLock<Vec<u8>> = OnceLock::new();
static DONE_WAV: OnceLock<Vec<u8>> = OnceLock::new();

impl Cues {
    pub fn start() {
        play(&START_WAV, &[660.0, 880.0]);
    }
    pub fn done() {
        play(&DONE_WAV, &[523.25, 659.25, 783.99]);
    }
}

fn play(cell: &'static OnceLock<Vec<u8>>, notes: &[f64]) {
    // the buffer lives in the static for good: an asynchronous PlaySound from memory reads it after this call returns
    let wav = cell.get_or_init(|| wav(notes));
    let ok = unsafe { PlaySoundW(wav.as_ptr(), std::ptr::null_mut(), 0x0004 | 0x0001 | 0x0002) }; // SND_MEMORY | SND_ASYNC | SND_NODEFAULT
    if ok == 0 {
        log::write("cue: PlaySound failed");
    }
}

fn wav(notes: &[f64]) -> Vec<u8> {
    const RATE: i32 = 22050;
    let per = (RATE * 110 / 1000) as usize;
    let gap = (RATE * 25 / 1000) as usize;
    let n = notes.len() * (per + gap);
    let mut w: Vec<u8> = Vec::with_capacity(44 + n * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((36 + n * 2) as i32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16i32.to_le_bytes());
    w.extend_from_slice(&1i16.to_le_bytes()); // PCM
    w.extend_from_slice(&1i16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2i16.to_le_bytes());
    w.extend_from_slice(&16i16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&((n * 2) as i32).to_le_bytes());
    for f in notes {
        for i in 0..per {
            let t = i as f64 / RATE as f64;
            let env = (i as f64 / (RATE as f64 * 0.006)).min(1.0) * (-t * 14.0).exp();
            let v = ((2.0 * std::f64::consts::PI * f * t).sin() * env * 0.32 * i16::MAX as f64) as i16;
            w.extend_from_slice(&v.to_le_bytes());
        }
        for _ in 0..gap {
            w.extend_from_slice(&0i16.to_le_bytes());
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_list() {
        assert!(Games::denied("chrome"));
        assert!(Games::denied("Chrome"));
        assert!(Games::denied("PresentMon-2.6.0-x64"));
        assert!(Games::denied(""));
        assert!(!Games::denied("Cyberpunk2077"));
    }

    #[test]
    fn nvidia_numbers() {
        assert_eq!(nvidia_driver("32.0.16.1088"), "610.88");
        assert_eq!(nvidia_driver("1.2"), "1.2");
    }

    #[test]
    fn tidy_names() {
        assert_eq!(tidy("NVIDIA GeForce RTX 3050 6GB Laptop GPU"), "RTX 3050 6GB Laptop");
        assert_eq!(tidy("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics"), "AMD Ryzen 7 7840HS w/ Radeon 780M Graphics");
        assert_eq!(tidy("AMD Ryzen 7 7840HS with Radeon 780M Graphics"), "AMD Ryzen 7 7840HS");
    }

    #[test]
    fn wav_size() {
        // 2 notes: header 44 bytes + 2 * (2425 + 551) samples * 2 bytes
        assert_eq!(wav(&[660.0, 880.0]).len(), 44 + 2 * (2425 + 551) * 2);
    }
}
