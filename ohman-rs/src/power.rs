// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the power parts of Engine.cs: AC/battery state and the Windows power-mode overlay (Engine.cs ~2366-2378).
// Win32 declared by hand (no extra windows-crate features).

use crate::log;
use std::ffi::c_void;

#[repr(C)]
struct SystemPowerStatus {
    ac_line_status: u8,
    battery_flag: u8,
    battery_life_percent: u8,
    system_status_flag: u8,
    battery_life_time: u32,
    battery_full_life_time: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

// PowerSetActiveOverlayScheme is exported by powrprof.dll but is not in powrprof.lib (the linker cannot find it), so it is
// looked up at run time, which is also what the C# DllImport does.
type SetOverlayFn = unsafe extern "system" fn(*const Guid) -> u32;

fn load_set_overlay() -> Option<SetOverlayFn> {
    let name: Vec<u16> = "powrprof.dll".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let m = LoadLibraryW(name.as_ptr());
        if m.is_null() {
            return None;
        }
        let p = GetProcAddress(m, b"PowerSetActiveOverlayScheme\0".as_ptr());
        if p.is_null() {
            return None;
        }
        Some(std::mem::transmute::<*mut c_void, SetOverlayFn>(p))
    }
}

fn blank_status() -> SystemPowerStatus {
    SystemPowerStatus { ac_line_status: 255, battery_flag: 0, battery_life_percent: 255, system_status_flag: 0, battery_life_time: 0, battery_full_life_time: 0 }
}

/// C# `PowerStatus.PowerLineStatus == Offline`. Unknown (call failed or status 255) counts as not on battery.
pub fn on_battery() -> bool {
    let mut ps = blank_status();
    if unsafe { GetSystemPowerStatus(&mut ps) } != 0 { ps.ac_line_status == 0 } else { false }
}

/// Battery charge 0..100, or -1 when the call failed. Same mapping as the sensors snapshot (255 = unknown -> 100).
pub fn battery_percent() -> i32 {
    let mut ps = blank_status();
    if unsafe { GetSystemPowerStatus(&mut ps) } == 0 {
        return -1;
    }
    if ps.battery_life_percent == 255 { 100 } else { ps.battery_life_percent as i32 }
}

// ---------- Windows power-mode overlay ----------
// 961cc777-2547-4f9d-8174-7d86181b8a7a
const OVERLAY_EFFICIENCY: Guid = Guid { data1: 0x961c_c777, data2: 0x2547, data3: 0x4f9d, data4: [0x81, 0x74, 0x7d, 0x86, 0x18, 0x1b, 0x8a, 0x7a] };
// Guid.Empty
const OVERLAY_BALANCED: Guid = Guid { data1: 0, data2: 0, data3: 0, data4: [0; 8] };
// ded574b5-45a0-4f42-8737-46345c09c238
const OVERLAY_PERFORMANCE: Guid = Guid { data1: 0xded5_74b5, data2: 0x45a0, data3: 0x4f42, data4: [0x87, 0x37, 0x46, 0x34, 0x5c, 0x09, 0xc2, 0x38] };

/// Mirror the mode (0 Eco, 1 Balanced, 2 Performance) into Windows' power-mode slider (Best power efficiency / Balanced /
/// Best performance). Failure is only logged.
pub fn set_win_power_overlay(mode_index: i32) {
    let g = match mode_index {
        0 => OVERLAY_EFFICIENCY,
        2 => OVERLAY_PERFORMANCE,
        _ => OVERLAY_BALANCED,
    };
    let Some(f) = load_set_overlay() else {
        log::write("PowerSetActiveOverlayScheme not available on this Windows");
        return;
    };
    let rc = unsafe { f(&g) };
    if rc != 0 {
        log::write(&format!("PowerSetActiveOverlayScheme rc={rc}"));
    }
}
