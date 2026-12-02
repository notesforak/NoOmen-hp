//! Live PC readings for the "Laptop control" page.
//!
//! Everything here is read only while the dashboard page is open (the tray
//! never calls it), and nothing is saved. A reading the laptop does not report
//! stays `None` and the page shows "—", never an invented number.
//!
//! * GPU:        `nvidia-smi` (NVIDIA only)
//! * RAM, CPU:   Windows memory and CPU time counters
//! * Disks:      free space of every drive letter
//! * Programs:   `tasklist` (memory per program)
//! * Power mode: the Windows power-mode slider (best efficiency / balanced / best performance)
//! * Clean RAM:  asks Windows to trim the working set of programs (on click only)
//!
//! No firmware writes, no fan or power-limit control, no drivers.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerMode {
    Efficiency,
    Balanced,
    Performance,
}

impl PowerMode {
    pub fn label(self) -> &'static str {
        match self {
            PowerMode::Efficiency => "Best efficiency",
            PowerMode::Balanced => "Balanced",
            PowerMode::Performance => "Best performance",
        }
    }

    /// The next mode in the order efficiency, balanced, performance, efficiency.
    pub fn next(self) -> Self {
        match self {
            PowerMode::Efficiency => PowerMode::Balanced,
            PowerMode::Balanced => PowerMode::Performance,
            PowerMode::Performance => PowerMode::Efficiency,
        }
    }

    fn guid(self) -> u128 {
        match self {
            PowerMode::Efficiency => 0x961CC777_2547_4F9D_8174_7D86181B8A7A,
            PowerMode::Balanced => 0,
            PowerMode::Performance => 0xDED574B5_45A0_4F42_8737_46345C09C238,
        }
    }

    fn from_guid(guid: u128) -> Option<Self> {
        [
            PowerMode::Efficiency,
            PowerMode::Balanced,
            PowerMode::Performance,
        ]
        .into_iter()
        .find(|mode| mode.guid() == guid)
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Gpu {
    pub name: String,
    pub temp: Option<f32>,
    pub load: Option<f32>,
    pub power: Option<f32>,
    pub power_limit: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub vram_total_mb: Option<f32>,
    pub clock_core: Option<f32>,
    pub clock_mem: Option<f32>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Disk {
    pub letter: char,
    pub total_gb: f32,
    pub free_gb: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Proc {
    pub name: String,
    pub mb: u64,
    pub count: u32,
}

/// One program's share of the whole CPU (like Task Manager's CPU column).
#[derive(Clone, PartialEq, Debug)]
pub struct CpuProc {
    pub name: String,
    /// Percent of the whole CPU (all threads together), 0 to 100.
    pub pct: f32,
    pub count: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Display {
    pub current: u32,
    pub rates: Vec<u32>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Reading {
    pub ram_total_mb: u64,
    pub ram_free_mb: u64,
    pub cpu_load: Option<f32>,
    pub threads: usize,
    /// Current CPU clock in MHz, as Windows reports it.
    pub cpu_mhz: Option<u32>,
    pub gpu: Option<Gpu>,
    pub disks: Vec<Disk>,
    pub procs: Vec<Proc>,
    /// Busiest programs right now, by CPU use.
    pub cpu_procs: Vec<CpuProc>,
    pub mode: Option<PowerMode>,
    pub display: Option<Display>,
    /// Bytes received and sent by all adapters since boot (speed = change over time).
    pub net_bytes: Option<(u64, u64)>,
}

/// Names of the laptop, CPU and GPU (shown at the bottom of the side panel). Read once.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Names {
    pub laptop: String,
    pub cpu: String,
    pub gpu: String,
}

// ------------------------------------------------------------------ helpers

fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // no console window
    }
    command
}

/// One line of `nvidia-smi --format=csv,noheader,nounits`. "[N/A]" becomes None.
pub fn parse_gpu(text: &str) -> Option<Gpu> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    if fields.len() < 9 {
        return None;
    }
    let num = |i: usize| fields[i].parse::<f32>().ok();
    Some(Gpu {
        name: fields[0]
            .trim_start_matches("NVIDIA ")
            .trim_start_matches("GeForce ")
            .to_string(),
        temp: num(1),
        load: num(2),
        power: num(3),
        // Some laptops answer "[N/A]" for the plain limit; the enforced limit (10th field) is the fallback.
        power_limit: num(4).or_else(|| fields.get(9).and_then(|f| f.parse::<f32>().ok())),
        vram_used_mb: num(5),
        vram_total_mb: num(6),
        clock_core: num(7),
        clock_mem: num(8),
    })
}

/// Lines of `tasklist /fo csv /nh`: (process id, file name, memory in KB).
pub fn parse_tasklist(text: &str) -> Vec<(u32, String, u64)> {
    let mut list = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('"') {
            continue;
        }
        let fields: Vec<&str> = line.trim_matches('"').split("\",\"").collect();
        if fields.len() < 5 {
            continue;
        }
        let Ok(pid) = fields[1].trim().parse::<u32>() else {
            continue;
        };
        let digits: String = fields[fields.len() - 1]
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        let kb = digits.parse::<u64>().unwrap_or(0);
        list.push((pid, fields[0].to_string(), kb));
    }
    list
}

/// Programs with the same file name are added together; biggest first.
pub fn top_programs(list: &[(u32, String, u64)], count: usize) -> Vec<Proc> {
    let mut map: BTreeMap<String, (u64, u32)> = BTreeMap::new();
    for (_, name, kb) in list {
        let lower = name.to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower).to_string();
        if stem == "system idle process" {
            continue;
        }
        let entry = map.entry(stem).or_insert((0, 0));
        entry.0 += *kb;
        entry.1 += 1;
    }
    let mut out: Vec<Proc> = map
        .into_iter()
        .map(|(name, (kb, count))| Proc {
            name: crate::screen::pretty_name(&name),
            mb: kb / 1024,
            count,
        })
        .collect();
    out.sort_by(|a, b| b.mb.cmp(&a.mb).then_with(|| a.name.cmp(&b.name)));
    out.truncate(count);
    out
}

/// Share of the whole CPU used by each program between two samples.
/// `before` and `after` hold CPU time (100 ns ticks) per process id, and
/// `total_delta` is the CPU time of all threads together over the same moment
/// (so 100% = every thread fully busy, like Task Manager). Same-named programs
/// are added together; busiest first; those under 0.05% are left out.
pub fn top_cpu(
    names: &[(u32, String, u64)],
    before: &std::collections::HashMap<u32, u64>,
    after: &std::collections::HashMap<u32, u64>,
    total_delta: u64,
    count: usize,
) -> Vec<CpuProc> {
    if total_delta == 0 {
        return Vec::new();
    }
    let mut map: BTreeMap<String, (f32, u32)> = BTreeMap::new();
    for (pid, name, _) in names {
        let (Some(a), Some(b)) = (before.get(pid), after.get(pid)) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let stem = lower.strip_suffix(".exe").unwrap_or(&lower).to_string();
        if stem == "system idle process" {
            continue;
        }
        let pct = b.saturating_sub(*a) as f32 / total_delta as f32 * 100.0;
        let entry = map.entry(stem).or_insert((0.0, 0));
        entry.0 += pct;
        entry.1 += 1;
    }
    let mut out: Vec<CpuProc> = map
        .into_iter()
        .filter(|(_, (pct, _))| *pct >= 0.05)
        .map(|(name, (pct, count))| CpuProc {
            name: crate::screen::pretty_name(&name),
            pct: pct.clamp(0.0, 100.0),
            count,
        })
        .collect();
    out.sort_by(|a, b| {
        b.pct
            .partial_cmp(&a.pct)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.name.cmp(&b.name))
    });
    out.truncate(count);
    out
}

/// `netstat -e`: the first line that ends in two numbers is "Bytes received, sent".
/// Works in any Windows language because only the numbers are used.
pub fn parse_netstat(text: &str) -> Option<(u64, u64)> {
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let last = parts[parts.len() - 1].parse::<u64>();
        let before = parts[parts.len() - 2].parse::<u64>();
        if let (Ok(received), Ok(sent)) = (before, last) {
            return Some((received, sent));
        }
    }
    None
}

fn read_net() -> Option<(u64, u64)> {
    let output = quiet("netstat").arg("-e").output().ok()?;
    parse_netstat(&String::from_utf8_lossy(&output.stdout))
}

/// Output of the CPU clock query: one number per line (one per processor socket).
pub fn parse_mhz(text: &str) -> Option<u32> {
    text.lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .filter(|mhz| *mhz > 0)
        .max()
}

/// Shortens a CPU name: no (R)/(TM), no clock, no "CPU" / "Processor" filler.
fn tidy_cpu(name: &str) -> String {
    let mut text = name.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    if let Some(at) = text.find(" @ ") {
        text.truncate(at);
    }
    for filler in [" with Radeon Graphics", " CPU", " Processor"] {
        text = text.replace(filler, "");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Output of the name query: line 1 "Maker|Model", line 2 the CPU, then one line per video adapter.
pub fn parse_names(text: &str) -> Names {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let laptop = lines
        .first()
        .map(|line| {
            let (maker, model) = line.split_once('|').unwrap_or(("", line));
            let (maker, model) = (maker.trim(), model.trim());
            if maker.is_empty()
                || model
                    .to_ascii_lowercase()
                    .contains(&maker.to_ascii_lowercase())
            {
                model.to_string()
            } else {
                format!("{maker} {model}")
            }
        })
        .unwrap_or_default();
    let cpu = lines.get(1).map(|line| tidy_cpu(line)).unwrap_or_default();
    // The dedicated card first (NVIDIA / Radeon RX), otherwise the first adapter.
    let gpu = lines
        .iter()
        .skip(2)
        .copied()
        .find(|line| {
            let upper = line.to_ascii_uppercase();
            ["NVIDIA", "GEFORCE", "RTX", "RADEON RX"]
                .iter()
                .any(|key| upper.contains(key))
        })
        .or_else(|| lines.get(2).copied())
        .map(|line| {
            line.trim_start_matches("NVIDIA ")
                .trim_start_matches("GeForce ")
                .to_string()
        })
        .unwrap_or_default();
    Names { laptop, cpu, gpu }
}

/// Reads the laptop, CPU and GPU names once (one short PowerShell call). Call it from a background thread.
pub fn read_names() -> Names {
    let script = "$c = Get-CimInstance Win32_ComputerSystem; Write-Output ($c.Manufacturer + '|' + $c.Model); (Get-CimInstance Win32_Processor | Select-Object -First 1).Name; (Get-CimInstance Win32_VideoController).Name";
    quiet("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map(|output| parse_names(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

fn read_cpu_mhz() -> Option<u32> {
    let output = quiet("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_Processor).CurrentClockSpeed",
        ])
        .output()
        .ok()?;
    parse_mhz(&String::from_utf8_lossy(&output.stdout))
}

/// Deletes files in `dir` that were not changed since `cutoff`. Files in use
/// cannot be deleted by Windows and are skipped. Folders and links are left alone.
/// Returns the bytes freed.
fn sweep(dir: &Path, cutoff: SystemTime) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            freed += sweep(&path, cutoff);
        } else if meta.modified().is_ok_and(|time| time < cutoff)
            && std::fs::remove_file(&path).is_ok()
        {
            freed += meta.len();
        }
    }
    freed
}

fn tasklist() -> Vec<(u32, String, u64)> {
    quiet("tasklist")
        .args(["/fo", "csv", "/nh"])
        .output()
        .map(|output| parse_tasklist(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

fn read_gpu() -> Option<Gpu> {
    let output = quiet("nvidia-smi")
        .args([
            "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,power.limit,memory.used,memory.total,clocks.gr,clocks.mem,enforced.power.limit",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_gpu(&String::from_utf8_lossy(&output.stdout))
}

// ------------------------------------------------------------------ Windows calls

#[cfg(windows)]
mod sys {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::Graphics::Gdi::{
        CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
        ENUM_DISPLAY_SETTINGS_MODE, EnumDisplaySettingsW,
    };
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{
        GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_INFORMATION,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    };
    use windows::core::{GUID, PCWSTR, s, w};

    /// (total, available) physical memory in bytes.
    pub fn memory() -> Option<(u64, u64)> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some((status.ullTotalPhys, status.ullAvailPhys))
    }

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    /// (idle, total) CPU time since boot. Kernel time already contains idle time.
    pub fn cpu_times() -> Option<(u64, u64)> {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe {
            GetSystemTimes(
                Some(&mut idle as *mut FILETIME),
                Some(&mut kernel as *mut FILETIME),
                Some(&mut user as *mut FILETIME),
            )
        }
        .ok()?;
        Some((ticks(idle), ticks(kernel) + ticks(user)))
    }

    /// CPU time (kernel + user, 100 ns ticks) of each program we are allowed to open.
    pub fn proc_times(pids: &[u32]) -> std::collections::HashMap<u32, u64> {
        let mut map = std::collections::HashMap::new();
        for &pid in pids {
            if pid == 0 {
                continue;
            }
            if let Ok(handle) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            {
                let mut created = FILETIME::default();
                let mut exited = FILETIME::default();
                let mut kernel = FILETIME::default();
                let mut user = FILETIME::default();
                let ok = unsafe {
                    GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)
                }
                .is_ok();
                if ok {
                    map.insert(pid, ticks(kernel) + ticks(user));
                }
                let _ = unsafe { CloseHandle(handle) };
            }
        }
        map
    }

    /// (drive letter, total bytes, free bytes) of every drive that answers.
    pub fn disks() -> Vec<(char, u64, u64)> {
        let mut out = Vec::new();
        for letter in 'C'..='Z' {
            let path: Vec<u16> = format!("{letter}:\\")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut free = 0u64;
            let mut total = 0u64;
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(path.as_ptr()),
                    Some(&mut free as *mut u64),
                    Some(&mut total as *mut u64),
                    None,
                )
            }
            .is_ok();
            if ok && total > 0 {
                out.push((letter, total, free));
            }
        }
        out
    }

    /// Asks Windows to move the idle memory of these programs out of RAM.
    /// Programs we are not allowed to open are skipped.
    pub fn trim(pids: &[u32]) {
        for &pid in pids {
            if let Ok(handle) =
                unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, false, pid) }
            {
                let _ = unsafe { K32EmptyWorkingSet(handle) };
                let _ = unsafe { CloseHandle(handle) };
            }
        }
    }

    fn blank_mode() -> DEVMODEW {
        DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        }
    }

    fn current_mode() -> Option<DEVMODEW> {
        let mut mode = blank_mode();
        unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) }
            .as_bool()
            .then_some(mode)
    }

    /// (refresh rate now, every refresh rate of the main screen at its current size).
    pub fn display() -> Option<(u32, Vec<u32>)> {
        let current = current_mode()?;
        let mut rates: Vec<u32> = Vec::new();
        let mut index = 0u32;
        while index < 2000 {
            let mut mode = blank_mode();
            let found = unsafe {
                EnumDisplaySettingsW(
                    PCWSTR::null(),
                    ENUM_DISPLAY_SETTINGS_MODE(index),
                    &mut mode,
                )
            }
            .as_bool();
            if !found {
                break;
            }
            index += 1;
            if mode.dmPelsWidth == current.dmPelsWidth
                && mode.dmPelsHeight == current.dmPelsHeight
                && mode.dmBitsPerPel == current.dmBitsPerPel
                && mode.dmDisplayFrequency >= 50
            {
                rates.push(mode.dmDisplayFrequency);
            }
        }
        // 59 and 60 Hz count as the same rate: keep the higher one.
        rates.sort_unstable_by(|a, b| b.cmp(a));
        rates.dedup_by(|later, earlier| earlier.abs_diff(*later) <= 1);
        rates.reverse();
        Some((current.dmDisplayFrequency, rates))
    }

    pub fn set_refresh(hz: u32) -> Result<(), String> {
        let mut mode = current_mode().ok_or("Could not read the display.")?;
        mode.dmDisplayFrequency = hz;
        mode.dmFields = DM_DISPLAYFREQUENCY | DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL;
        let code = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR::null(),
                Some(&mode as *const DEVMODEW),
                None,
                CDS_UPDATEREGISTRY,
                None,
            )
        };
        if code == DISP_CHANGE_SUCCESSFUL {
            Ok(())
        } else {
            Err(format!("Windows could not switch to {hz} Hz (code {}).", code.0))
        }
    }

    type GetOverlay = unsafe extern "system" fn(*mut GUID) -> u32;
    type SetOverlay = unsafe extern "system" fn(*const GUID) -> u32;

    /// The power mode now in use, as a GUID number.
    pub fn overlay() -> Option<u128> {
        let library = unsafe { LoadLibraryW(w!("powrprof.dll")) }.ok()?;
        let found =
            unsafe { GetProcAddress(library, s!("PowerGetEffectiveOverlayScheme")) }?;
        let call: GetOverlay = unsafe { std::mem::transmute(found) };
        let mut guid = GUID::from_u128(0);
        if unsafe { call(&mut guid as *mut GUID) } != 0 {
            return None;
        }
        Some(guid.to_u128())
    }

    pub fn set_overlay(value: u128) -> Result<(), String> {
        let library = unsafe { LoadLibraryW(w!("powrprof.dll")) }
            .map_err(|error| error.to_string())?;
        let found = unsafe { GetProcAddress(library, s!("PowerSetActiveOverlayScheme")) }
            .ok_or("This Windows version has no power-mode switch.")?;
        let call: SetOverlay = unsafe { std::mem::transmute(found) };
        let guid = GUID::from_u128(value);
        let code = unsafe { call(&guid as *const GUID) };
        if code == 0 {
            Ok(())
        } else {
            Err(format!("Windows refused the change (code {code})."))
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn memory() -> Option<(u64, u64)> {
        None
    }

    pub fn cpu_times() -> Option<(u64, u64)> {
        None
    }

    pub fn disks() -> Vec<(char, u64, u64)> {
        Vec::new()
    }

    pub fn trim(_pids: &[u32]) {}

    pub fn proc_times(_pids: &[u32]) -> std::collections::HashMap<u32, u64> {
        std::collections::HashMap::new()
    }

    pub fn display() -> Option<(u32, Vec<u32>)> {
        None
    }

    pub fn set_refresh(_hz: u32) -> Result<(), String> {
        Err("Only available on Windows.".into())
    }

    pub fn overlay() -> Option<u128> {
        None
    }

    pub fn set_overlay(_value: u128) -> Result<(), String> {
        Err("Only available on Windows.".into())
    }
}

// ------------------------------------------------------------------ public

/// Starts `typeperf` for the same counter Task Manager shows as CPU ("% Processor
/// Utility", which takes the clock speed into account). Two samples one second
/// apart; the second one covers the second we measure. Windows with another UI
/// language may not know the English counter name; then this gives nothing and
/// the plain CPU time is used.
fn start_utility() -> Option<std::process::Child> {
    quiet("typeperf")
        .args([
            "\\Processor Information(_Total)\\% Processor Utility",
            "-sc",
            "2",
            "-si",
            "1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// The last data line of typeperf's CSV output: `"time","12.345"`.
pub fn parse_utility(text: &str) -> Option<f32> {
    let line = text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('"') && !line.contains("PDH-CSV"))
        .last()?;
    let value = line.rsplit(',').next()?.trim().trim_matches('"');
    value.parse::<f32>().ok().filter(|v| *v >= 0.0)
}

/// Takes one full reading (about one second). Call it from a background thread.
pub fn read() -> Reading {
    // One program list is used for the memory list and the CPU list.
    let list = tasklist();
    let pids: Vec<u32> = list.iter().map(|item| item.0).collect();
    let utility_job = start_utility();
    let before = sys::cpu_times();
    let procs_before = sys::proc_times(&pids);
    std::thread::sleep(Duration::from_millis(1000));
    let after = sys::cpu_times();
    let procs_after = sys::proc_times(&pids);
    // The slow helpers run side by side (not one after the other), after the
    // measuring second, so a reading takes about 1.5 s instead of 3 s.
    let gpu_job = std::thread::spawn(read_gpu);
    let net_job = std::thread::spawn(read_net);
    let mhz_job = std::thread::spawn(read_cpu_mhz);
    let utility = utility_job
        .and_then(|child| child.wait_with_output().ok())
        .and_then(|output| parse_utility(&String::from_utf8_lossy(&output.stdout)));
    let cpu_total = match (before, after) {
        (Some(a), Some(b)) => b.1.saturating_sub(a.1),
        _ => 0,
    };
    // Plain busy time (the old way), 0 to 100.
    let time_load = match (before, after) {
        (Some(a), Some(b)) => {
            let idle = b.0.saturating_sub(a.0);
            let total = b.1.saturating_sub(a.1);
            (total > 0).then(|| ((1.0 - idle as f32 / total as f32) * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };
    // Like Task Manager: the utility figure when we got it (it is capped at 100).
    let cpu_load = utility.map(|u| u.clamp(0.0, 100.0)).or(time_load);
    // Programs are scaled the same way, so their shares add up to the total.
    let scale = match (utility, time_load) {
        (Some(u), Some(t)) if t >= 1.0 => (u / t).clamp(0.3, 4.0),
        _ => 1.0,
    };
    let cpu_total = (cpu_total as f32 / scale) as u64;
    let (ram_total, ram_free) = sys::memory().unwrap_or((0, 0));
    let disks = sys::disks()
        .into_iter()
        .take(4)
        .map(|(letter, total, free)| Disk {
            letter,
            total_gb: total as f32 / 1_073_741_824.0,
            free_gb: free as f32 / 1_073_741_824.0,
        })
        .collect();
    Reading {
        ram_total_mb: ram_total / 1_048_576,
        ram_free_mb: ram_free / 1_048_576,
        cpu_load,
        cpu_mhz: mhz_job.join().ok().flatten(),
        threads: std::thread::available_parallelism().map_or(0, |n| n.get()),
        gpu: gpu_job.join().ok().flatten(),
        disks,
        procs: top_programs(&list, 8),
        cpu_procs: top_cpu(&list, &procs_before, &procs_after, cpu_total, 8),
        mode: sys::overlay().and_then(PowerMode::from_guid),
        display: sys::display().map(|(current, rates)| Display { current, rates }),
        net_bytes: net_job.join().ok().flatten(),
    }
}

/// Trims the memory of running programs and returns how many MB became available.
/// The effect is temporary and programs can feel a little slower right after.
pub fn clean_ram() -> Result<u64, String> {
    let (_, before) = sys::memory().ok_or("Could not read the memory.")?;
    let pids: Vec<u32> = tasklist().into_iter().map(|item| item.0).collect();
    sys::trim(&pids);
    std::thread::sleep(Duration::from_millis(1500));
    let (_, after) = sys::memory().ok_or("Could not read the memory.")?;
    Ok(after.saturating_sub(before) / 1_048_576)
}

/// Deletes old files (not changed for 1 hour) from your user Temp folder, like
/// Settings > Storage > Temporary files. Returns how many MB were freed.
pub fn clean_temp() -> Result<u64, String> {
    let dir = std::env::temp_dir();
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    if !lower.contains("temp") && !lower.contains("tmp") {
        return Err("Could not find the Temp folder.".into());
    }
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(3600))
        .unwrap_or(UNIX_EPOCH);
    Ok(sweep(&dir, cutoff) / 1_048_576)
}

/// The Windows power mode in use now, if Windows reports it.
pub fn power_mode() -> Option<PowerMode> {
    sys::overlay().and_then(PowerMode::from_guid)
}

/// Switches the Windows power mode (the slider under Settings > System > Power).
pub fn set_power_mode(mode: PowerMode) -> Result<(), String> {
    sys::set_overlay(mode.guid())
}

/// Switches the refresh rate of the main screen (for example 60 or 144 Hz).
/// Same as the setting under Settings > System > Display > Advanced display.
pub fn set_refresh_rate(hz: u32) -> Result<(), String> {
    sys::set_refresh(hz)
}

// ------------------------------------------------------------------ refresh-rate tick boxes

/// The two tick boxes under the power-mode cards ("also switch screen to 60 Hz"
/// and "... to 144 Hz"). They are saved in a small file so the tray shortcut
/// (Alt and +) follows the same choice. Both are ticked unless you unticked them.
fn ticks_file() -> Option<std::path::PathBuf> {
    crate::recorder::data_dir().map(|dir| dir.join("rate_ticks"))
}

/// (60 Hz box for Best efficiency, 144 Hz box for Best performance).
pub fn rate_ticks() -> (bool, bool) {
    let text = ticks_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let mut eff = true;
    let mut perf = true;
    for line in text.lines() {
        match line.trim() {
            "eff=0" => eff = false,
            "perf=0" => perf = false,
            _ => {}
        }
    }
    (eff, perf)
}

pub fn save_rate_ticks(eff: bool, perf: bool) {
    if let Some(path) = ticks_file() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(
            path,
            format!("eff={}\nperf={}\n", u8::from(eff), u8::from(perf)),
        );
    }
}

/// Switches the screen refresh rate that goes with a power mode, if that mode's
/// tick box is on: 60 Hz for Best efficiency, 144 Hz (or the highest the screen
/// has) for Best performance. Balanced changes nothing.
/// Returns the rate that was set, or None when nothing was to be changed.
pub fn apply_rate_for_mode(mode: PowerMode) -> Result<Option<u32>, String> {
    let (eff, perf) = rate_ticks();
    let wanted = match mode {
        PowerMode::Efficiency if eff => Some(false),
        PowerMode::Performance if perf => Some(true),
        _ => None,
    };
    let Some(high) = wanted else {
        return Ok(None);
    };
    let (_, rates) = sys::display().ok_or("Could not read the screen refresh rates.")?;
    let hz = if high {
        rates
            .iter()
            .copied()
            .find(|r| *r == 144)
            .or_else(|| rates.last().copied())
    } else {
        rates.iter().copied().find(|r| r.abs_diff(60) <= 1)
    };
    let hz = hz.ok_or("The screen does not offer that refresh rate.")?;
    sys::set_refresh(hz)?;
    Ok(Some(hz))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netstat_bytes_are_found_in_any_language() {
        let text = "Interface Statistics\r\n\r\n                           Received            Sent\r\n\r\nBytes                    1234567890       987654321\r\nUnicast packets             100             200\r\n";
        assert_eq!(parse_netstat(text), Some((1_234_567_890, 987_654_321)));
        assert_eq!(parse_netstat("nothing here"), None);
    }

    #[test]
    fn laptop_cpu_and_gpu_names_are_read_and_shortened() {
        let text = "HP|OMEN by HP Laptop 16-n0xxx\r\n12th Gen Intel(R) Core(TM) i7-12700H\r\nIntel(R) UHD Graphics\r\nNVIDIA GeForce RTX 3050 6GB Laptop GPU\r\n";
        let names = parse_names(text);
        assert_eq!(names.laptop, "OMEN by HP Laptop 16-n0xxx");
        assert_eq!(names.cpu, "12th Gen Intel Core i7-12700H");
        assert_eq!(names.gpu, "RTX 3050 6GB Laptop GPU");
        assert_eq!(parse_names(""), Names::default());
        assert_eq!(parse_names("ASUS|G14\r\nAMD Ryzen 9 6900HS with Radeon Graphics\r\nAMD Radeon(TM) Graphics\r\n").laptop, "ASUS G14");
    }

    #[test]
    fn cpu_clock_is_read() {
        assert_eq!(parse_mhz("2516\r\n"), Some(2516));
        assert_eq!(parse_mhz("2400\r\n3100\r\n"), Some(3100));
        assert_eq!(parse_mhz("error text"), None);
    }

    #[test]
    fn nvidia_line_is_read_and_na_becomes_none() {
        let gpu = parse_gpu(
            "NVIDIA GeForce RTX 3050 6GB Laptop GPU, 47, 3, 12.60, 30.00, 310, 6144, 1492, 5501\n",
        )
        .unwrap();
        assert_eq!(gpu.name, "RTX 3050 6GB Laptop GPU");
        assert_eq!(gpu.temp, Some(47.0));
        assert_eq!(gpu.power_limit, Some(30.0));
        assert_eq!(gpu.clock_mem, Some(5501.0));
        let gpu = parse_gpu("X, [N/A], 3, [N/A], 30, 1, 2, 3, 4").unwrap();
        assert_eq!(gpu.temp, None);
        assert_eq!(gpu.power, None);
        assert!(parse_gpu("").is_none());
        assert!(parse_gpu("NVIDIA-SMI has failed").is_none());
    }

    #[test]
    fn tasklist_is_read_and_programs_are_added_together() {
        let text = "\"java.exe\",\"100\",\"Console\",\"1\",\"1,500,000 K\"\r\n\
                    \"java.exe\",\"101\",\"Console\",\"1\",\"500,000 K\"\r\n\
                    \"chrome.exe\",\"200\",\"Console\",\"1\",\"800,000 K\"\r\n\
                    \"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\
                    garbage\r\n";
        let list = parse_tasklist(text);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0], (100, "java.exe".to_string(), 1_500_000));
        let top = top_programs(&list, 8);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].name, "Java");
        assert_eq!(top[0].count, 2);
        assert_eq!(top[0].mb, 1_953);
        assert_eq!(top[1].name, "Google Chrome");
    }

    #[test]
    fn cpu_share_is_counted_per_program() {
        use std::collections::HashMap;
        let names = vec![
            (1, "chrome.exe".to_string(), 0),
            (2, "chrome.exe".to_string(), 0),
            (3, "java.exe".to_string(), 0),
            (4, "idle.exe".to_string(), 0),
        ];
        let before: HashMap<u32, u64> = [(1, 0), (2, 0), (3, 0), (4, 0)].into();
        let after: HashMap<u32, u64> = [(1, 100), (2, 50), (3, 300), (4, 0)].into();
        let top = top_cpu(&names, &before, &after, 1000, 8);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].name, "Java");
        assert!((top[0].pct - 30.0).abs() < 0.01);
        assert_eq!(top[1].count, 2);
        assert!((top[1].pct - 15.0).abs() < 0.01);
        assert!(top_cpu(&names, &before, &after, 0, 8).is_empty());
    }

    #[test]
    fn task_manager_style_cpu_is_read_from_typeperf() {
        let text = "\"(PDH-CSV 4.0)\",\"\\\\PC\\Processor Information(_Total)\\% Processor Utility\"\r\n\"11/28/2026 10:00:00.100\",\"0.000000\"\r\n\"11/28/2026 10:00:01.100\",\"8.123456\"\r\n\r\nExiting, please wait...\r\nThe command completed successfully.\r\n";
        assert_eq!(parse_utility(text), Some(8.123456));
        assert_eq!(parse_utility("Error: no valid counters."), None);
    }

    #[test]
    fn power_modes_round_trip_through_their_ids() {
        for mode in [
            PowerMode::Efficiency,
            PowerMode::Balanced,
            PowerMode::Performance,
        ] {
            assert_eq!(PowerMode::from_guid(mode.guid()), Some(mode));
        }
        assert_eq!(PowerMode::from_guid(12345), None);
    }
}
