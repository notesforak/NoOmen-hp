// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Driver.cs. PART 1: PawnIoModule (open the driver, load a module, run functions), the PawnIo facts (installed version,
// install folder, service state) and the three embedded signed modules.
// Ohman: the kernel driver is PawnIO (https://pawnio.eu) and not ours. It executes nothing but signed modules, small Pawn scripts
// with an allow-list each, so what a caller can touch is decided by the module's author, not by the caller.
// This file knows nothing about HP. Ec.cs (ec.rs) and Cpu.cs (cpu.rs) are the two users.
//
// Wire protocol (LibreHardwareMonitor PawnIo.cs / PawnIOLib.h): device \Device\PawnIO, one handle per loaded module,
// IOCTL_PIO_LOAD_BINARY takes the module bytes, IOCTL_PIO_EXECUTE_FN takes a 32-byte function name followed by 64-bit cells in
// and answers with 64-bit cells out. Nothing else.
// Win32 is declared by hand (no extra windows-crate features), like gpu.rs / power.rs.

use crate::log;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

// ---------- Win32 by hand ----------
#[repr(C)]
struct ServiceStatus {
    service_type: u32,
    state: u32,
    accepted: u32,
    exit_code: u32,
    specific_exit_code: u32,
    check_point: u32,
    wait_hint: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut c_void, disposition: u32, flags: u32, template: *mut c_void) -> *mut c_void;
    fn DeviceIoControl(h: *mut c_void, code: u32, in_buf: *const c_void, in_len: u32, out_buf: *mut c_void, out_len: u32, returned: *mut u32, overlapped: *mut c_void) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn FormatMessageW(flags: u32, source: *const c_void, id: u32, lang: u32, buf: *mut u16, size: u32, args: *mut c_void) -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key: isize, sub: *const u16, options: u32, sam: u32, out: *mut isize) -> i32;
    fn RegQueryValueExW(key: isize, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegCloseKey(key: isize) -> i32;
    fn OpenSCManagerW(machine: *const u16, db: *const u16, access: u32) -> *mut c_void;
    fn OpenServiceW(scm: *mut c_void, name: *const u16, access: u32) -> *mut c_void;
    fn QueryServiceStatus(svc: *mut c_void, status: *mut ServiceStatus) -> i32;
    fn CloseServiceHandle(h: *mut c_void) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// C# `new Win32Exception(code).Message + " [" + code + "]"`.
pub fn win32(code: u32) -> String {
    let mut buf = [0u16; 512];
    // FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS
    let n = unsafe { FormatMessageW(0x1000 | 0x200, std::ptr::null(), code, 0, buf.as_mut_ptr(), buf.len() as u32, std::ptr::null_mut()) };
    let text = if n > 0 { String::from_utf16_lossy(&buf[..n as usize]).trim().to_string() } else { "Unknown error".to_string() };
    format!("{text} [{code}]")
}

// ---------- one loaded module ----------
const DEVICE_TYPE: u32 = 41394u32 << 16;
const IOCTL_LOAD: u32 = DEVICE_TYPE | (0x821u32 << 2);
const IOCTL_EXECUTE: u32 = DEVICE_TYPE | (0x841u32 << 2);
const NAME_LENGTH: usize = 32;

/// Why a module could not be opened. `device_absent` says which step failed: the device itself, or this module.
#[derive(Clone, Debug)]
pub struct OpenError {
    pub why: String,
    pub device_absent: bool,
}

/// One loaded module: a handle on the driver with a script in it. Thread-safe per call.
pub struct PawnIoModule {
    handle: *mut c_void,
    sync: Mutex<()>,
    pub name: String,
}

// The handle is only used under `sync` and closed once in Drop.
unsafe impl Send for PawnIoModule {}
unsafe impl Sync for PawnIoModule {}

impl PawnIoModule {
    /// Open the driver and load one module into it. Err with the reason when either step fails: the driver is not there, refuses us,
    /// or rejects the module (an unsigned one, or one for the wrong CPU vendor - main() in each module checks and answers
    /// STATUS_NOT_SUPPORTED).
    pub fn load(name: &str, blob: &[u8]) -> Result<PawnIoModule, OpenError> {
        let dev = wide(r"\\?\GLOBALROOT\Device\PawnIO");
        // GENERIC_READ|GENERIC_WRITE, share read|write, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL
        let h = unsafe { CreateFileW(dev.as_ptr(), 0xC000_0000, 3, std::ptr::null_mut(), 3, 0x80, std::ptr::null_mut()) };
        if h.is_null() || h as isize == -1 {
            return Err(OpenError { why: format!("cannot open the PawnIO device ({})", win32(last_error())), device_absent: true });
        }
        let mut ret = 0u32;
        let ok = unsafe { DeviceIoControl(h, IOCTL_LOAD, blob.as_ptr() as *const c_void, blob.len() as u32, std::ptr::null_mut(), 0, &mut ret, std::ptr::null_mut()) };
        if ok == 0 {
            let why = format!("the driver rejected the {name} module ({})", win32(last_error()));
            unsafe { CloseHandle(h) };
            return Err(OpenError { why, device_absent: false });
        }
        Ok(PawnIoModule { handle: h, sync: Mutex::new(()), name: name.to_string() })
    }

    /// Run one function. Ok(cells returned) on success, otherwise Err(the Win32 error the driver mapped the module's NTSTATUS to;
    /// 5 = access denied: the module's allow-list said no).
    pub fn execute(&self, func: &str, input: &[u64], output: &mut [u64]) -> Result<usize, u32> {
        let mut in_buf = vec![0u8; NAME_LENGTH + input.len() * 8];
        let fb = func.as_bytes();
        let n = fb.len().min(NAME_LENGTH - 1);
        in_buf[..n].copy_from_slice(&fb[..n]);
        for (i, v) in input.iter().enumerate() {
            in_buf[NAME_LENGTH + i * 8..NAME_LENGTH + i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        let mut out_buf = vec![0u8; output.len() * 8];
        let mut ret = 0u32;
        let ok = {
            let _g = self.sync.lock().unwrap_or_else(|e| e.into_inner());
            unsafe {
                DeviceIoControl(
                    self.handle,
                    IOCTL_EXECUTE,
                    in_buf.as_ptr() as *const c_void,
                    in_buf.len() as u32,
                    if out_buf.is_empty() { std::ptr::null_mut() } else { out_buf.as_mut_ptr() as *mut c_void },
                    out_buf.len() as u32,
                    &mut ret,
                    std::ptr::null_mut(),
                )
            }
        };
        if ok == 0 {
            return Err(last_error());
        }
        let cells = (ret / 8) as usize;
        for i in 0..cells.min(output.len()) {
            let mut b = [0u8; 8];
            b.copy_from_slice(&out_buf[i * 8..i * 8 + 8]);
            output[i] = u64::from_le_bytes(b);
        }
        Ok(cells)
    }

    /// Execute, for callers that only need yes or no.
    pub fn call(&self, func: &str, input: &[u64], output: &mut [u64]) -> bool {
        self.execute(func, input, output).is_ok()
    }
}

impl Drop for PawnIoModule {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.handle) };
    }
}

// ---------- the driver on this machine ----------
/// Four-part version, compared left to right.
pub type Version = (u32, u32, u32, u32);

pub const SETUP_REPO: &str = "namazso/PawnIO.Setup";
pub const SETUP_ASSET: &str = "PawnIO_setup.exe";
pub const HOME_URL: &str = "https://pawnio.eu";
/// Where its code is. The row links to it, so looking it up is not a web search.
pub const SOURCE_URL: &str = "https://github.com/namazso/PawnIO";
/// The name on the installer's Authenticode certificate. The chain is verified by Windows; this says whose chain it has to be, so a
/// valid signature by somebody else is still not the installer.
pub const SIGNER: &str = "namazso.eu";
/// First version whose silent mode returns DOS codes and upgrades in place. Older ones answered with NTSTATUS values, which makes
/// "did it work" a guess; anything older is offered an update.
pub const MIN_VERSION: Version = (2, 2, 0, 0);
const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";

fn parse_version(s: &str) -> Option<Version> {
    let parts: Vec<&str> = s.trim().split('.').collect();
    if parts.len() < 2 || parts.len() > 4 {
        return None;
    }
    let mut v = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        v[i] = p.trim().parse().ok()?;
    }
    Some((v[0], v[1], v[2], v[3]))
}

/// A string value of the PawnIO uninstall key (64-bit registry view), trimmed; None when missing or empty.
fn reg(value: &str) -> Option<String> {
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    // KEY_READ | KEY_WOW64_64KEY
    const SAM: u32 = 0x20019 | 0x100;
    let key = wide(UNINSTALL_KEY);
    let name = wide(value);
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKLM, key.as_ptr(), 0, SAM, &mut hk) != 0 {
            return None;
        }
        let mut kind = 0u32;
        let mut len = 0u32;
        let mut out = None;
        if RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len) == 0 && (kind == 1 || kind == 2) && len >= 2 {
            let mut buf = vec![0u16; (len as usize) / 2 + 1];
            let mut len2 = (buf.len() * 2) as u32;
            if RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr() as *mut u8, &mut len2) == 0 {
                let chars = (len2 as usize) / 2;
                let s = String::from_utf16_lossy(&buf[..chars.min(buf.len())]);
                let s = s.trim_end_matches('\0').trim().to_string();
                if !s.is_empty() {
                    out = Some(s);
                }
            }
        }
        RegCloseKey(hk);
        out
    }
}

/// Installed version, or None. The installer writes the ordinary uninstall key, and only that.
pub fn installed_version() -> Option<Version> {
    reg("DisplayVersion").and_then(|v| parse_version(&v))
}

pub fn install_location() -> Option<String> {
    reg("InstallLocation")
}

/// Where the driver's own files are. The installer writes InstallLocation, but a removal takes that key away before the files, so a
/// half-finished one has to be finishable: the installer offers no choice of folder and its own documentation names the default,
/// which is a safe second place to look.
pub fn install_folder() -> Option<PathBuf> {
    let dir = install_location();
    if let Some(d) = &dir {
        if !d.is_empty() && PathBuf::from(d).is_dir() {
            return Some(PathBuf::from(d));
        }
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    let def = PathBuf::from(pf).join("PawnIO");
    if def.is_dir() { Some(def) } else { dir.map(PathBuf::from) }
}

pub fn installed() -> bool {
    installed_version().is_some()
}

pub fn outdated() -> bool {
    installed_version().is_some_and(|v| v < MIN_VERSION)
}

/// "running", "stopped", "not registered" - the service control manager's word on the driver. A registered but stopped driver is what
/// a fresh install looks like until the reboot it asked for.
pub fn service_state() -> String {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), 0x0001 /* SC_MANAGER_CONNECT */);
        if scm.is_null() {
            return "service manager unavailable".to_string();
        }
        let name = wide("PawnIO");
        let svc = OpenServiceW(scm, name.as_ptr(), 0x0004 /* SERVICE_QUERY_STATUS */);
        let out = if svc.is_null() {
            let e = last_error();
            if e == 1060 { "not registered".to_string() } else { format!("cannot query ({})", win32(e)) }
        } else {
            let mut st = ServiceStatus { service_type: 0, state: 0, accepted: 0, exit_code: 0, specific_exit_code: 0, check_point: 0, wait_hint: 0 };
            let r = if QueryServiceStatus(svc, &mut st) == 0 {
                "cannot query".to_string()
            } else {
                match st.state {
                    4 => "running".to_string(),
                    1 => "stopped".to_string(),
                    2 | 3 => "starting".to_string(),
                    s => format!("state {s}"),
                }
            };
            CloseServiceHandle(svc);
            r
        };
        CloseServiceHandle(scm);
        out
    }
}

// ---------- the modules we carry ----------
// Signed modules from third_party\PawnIO.Modules (LGPL-2.1, see COPYING there). COPY_ASSETS.bat puts the folder next to Cargo.toml.
static MOD_LPC_ACPI_EC: &[u8] = include_bytes!("../third_party/PawnIO.Modules/LpcACPIEC.bin");
static MOD_INTEL_MSR: &[u8] = include_bytes!("../third_party/PawnIO.Modules/IntelMSR.bin");
static MOD_AMD_FAMILY17: &[u8] = include_bytes!("../third_party/PawnIO.Modules/AMDFamily17.bin");

/// A signed module by name ("LpcACPIEC", "IntelMSR", "AMDFamily17").
pub fn module(name: &str) -> Result<&'static [u8], String> {
    match name {
        "LpcACPIEC" => Ok(MOD_LPC_ACPI_EC),
        "IntelMSR" => Ok(MOD_INTEL_MSR),
        "AMDFamily17" => Ok(MOD_AMD_FAMILY17),
        _ => Err(format!("embedded module {name} missing")),
    }
}

/// Open the driver with one of our modules in it. Err, with the reason, when it cannot be done. `device_absent`: the driver itself
/// could not be opened, as opposed to this one module being refused. The two mean different things to a caller with a second module
/// to try.
pub fn open(module_name: &str) -> Result<PawnIoModule, OpenError> {
    if !installed() {
        return Err(OpenError { why: "not installed".to_string(), device_absent: true });
    }
    match module(module_name) {
        Ok(blob) => PawnIoModule::load(module_name, blob),
        Err(e) => Err(OpenError { why: e, device_absent: false }),
    }
}

// ---------- any HKLM value (used by cpu.rs for the vendor and the nominal clock) ----------
/// Raw value of an HKEY_LOCAL_MACHINE registry value, 64-bit view: (type, bytes). None when the key or value is missing.
pub fn hklm_value(subkey: &str, value: &str) -> Option<(u32, Vec<u8>)> {
    const HKLM: isize = 0x8000_0002u32 as i32 as isize;
    const SAM: u32 = 0x20019 | 0x100; // KEY_READ | KEY_WOW64_64KEY
    let key = wide(subkey);
    let name = wide(value);
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKLM, key.as_ptr(), 0, SAM, &mut hk) != 0 {
            return None;
        }
        let mut kind = 0u32;
        let mut len = 0u32;
        let mut out = None;
        if RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len) == 0 && len > 0 {
            let mut buf = vec![0u8; len as usize + 2];
            let mut len2 = buf.len() as u32;
            if RegQueryValueExW(hk, name.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr(), &mut len2) == 0 {
                buf.truncate(len2 as usize);
                out = Some((kind, buf));
            }
        }
        RegCloseKey(hk);
        out
    }
}

/// A REG_SZ value, trimmed.
pub fn hklm_string(subkey: &str, value: &str) -> Option<String> {
    let (kind, bytes) = hklm_value(subkey, value)?;
    if kind != 1 && kind != 2 {
        return None;
    }
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units).trim_end_matches('\0').trim().to_string())
}

/// A REG_DWORD value.
pub fn hklm_dword(subkey: &str, value: &str) -> Option<u32> {
    let (kind, bytes) = hklm_value(subkey, value)?;
    if kind != 4 || bytes.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

// ---------- installing ----------
/// What `install` came back with. The installer speaks in DOS error codes since 2.2.0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverInstallResult {
    Installed,
    RestartNeeded,
    Failed(String),
}

/// Where the installer is downloaded to. A name nothing can predict, because the folder Ohman runs from is usually the one it was
/// downloaded to and is therefore writable by the user: a fixed name there can be waited for.
fn new_setup_path() -> PathBuf {
    crate::meta::exe_dir().join(format!("{}.{}.setup.exe", crate::meta::FILE_STEM, unique_id()))
}

/// C# `Guid.NewGuid().ToString("N")` stand-in: clock, process id and a counter, as hex. Unpredictable enough for a file name.
fn unique_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}{:08x}{:04x}", t, std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

fn say(progress: &dyn Fn(&str), s: &str) {
    log::write(&format!("PawnIO: {s}"));
    progress(s);
}

fn fail(why: String) -> DriverInstallResult {
    log::write(&format!("PawnIO install failed: {why}"));
    DriverInstallResult::Failed(why)
}

/// Fetch the signed installer from its author's releases, check the signature, run it silently. The caller is elevated
/// (manifest), and CreateProcess hands that token down, so there is no second UAC prompt. `progress` gets one short line per step
/// for the row in Settings.
pub fn install(progress: &dyn Fn(&str)) -> DriverInstallResult {
    let setup = new_setup_path();
    let result = install_inner(progress, &setup);
    let _ = std::fs::remove_file(&setup);
    match result {
        Ok(r) => r,
        Err(e) => fail(e),
    }
}

fn install_inner(progress: &dyn Fn(&str), setup: &std::path::Path) -> Result<DriverInstallResult, String> {
    use std::os::windows::fs::OpenOptionsExt;
    let setup_s = setup.to_string_lossy().to_string();
    say(progress, "Finding the installer...");
    let r = crate::net::latest_of(SETUP_REPO, SETUP_ASSET).filter(|r| !r.asset_url.is_empty());
    let Some(r) = r else { return Err(format!("could not find {SETUP_ASSET} on {SETUP_REPO}")) };
    let what = if r.size > 0 { format!("{:.1} MB", r.size as f64 / 1024.0 / 1024.0) } else { "the installer".to_string() };
    say(progress, &format!("Downloading {what}..."));
    crate::net::download(&r.asset_url, &setup_s, r.size)?;
    // Checked and launched through one handle. Checking a path and then running that path are two different files if anything is
    // watching for the gap, and this one runs with Ohman's token. Share mode read (1) still lets Windows map the image to execute it.
    let _held = std::fs::OpenOptions::new().read(true).share_mode(1).open(setup).map_err(|e| e.to_string())?;
    say(progress, "Checking the signature...");
    let (ok, signer) = signed(&setup_s, SIGNER);
    if !ok {
        return Err(format!("the installer's signature is not {SIGNER}{}", signer.map(|s| format!(" (it is {s})")).unwrap_or_default()));
    }
    // 2.2.0 upgrades 2.1.0 in place; anything older has to go first, which is what the other apps that bundle this installer do
    // unconditionally.
    if let Some(have) = installed_version() {
        if have < (2, 1, 0, 0) {
            say(progress, &format!("Removing PawnIO {}.{}.{}...", have.0, have.1, have.2));
            run(&setup_s, &["-uninstall", "-silent"])?;
        }
    }
    say(progress, "Installing...");
    let rc = run(&setup_s, &["-install", "-silent"])?;
    log::write(&format!("PawnIO installer exit code {rc}"));
    match rc {
        // 183 = ERROR_ALREADY_EXISTS
        0 | 183 => {
            if installed() {
                Ok(DriverInstallResult::Installed)
            } else {
                Err(format!("the installer returned {rc} but left no installation behind"))
            }
        }
        // ERROR_SUCCESS_REBOOT_REQUIRED, ERROR_SERVICE_MARKED_FOR_DELETE
        3010 | 1072 => Ok(DriverInstallResult::RestartNeeded),
        _ => Err(format!("the installer returned {}", win32(rc as u32))),
    }
}

/// Remove the driver with its own installer, which lives in the install folder as uninstall.exe (the setup binary behaves as the
/// uninstaller under that name).
pub fn uninstall() -> Result<(), String> {
    let mut copy: Option<PathBuf> = None;
    let result = uninstall_inner(&mut copy);
    if let Some(c) = copy {
        let _ = std::fs::remove_dir_all(c);
    }
    if let Err(e) = &result {
        log::write(&format!("PawnIO uninstall failed: {e}"));
    }
    result
}

fn uninstall_inner(copy: &mut Option<PathBuf>) -> Result<(), String> {
    let dir = install_folder();
    let mut exe: Option<PathBuf> = None;
    if let Some(d) = &dir {
        for cand in [d.join("uninstall.exe"), d.join(SETUP_ASSET)] {
            if cand.is_file() {
                exe = Some(cand);
                break;
            }
        }
    }
    let Some(exe) = exe else {
        if !installed() {
            return Ok(()); // nothing registered and nothing to run: already gone
        }
        return Err(format!("no uninstaller in {}", dir.map(|d| d.to_string_lossy().to_string()).unwrap_or_else(|| "(unknown folder)".to_string())));
    };
    // From a copy, under the same name: Windows will not let a program delete the image it is running from. That and the working
    // directory (see `run`) is why the first removal in the C# left the folder behind with a sharing violation.
    let tmp = std::env::temp_dir().join(format!("{}-pawnio-{}", crate::meta::APP_NAME, unique_id()));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    *copy = Some(tmp.clone());
    let runner = tmp.join("uninstall.exe");
    std::fs::copy(&exe, &runner).map_err(|e| e.to_string())?;
    let rc = run(&runner.to_string_lossy(), &["-uninstall", "-silent"])?;
    log::write(&format!("PawnIO uninstaller exit code {rc} - service {}", service_state()));
    // The exit code is what the uninstaller thinks happened; the registry is what happened. An unrecognised code from a driver that is
    // plainly gone is not a failure worth reporting.
    if !installed() {
        return Ok(());
    }
    Err(if rc == 0 { "the driver is still registered".to_string() } else { format!("the uninstaller returned {}", win32(rc as u32)) })
}

/// Run an installer hidden and wait up to three minutes for its exit code. Never in the folder being installed into or removed: a
/// directory that is a running process's working directory cannot be deleted.
fn run(exe: &str, args: &[&str]) -> Result<i32, String> {
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new(exe)
        .args(args)
        .current_dir(std::env::temp_dir())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st.code().unwrap_or(-1)),
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if start.elapsed() > std::time::Duration::from_secs(180) {
            let _ = child.kill();
            return Err("the installer did not finish in three minutes".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

// ---------- the signature ----------
/// Is this file signed with a certificate Windows trusts, and is it the author's? Both, or nothing is run. A tampered download
/// fails the first; a valid signature by anyone else fails the second. Revocation is not fetched: this runs on laptops with no
/// guarantee of a network, and a revoked certificate of this author is not the threat the check exists for. Also used for
/// PresentMon (must be Intel's). Returns (ok, the signer's name when there is one).
/// PORT-NOTE: C# called WinVerifyTrust and read the certificate by hand. Here Windows PowerShell's Get-AuthenticodeSignature does the
/// same chain check (Status must be Valid) and hands over the signer's simple name, with no certificate FFI to get wrong.
pub fn signed(path: &str, expected: &str) -> (bool, Option<String>) {
    use std::os::windows::process::CommandExt;
    let quoted = path.replace('\'', "''");
    let script = format!(
        "$s = Get-AuthenticodeSignature -LiteralPath '{quoted}'; if ($s.Status -ne 'Valid') {{ 'BAD:' + $s.Status }} else {{ $s.SignerCertificate.GetNameInfo('SimpleName', $false) }}"
    );
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let out = std::process::Command::new(crate::net::system32_tool(r"WindowsPowerShell\v1.0\powershell.exe", "powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script.as_str()])
        .creation_flags(0x0800_0000)
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            log::write(&format!("{name} signature: {e}"));
            return (false, None);
        }
    };
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if let Some(status) = text.strip_prefix("BAD:") {
        log::write(&format!("{name} signature: {status}"));
        return (false, None);
    }
    if text.is_empty() {
        log::write(&format!("{name} signature: no signer found"));
        return (false, None);
    }
    let ok = text.eq_ignore_ascii_case(expected);
    (ok, Some(text))
}

// PORT-DONE: Driver.cs fully ported. The engine side (Engine.InitDriver, DriverNudge, InstallDriver) is engine/driver.rs.
