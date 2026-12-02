// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Hid.cs: raw HID, and the HID Lighting And Illumination ("LampArray") interface on top of it.
//
// HP's BIOS mailbox cannot light a per-key keyboard: the firmware still answers every 0x20009 call and drives nothing (see
// docs/research.md, "Per-key keyboards"), because 128 bytes cannot address 176 LEDs. The keyboard's colours live on its own USB HID
// device instead. This is the published way in: HID usage page 0x59, the interface Windows Dynamic Lighting speaks. The device
// reports how many lamps it has, where each one is and which key it sits under. Nothing is written until a device has been positively
// identified as a programmable keyboard LampArray.
//
// PORT-NOTE: the Win32 functions are declared by hand (`unsafe extern "system"`) so no extra windows-crate features are needed.
// HidD_* return BOOLEAN (one byte), so they are read as u8 here.
// PORT-NOTE: `PerKeyLighting::new` takes the follower table (C# `KeyboardLayouts.Followers(la)`, Keyboard.cs, item 7d) as an argument;
// until ui/keyboard.rs exists callers pass `None` (every lamp paints its own colour).

use crate::lighting::{LightKind, Lighting, Rgb};
use crate::log;
use anyhow::Result;
use std::ffi::c_void;
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Guid {
    d1: u32,
    d2: u16,
    d3: u16,
    d4: [u8; 8],
}

#[repr(C)]
#[derive(Default)]
struct Attributes {
    size: u32,
    vendor_id: u16,
    product_id: u16,
    version: u16,
}

#[repr(C)]
#[derive(Default)]
struct Caps {
    usage: u16,
    usage_page: u16,
    input_report_len: u16,
    output_report_len: u16,
    feature_report_len: u16,
    reserved: [u16; 17],
    link_collection_nodes: u16,
    input_button_caps: u16,
    input_value_caps: u16,
    input_data_indices: u16,
    output_button_caps: u16,
    output_value_caps: u16,
    output_data_indices: u16,
    feature_button_caps: u16,
    feature_value_caps: u16,
    feature_data_indices: u16,
}

#[repr(C)]
struct InterfaceData {
    size: u32,
    class: Guid,
    flags: u32,
    reserved: usize,
}

#[link(name = "hid")]
unsafe extern "system" {
    fn HidD_GetHidGuid(g: *mut Guid);
    fn HidD_GetAttributes(h: isize, a: *mut Attributes) -> u8;
    fn HidD_GetPreparsedData(h: isize, pp: *mut isize) -> u8;
    fn HidD_FreePreparsedData(pp: isize) -> u8;
    fn HidP_GetCaps(pp: isize, c: *mut Caps) -> i32;
    fn HidD_GetFeature(h: isize, buf: *mut u8, len: u32) -> u8;
    fn HidD_SetFeature(h: isize, buf: *const u8, len: u32) -> u8;
    fn HidD_GetProductString(h: isize, buf: *mut u8, len: u32) -> u8;
}

#[link(name = "setupapi")]
unsafe extern "system" {
    fn SetupDiGetClassDevsW(g: *const Guid, enumerator: *const u16, parent: isize, flags: u32) -> isize;
    fn SetupDiEnumDeviceInterfaces(set: isize, info: *const c_void, g: *const Guid, index: u32, data: *mut InterfaceData) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(set: isize, data: *mut InterfaceData, detail: *mut u8, size: u32, needed: *mut u32, info: *mut c_void) -> i32;
    fn SetupDiDestroyDeviceInfoList(set: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "CreateFileW"]
    fn CreateFileHid(path: *const u16, access: u32, share: u32, sec: *const c_void, disp: u32, flags: u32, template: isize) -> isize;
    #[link_name = "CloseHandle"]
    fn CloseHandleHid(h: isize) -> i32;
}

const DIGCF_PRESENT: u32 = 0x02;
const DIGCF_DEVICEINTERFACE: u32 = 0x10;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const OPEN_EXISTING: u32 = 3;
const HIDP_STATUS_SUCCESS: i32 = 0x0011_0000;
pub const INVALID: isize = -1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// One HID collection: its path and what its report descriptor says it is.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub path: String,
    pub product: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
}

impl std::fmt::Display for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "VID_{:04X} PID_{:04X} usage {:02X}/{:02X} reports in/out/feat {}/{}/{}",
            self.vendor_id, self.product_id, self.usage_page, self.usage, self.input_len, self.output_len, self.feature_len
        )?;
        if !self.product.is_empty() {
            write!(f, " \"{}\"", self.product)?;
        }
        Ok(())
    }
}

/// Every HID collection on the machine. Read-only: each device is opened without access rights, which is enough for
/// HidD_GetAttributes and HidP_GetCaps and never disturbs whoever else has it open.
pub fn enumerate() -> Vec<Info> {
    let mut found = Vec::new();
    unsafe {
        let mut guid = Guid::default();
        HidD_GetHidGuid(&mut guid);
        let set = SetupDiGetClassDevsW(&guid, std::ptr::null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == INVALID {
            return found;
        }
        let mut i = 0u32;
        loop {
            let mut data = InterfaceData { size: std::mem::size_of::<InterfaceData>() as u32, class: Guid::default(), flags: 0, reserved: 0 };
            if SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, i, &mut data) == 0 {
                break;
            }
            i += 1;
            if let Some(path) = detail_path(set, &mut data) {
                if let Some(info) = describe(&path) {
                    found.push(info);
                }
            }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    found
}

unsafe fn detail_path(set: isize, data: &mut InterfaceData) -> Option<String> {
    let mut needed = 0u32;
    unsafe {
        SetupDiGetDeviceInterfaceDetailW(set, data, std::ptr::null_mut(), 0, &mut needed, std::ptr::null_mut());
        if needed <= 4 {
            return None;
        }
        // u32 elements keep the buffer 4-byte aligned for the leading cbSize
        let mut buf = vec![0u32; needed as usize / 4 + 2];
        let p = buf.as_mut_ptr() as *mut u8;
        // SP_DEVICE_INTERFACE_DETAIL_DATA is { DWORD cbSize; TCHAR DevicePath[1]; } and cbSize must be the size of that declaration,
        // not of the buffer: 8 with 64-bit packing, 6 on 32-bit.
        *(p as *mut u32) = if cfg!(target_pointer_width = "64") { 8 } else { 6 };
        if SetupDiGetDeviceInterfaceDetailW(set, data, p, needed, &mut needed, std::ptr::null_mut()) == 0 {
            return None;
        }
        let chars = (needed as usize).saturating_sub(4) / 2;
        let w = std::slice::from_raw_parts(p.add(4) as *const u16, chars);
        let end = w.iter().position(|c| *c == 0).unwrap_or(w.len());
        Some(String::from_utf16_lossy(&w[..end]))
    }
}

fn describe(path: &str) -> Option<Info> {
    let wpath = wide(path);
    unsafe {
        let h = CreateFileHid(wpath.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0);
        if h == INVALID {
            return None;
        }
        let mut pp: isize = 0;
        let mut result = None;
        let mut attrs = Attributes { size: std::mem::size_of::<Attributes>() as u32, ..Default::default() };
        if HidD_GetAttributes(h, &mut attrs) != 0 && HidD_GetPreparsedData(h, &mut pp) != 0 {
            let mut caps = Caps::default();
            if HidP_GetCaps(pp, &mut caps) == HIDP_STATUS_SUCCESS {
                let mut info = Info {
                    path: path.to_string(),
                    vendor_id: attrs.vendor_id,
                    product_id: attrs.product_id,
                    usage_page: caps.usage_page,
                    usage: caps.usage,
                    input_len: caps.input_report_len as usize,
                    output_len: caps.output_report_len as usize,
                    feature_len: caps.feature_report_len as usize,
                    product: String::new(),
                };
                let mut name = [0u8; 254];
                if HidD_GetProductString(h, name.as_mut_ptr(), name.len() as u32) != 0 {
                    let u: Vec<u16> = name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    let end = u.iter().position(|c| *c == 0).unwrap_or(u.len());
                    info.product = String::from_utf16_lossy(&u[..end]);
                }
                result = Some(info);
            }
        }
        if pp != 0 {
            HidD_FreePreparsedData(pp);
        }
        CloseHandleHid(h);
        result
    }
}

/// Open for feature-report traffic. Shared, so Windows keeps whatever it is doing with the device. INVALID on failure.
pub fn open(path: &str) -> isize {
    let w = wide(path);
    unsafe { CreateFileHid(w.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0) }
}

pub fn close(h: isize) {
    unsafe {
        CloseHandleHid(h);
    }
}

pub fn get_feature(h: isize, buf: &mut [u8]) -> bool {
    unsafe { HidD_GetFeature(h, buf.as_mut_ptr(), buf.len() as u32) != 0 }
}

pub fn set_feature(h: isize, buf: &[u8]) -> bool {
    unsafe { HidD_SetFeature(h, buf.as_ptr(), buf.len() as u32) != 0 }
}

// ---------------------------------------------------------------- LampArray

pub const USAGE_PAGE_LIGHTING: u16 = 0x59;
pub const USAGE_LAMP_ARRAY: u16 = 0x01;
const REP_ATTRIBUTES: u8 = 1;
const REP_LAMP_REQUEST: u8 = 2;
const REP_LAMP_RESPONSE: u8 = 3;
const REP_MULTI_UPDATE: u8 = 4;
const REP_RANGE_UPDATE: u8 = 5;
const REP_CONTROL: u8 = 6;
const FLAG_UPDATE_COMPLETE: u8 = 0x01;
const MULTI_UPDATE_LAMPS: usize = 8; // the spec's fixed batch size for report 4
pub const KIND_KEYBOARD: u32 = 1;

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn i32_at(b: &[u8], i: usize) -> i32 {
    u32_at(b, i) as i32
}

/// A keyboard that implements HID "Lighting And Illumination" (usage page 0x59, usage 0x01): the device tells us how many lamps it
/// has, where each one is and which key it sits under, and takes colours back as feature reports. Report ids and field order are the
/// spec's.
pub struct LampArray {
    handle: isize,
    feature_len: usize,
    pub path: String,
    pub product: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub lamp_count: usize,
    pub kind: u32,
    pub min_update_microseconds: u32,
    pub width_micrometres: i32,
    pub height_micrometres: i32,
    /// Lamp i sits under this HID keyboard usage (page 0x07), or 0 when the device does not say.
    pub key_usage: Vec<u16>,
    /// Lamp i's position in micrometres from the top-left of the bounding box.
    pub x: Vec<i32>,
    pub y: Vec<i32>,
    programmable: Vec<bool>,
}

impl LampArray {
    fn new(h: isize, info: &Info, attrs: &[u8]) -> LampArray {
        let lamp_count = u16_at(attrs, 1) as usize;
        let mut la = LampArray {
            handle: h,
            feature_len: info.feature_len,
            path: info.path.clone(),
            product: info.product.clone(),
            vendor_id: info.vendor_id,
            product_id: info.product_id,
            lamp_count,
            kind: u32_at(attrs, 15),
            min_update_microseconds: u32_at(attrs, 19),
            width_micrometres: i32_at(attrs, 3),
            height_micrometres: i32_at(attrs, 7),
            key_usage: vec![0; lamp_count],
            x: vec![0; lamp_count],
            y: vec![0; lamp_count],
            programmable: vec![false; lamp_count],
        };
        la.read_lamps();
        la
    }

    /// Every HID lighting collection on the machine, opened and interrogated. Read-only.
    pub fn all() -> Vec<LampArray> {
        let mut found = Vec::new();
        for info in enumerate() {
            if info.usage_page != USAGE_PAGE_LIGHTING || info.usage != USAGE_LAMP_ARRAY {
                continue;
            }
            if info.feature_len < 24 {
                log::write(&format!("lamparray: {info}: feature report too short, skipped"));
                continue;
            }
            let h = open(&info.path);
            if h == INVALID {
                log::write(&format!("lamparray: {info}: cannot open"));
                continue;
            }
            let mut attrs = vec![0u8; info.feature_len];
            attrs[0] = REP_ATTRIBUTES;
            if !get_feature(h, &mut attrs) {
                log::write(&format!("lamparray: {info}: attributes report refused"));
                close(h);
                continue;
            }
            let la = LampArray::new(h, &info, &attrs);
            log::write(&format!("lamparray: {info} -> {}", la.describe()));
            found.push(la);
        }
        found
    }

    /// True when this is a keyboard we could actually paint per key: the device says it is a keyboard, it has more lamps than a zone
    /// strip does, and it admits to being programmable.
    pub fn usable_as_per_key(&self) -> bool {
        self.kind == KIND_KEYBOARD && self.lamp_count >= 8 && self.any_programmable() && self.is_internal()
    }

    /// The laptop's own lighting, not something plugged in. A Logitech G213 is a LampArray keyboard too: on an OMEN 17 whose own
    /// keyboard has no lighting interface it was the one Ohman took from Windows, and a per-key board with one plugged in would have
    /// painted it as its own. HP's virtual lighting device (it reports Primax's id, 0461), and the makers of the built-in keyboards
    /// seen so far: Darfon (every OMEN MAX 16), Primax, Chicony, ITE.
    pub fn is_internal(&self) -> bool {
        if self.path.to_ascii_uppercase().contains("HID_DEVICE_SYSTEM_VHF") {
            return true;
        }
        matches!(self.vendor_id, 0x0D62 | 0x0461 | 0x04F2 | 0x048D)
    }

    /// The best per-key keyboard on this machine, or None. Everything else found is closed again (dropped).
    pub fn find_keyboard() -> Option<LampArray> {
        let mut best: Option<LampArray> = None;
        for la in LampArray::all() {
            if !la.usable_as_per_key() || best.as_ref().is_some_and(|b| la.lamp_count <= b.lamp_count) {
                continue; // dropped here: closes its handle
            }
            best = Some(la); // the previous best is dropped
        }
        best
    }

    pub fn describe(&self) -> String {
        format!(
            "{} lamps, kind {}, {}x{} mm, min update {} ms",
            self.lamp_count,
            self.kind,
            self.width_micrometres / 1000,
            self.height_micrometres / 1000,
            self.min_update_microseconds / 1000
        )
    }

    pub fn any_programmable(&self) -> bool {
        self.programmable.iter().any(|p| *p)
    }

    pub fn programmable(&self, lamp: usize) -> bool {
        self.programmable.get(lamp).copied().unwrap_or(false)
    }

    /// Ask the device about every lamp once. This is what makes a per-model key table unnecessary: each reply carries the lamp's
    /// position and the HID usage of the key it lights.
    fn read_lamps(&mut self) {
        for i in 0..self.lamp_count {
            let mut req = vec![0u8; self.feature_len];
            req[0] = REP_LAMP_REQUEST;
            req[1] = i as u8;
            req[2] = (i >> 8) as u8;
            if !set_feature(self.handle, &req) {
                continue;
            }
            let mut rep = vec![0u8; self.feature_len];
            rep[0] = REP_LAMP_RESPONSE;
            if !get_feature(self.handle, &mut rep) {
                continue;
            }
            if rep.len() < 11 {
                continue;
            }
            // Some devices answer with a lamp id of their own choosing rather than the one asked for, so the reply is filed under the
            // id it reports, not under i.
            let mut id = u16_at(&rep, 1) as usize;
            if id >= self.lamp_count {
                id = i;
            }
            self.x[id] = i32_at(&rep, 3);
            self.y[id] = i32_at(&rep, 7);
            self.programmable[id] = self.feature_len > 27 && rep[27] != 0; // IsProgrammable
            // InputBinding is ONE byte (HUTRR84 3.5.3), and it is the last field of the report.
            self.key_usage[id] = if self.feature_len > 28 { rep[28] as u16 } else { 0 }; // the HID usage of the key under the lamp
        }
    }

    /// Take the device off its own animations so what we send stays on screen.
    pub fn take_over(&self, ours: bool) {
        let mut b = vec![0u8; self.feature_len];
        b[0] = REP_CONTROL;
        b[1] = if ours { 0 } else { 1 }; // AutonomousMode
        set_feature(self.handle, &b);
    }

    /// Paint every lamp the same colour in one report.
    pub fn set_all(&self, c: Rgb, intensity: i32) {
        let mut b = vec![0u8; self.feature_len];
        if b.len() < 10 {
            return;
        }
        let last = self.lamp_count.saturating_sub(1);
        b[0] = REP_RANGE_UPDATE;
        b[1] = FLAG_UPDATE_COMPLETE;
        b[2] = 0;
        b[3] = 0;
        b[4] = (last & 0xFF) as u8;
        b[5] = (last >> 8) as u8;
        b[6] = c.r;
        b[7] = c.g;
        b[8] = c.b;
        b[9] = intensity as u8;
        set_feature(self.handle, &b);
    }

    /// Paint individual lamps. The spec carries eight per report, and only the last report of a batch sets LampUpdateComplete, so the
    /// whole picture appears at once instead of eight lamps at a time.
    pub fn set_lamps(&self, ids: &[i32], colors: &[Rgb], intensity: i32) {
        let n = ids.len().min(colors.len());
        let need = 3 + MULTI_UPDATE_LAMPS * 2 + MULTI_UPDATE_LAMPS * 4;
        if self.feature_len < need {
            return;
        }
        let mut at = 0;
        while at < n {
            let count = MULTI_UPDATE_LAMPS.min(n - at);
            let mut b = vec![0u8; self.feature_len];
            b[0] = REP_MULTI_UPDATE;
            b[1] = count as u8;
            b[2] = if at + count >= n { FLAG_UPDATE_COMPLETE } else { 0 };
            for j in 0..count {
                let id = ids[at + j];
                b[3 + j * 2] = (id & 0xFF) as u8;
                b[4 + j * 2] = ((id >> 8) & 0xFF) as u8;
                let ch = 3 + MULTI_UPDATE_LAMPS * 2 + j * 4;
                let c = colors[at + j];
                b[ch] = c.r;
                b[ch + 1] = c.g;
                b[ch + 2] = c.b;
                b[ch + 3] = intensity as u8;
            }
            if !set_feature(self.handle, &b) {
                break;
            }
            at += MULTI_UPDATE_LAMPS;
        }
    }
}

impl Drop for LampArray {
    fn drop(&mut self) {
        if self.handle != INVALID {
            close(self.handle);
            self.handle = INVALID;
        }
    }
}

// ---------------------------------------------------------------- PerKeyLighting

struct PkState {
    shown: Vec<Rgb>, // HID lighting has no colour readback, so what we last wrote is all we know
    backlight: i32,
    held: bool, // the device is off its own animations and showing ours
}

/// A per-key keyboard driven over HID, presented to the rest of the app as an ordinary lighting device with one "zone" per lamp.
/// Everything downstream (selection, painting, the effect frames, the drawing) already works in zone indices and needs no change; the
/// keyboard page just has 100-odd of them instead of four.
pub struct PerKeyLighting {
    lamps: LampArray,
    ids: Vec<i32>,
    leader: Vec<i32>, // lamp whose colour each lamp copies; -1 paints its own (KeyboardLayouts.Followers)
    s: Mutex<PkState>,
}

impl PerKeyLighting {
    pub fn new(la: LampArray, leader: Option<Vec<i32>>) -> PerKeyLighting {
        let n = la.lamp_count;
        // Off, not white. A LampArray cannot be read back, so whatever we put here is invented, and white is the loudest possible
        // invention. It also does not stay local: the saved string is shorter than the lamp count coming from a four-zone string, so
        // init_light falls back to get_colors() and saves this array as the user's colours. Black asserts nothing, and it is what "I
        // have not set this key" should look like.
        let leader = match leader {
            Some(l) if l.len() == n => l,
            _ => vec![-1; n],
        };
        // Not taken here: the first paint takes it. Constructing this to describe the keyboard (the support report, a probe-only
        // start) used to switch the keyboard off its own lighting and never give it back.
        PerKeyLighting {
            ids: (0..n as i32).collect(),
            leader,
            s: Mutex::new(PkState { shown: vec![Rgb::new(0, 0, 0); n], backlight: 0x80 | 100, held: false }),
            lamps: la,
        }
    }

    pub fn device(&self) -> &LampArray {
        &self.lamps
    }

    fn g(&self) -> std::sync::MutexGuard<'_, PkState> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hold(&self, st: &mut PkState) {
        if st.held {
            return;
        }
        self.lamps.take_over(true);
        st.held = true;
    }

    fn paint(&self, st: &mut PkState) {
        self.hold(st);
        if st.backlight & 0x80 == 0 {
            self.lamps.set_all(Rgb::new(0, 0, 0), 0);
            return;
        }
        // Lamps no drawn key owns (the spacebar's other four LEDs, the second LED of wide keys, the keys HP adds beside the numpad)
        // copy the key they sit under or beside. Painted black they read as dead keys.
        let c: Vec<Rgb> = (0..st.shown.len()).map(|i| st.shown[if self.leader[i] >= 0 { self.leader[i] as usize } else { i }]).collect();
        self.lamps.set_lamps(&self.ids, &c, (st.backlight & 0x7F) * 255 / 100);
    }
}

impl Drop for PerKeyLighting {
    fn drop(&mut self) {
        self.release();
    }
}

impl Lighting for PerKeyLighting {
    /// C# `BuildLayout`: the standard drawing with each key bound to the lamp the device says sits under it.
    fn drawing(&self) -> Vec<crate::ui::keyboard::KeyDef> {
        let mut keys = crate::ui::keyboard::build(self.numpad(), self.zones());
        crate::ui::keyboard::bind_lamps(&mut keys, &self.lamps);
        keys
    }
    fn kind(&self) -> LightKind {
        LightKind::PerKey
    }
    fn zones(&self) -> usize {
        self.lamps.lamp_count
    }
    fn inert(&self) -> bool {
        false
    }
    fn numpad(&self) -> bool {
        self.lamps.lamp_count > 90
    }
    fn describe(&self) -> String {
        format!("{} keys", self.lamps.lamp_count)
    }
    fn get_colors(&self) -> Result<Vec<Rgb>> {
        Ok(self.g().shown.clone())
    }
    fn set_colors(&self, c: &[Rgb]) -> Result<()> {
        let mut st = self.g();
        for i in 0..st.shown.len().min(c.len()) {
            st.shown[i] = c[i];
        }
        self.paint(&mut st);
        Ok(())
    }
    fn get_backlight(&self) -> Result<i32> {
        Ok(self.g().backlight)
    }
    fn set_backlight(&self, on: bool, level: i32) -> Result<()> {
        let mut st = self.g();
        st.backlight = level.clamp(0, 100) | if on { 0x80 } else { 0 };
        self.paint(&mut st);
        Ok(())
    }
    fn is_per_key(&self) -> bool {
        true
    }
    /// Hand the keyboard back to its own animations. Taking it was never undone: the keyboard stayed in host mode on our last colours
    /// after Ohman quit or was uninstalled, and OMEN Gaming Hub could not change it back. The next write takes it again.
    fn release(&self) {
        let mut st = self.g();
        if !st.held {
            return;
        }
        self.lamps.take_over(false);
        st.held = false;
    }
}

