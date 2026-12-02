// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Display.cs: display helpers: panel refresh rate (Win32 display settings) and display off. No firmware involved.
// Win32 structs are declared by hand (sizes asserted below) so no extra windows-crate features are needed.

use crate::log;
use std::collections::BTreeSet;
use std::ffi::c_void;

#[repr(C)]
struct DevMode {
    device_name: [u16; 32],
    spec_version: u16,
    driver_version: u16,
    size: u16,
    driver_extra: u16,
    fields: u32,
    position_x: i32,
    position_y: i32,
    display_orientation: u32,
    display_fixed_output: u32,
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
const _: () = assert!(std::mem::size_of::<DevMode>() == 220);

const ENUM_CURRENT_SETTINGS: u32 = 0xFFFF_FFFF; // (DWORD)-1
const DM_DISPLAYFREQUENCY: u32 = 0x40_0000;
const CDS_UPDATEREGISTRY: u32 = 1;
const DISP_CHANGE_SUCCESSFUL: i32 = 0;

// ---------- which panel is the laptop's own ----------
// EnumDisplaySettings(NULL, ...) means "the current display device on the computer on which the calling thread is running",
// which is the primary display. On a docked laptop with an external monitor set primary that is the external one, so the
// refresh rate control read and wrote the wrong screen (two owners reported Ohman "detecting the external display as
// internal"). The connector type is what distinguishes them, and only the DisplayConfig API reports it. Everything here falls
// back to None on any failure, which is exactly the old behaviour.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Luid {
    low: u32,
    high: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathSource {
    adapter: Luid,
    id: u32,
    mode_idx: u32,
    status_flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathTarget {
    adapter: Luid,
    id: u32,
    mode_idx: u32,
    output_technology: u32,
    rotation: u32,
    scaling: u32,
    refresh_num: u32,
    refresh_den: u32,
    scan_line_ordering: u32,
    target_available: i32,
    status_flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathInfo {
    source: PathSource,
    target: PathTarget,
    flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo {
    info_type: u32,
    id: u32,
    adapter: Luid,
    union_part: [u64; 6], // the union that follows is 48 bytes and none of it is needed here, only its size
}
#[repr(C)]
struct DeviceInfoHeader {
    type_: u32,
    size: u32,
    adapter: Luid,
    id: u32,
}
#[repr(C)]
struct SourceDeviceName {
    header: DeviceInfoHeader,
    gdi_device_name: [u16; 32],
}
const _: () = assert!(std::mem::size_of::<PathInfo>() == 72);
const _: () = assert!(std::mem::size_of::<ModeInfo>() == 64);
const _: () = assert!(std::mem::size_of::<SourceDeviceName>() == 84);

// GET_TARGET_NAME is 2 and wants a bigger struct: passing it here returns ERROR_INVALID_PARAMETER
const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
const GET_SOURCE_NAME: u32 = 1;
// DISPLAYCONFIG_OUTPUT_TECHNOLOGY: INTERNAL, and the two embedded kinds a modern panel reports instead.
const TECH_INTERNAL: u32 = 0x8000_0000;
const TECH_DISPLAYPORT_EMBEDDED: u32 = 11;
const TECH_UDI_EMBEDDED: u32 = 13;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumDisplaySettingsW(device_name: *const u16, mode_num: u32, dev_mode: *mut DevMode) -> i32;
    fn ChangeDisplaySettingsExW(device_name: *const u16, dev_mode: *mut DevMode, hwnd: *mut c_void, flags: u32, lparam: *mut c_void) -> i32;
    fn SendMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetDisplayConfigBufferSizes(flags: u32, num_paths: *mut u32, num_modes: *mut u32) -> i32;
    fn QueryDisplayConfig(flags: u32, num_paths: *mut u32, paths: *mut PathInfo, num_modes: *mut u32, modes: *mut ModeInfo, topology: *mut c_void) -> i32;
    fn DisplayConfigGetDeviceInfo(request: *mut SourceDeviceName) -> i32;
}

/// GDI name (nul-terminated UTF-16) of the laptop's built-in panel, or None when it cannot be identified. Not cached across
/// calls: a dock or an undock changes the answer. Each public function below resolves it once into a local instead, because
/// this is four Win32 calls and two allocations and it must not sit inside a loop.
fn panel() -> Option<Vec<u16>> {
    unsafe {
        let mut n_paths: u32 = 0;
        let mut n_modes: u32 = 0;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes) != 0 {
            return None;
        }
        let mut paths = vec![PathInfo::default(); n_paths as usize];
        let mut modes = vec![ModeInfo::default(); n_modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, paths.as_mut_ptr(), &mut n_modes, modes.as_mut_ptr(), std::ptr::null_mut()) != 0 {
            return None;
        }
        for path in paths.iter().take(n_paths as usize) {
            let tech = path.target.output_technology;
            if tech != TECH_INTERNAL && tech != TECH_DISPLAYPORT_EMBEDDED && tech != TECH_UDI_EMBEDDED {
                continue;
            }
            let mut q = SourceDeviceName {
                header: DeviceInfoHeader {
                    type_: GET_SOURCE_NAME,
                    size: std::mem::size_of::<SourceDeviceName>() as u32,
                    adapter: path.source.adapter,
                    id: path.source.id,
                },
                gdi_device_name: [0; 32],
            };
            if DisplayConfigGetDeviceInfo(&mut q) != 0 {
                continue;
            }
            let len = q.gdi_device_name.iter().position(|c| *c == 0).unwrap_or(32);
            if len > 0 {
                let mut name: Vec<u16> = q.gdi_device_name[..len].to_vec();
                name.push(0);
                return Some(name);
            }
        }
    }
    None
}

fn name_ptr(p: &Option<Vec<u16>>) -> *const u16 {
    p.as_ref().map_or(std::ptr::null(), |v| v.as_ptr())
}

fn fresh() -> DevMode {
    // all-zero is a valid DevMode (plain integers), then dmSize set as the API requires
    let mut d: DevMode = unsafe { std::mem::zeroed() };
    d.size = std::mem::size_of::<DevMode>() as u16;
    d
}

fn enum_current(p: &Option<Vec<u16>>) -> Option<DevMode> {
    let mut d = fresh();
    if unsafe { EnumDisplaySettingsW(name_ptr(p), ENUM_CURRENT_SETTINGS, &mut d) } != 0 { Some(d) } else { None }
}

/// The built-in panel's current refresh rate, 0 when unknown.
pub fn current_hz() -> i32 {
    let p = panel();
    enum_current(&p).map_or(0, |d| d.display_frequency as i32)
}

/// Refresh rates the primary display offers at its current resolution and depth, ascending.
pub fn rates() -> Vec<i32> {
    let mut set = BTreeSet::new();
    let p = panel(); // hoisted: the loop runs once per display mode, 30-100 times on a laptop panel
    let Some(cur) = enum_current(&p) else { return Vec::new() };
    let mut i: u32 = 0;
    loop {
        let mut d = fresh();
        if unsafe { EnumDisplaySettingsW(name_ptr(&p), i, &mut d) } == 0 {
            break;
        }
        if d.pels_width == cur.pels_width && d.pels_height == cur.pels_height && d.bits_per_pel == cur.bits_per_pel && d.display_frequency > 1 {
            set.insert(d.display_frequency as i32);
        }
        i += 1;
    }
    set.into_iter().collect()
}

/// The rates worth a button: the highest, and 60 Hz; the lowest at or above 48 Hz only on a panel without 60. On 8D2F (#81) a
/// 48 Hz mode applied through this API reports 48 in Ohman and in Windows while the panel keeps running at 144 (an
/// adaptive-sync panel's sub-60 modes are only honoured through Windows' own path), so a button below 60 would say a rate it
/// does not deliver.
pub fn choices() -> Vec<i32> {
    let all = rates();
    if all.len() < 2 {
        return Vec::new();
    }
    let mut pick = BTreeSet::new();
    pick.insert(*all.last().expect("non-empty"));
    if all.contains(&60) {
        pick.insert(60);
    }
    if !pick.contains(&60) {
        if let Some(r) = all.iter().find(|r| **r >= 48) {
            pick.insert(*r);
        }
    }
    if pick.len() < 2 { Vec::new() } else { pick.into_iter().collect() } // one button is no choice (a 48/60 panel is left alone)
}

/// The battery rate: 60 Hz when the panel has it, else the lowest rate at or above 48 Hz, else the lowest.
pub fn battery_hz() -> i32 {
    let all = rates();
    if all.is_empty() {
        return 0;
    }
    if all.contains(&60) {
        return 60;
    }
    if let Some(r) = all.iter().find(|r| **r >= 48) {
        return *r;
    }
    all[0]
}

/// The panel's fastest rate. Used to put things back when Ohman lowered the rate on battery and the user never chose a rate of
/// their own, so there is nothing else to return to.
pub fn highest_hz() -> i32 {
    rates().last().copied().unwrap_or(0)
}

/// Switch the built-in panel's refresh rate, keeping resolution and depth; persisted like the Settings app does.
pub fn set_hz(hz: i32) -> bool {
    let p = panel(); // the same panel has to be read and written, so resolve it once
    let Some(mut d) = enum_current(&p) else { return false };
    if d.display_frequency as i32 == hz {
        return true;
    }
    let was = d.display_frequency;
    d.display_frequency = hz as u32;
    d.fields = DM_DISPLAYFREQUENCY;
    let rc = unsafe { ChangeDisplaySettingsExW(name_ptr(&p), &mut d, std::ptr::null_mut(), CDS_UPDATEREGISTRY, std::ptr::null_mut()) };
    // read it back: "it says it switched but it did not" (#81) is invisible without this
    let now = enum_current(&p).map_or(0, |a| a.display_frequency);
    log::write(&format!("refresh rate {was} -> {hz} Hz: rc {rc}, reads back {now} Hz"));
    rc == DISP_CHANGE_SUCCESSFUL
}

/// Put every display to sleep (what the power button's "turn off display" does); any input wakes them.
pub fn off() {
    const WM_SYSCOMMAND: u32 = 0x0112;
    const SC_MONITORPOWER: usize = 0xF170;
    const HWND_BROADCAST: isize = 0xFFFF;
    unsafe {
        SendMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER, 2);
    }
}
