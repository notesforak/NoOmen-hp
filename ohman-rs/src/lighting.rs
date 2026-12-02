// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Lighting.cs: keyboard lighting.
// HP laptops expose the keyboard backlight through the same BIOS mailbox as the performance controls, under a second command id
// (0x20009). Zone colours sit in a 128-byte table, brightness/backlight in one byte whose bit 7 is the "on" flag. Which keyboard a
// model has comes from the performance mailbox (0x20008 / 0x2B). Layout from OMEN Gaming Hub's own lighting module
// (HP.Omen.Background.FourZone), cross-checked with OmenMon.

use crate::bios::CMD_DEFAULT;
use crate::hardware::Hardware;
use crate::log;
use anyhow::{Result, anyhow};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightKind {
    None = 0,
    Zones = 1,
    PerKey = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }
    pub fn hex(&self) -> String {
        format!("{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
    pub fn try_parse(s: &str) -> Option<Rgb> {
        if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        Some(Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }
    /// Hue 0..360 at full saturation and value.
    pub fn from_hue(h: f64) -> Rgb {
        let h = ((h % 360.0) + 360.0) % 360.0;
        let x = 1.0 - ((h / 60.0) % 2.0 - 1.0).abs();
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        if h < 60.0 {
            r = 1.0;
            g = x;
        } else if h < 120.0 {
            r = x;
            g = 1.0;
        } else if h < 180.0 {
            g = 1.0;
            b = x;
        } else if h < 240.0 {
            g = x;
            b = 1.0;
        } else if h < 300.0 {
            r = x;
            b = 1.0;
        } else {
            r = 1.0;
            b = x;
        }
        Rgb::new(to_byte(r * 255.0), to_byte(g * 255.0), to_byte(b * 255.0))
    }
    pub fn from_hsv(h: f64, sat: f64, val: f64) -> Rgb {
        let h = ((h % 360.0) + 360.0) % 360.0;
        let sat = sat.clamp(0.0, 1.0);
        let val = val.clamp(0.0, 1.0);
        let c = val * sat;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let m = val - c;
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        if h < 60.0 {
            r = c;
            g = x;
        } else if h < 120.0 {
            r = x;
            g = c;
        } else if h < 180.0 {
            g = c;
            b = x;
        } else if h < 240.0 {
            g = x;
            b = c;
        } else if h < 300.0 {
            r = x;
            b = c;
        } else {
            r = c;
            b = x;
        }
        Rgb::new(to_byte((r + m) * 255.0), to_byte((g + m) * 255.0), to_byte((b + m) * 255.0))
    }
    /// (hue, saturation, value)
    pub fn to_hsv(&self) -> (f64, f64, f64) {
        let (r, g, b) = (self.r as f64 / 255.0, self.g as f64 / 255.0, self.b as f64 / 255.0);
        let max = r.max(g.max(b));
        let min = r.min(g.min(b));
        let d = max - min;
        let sat = if max <= 0.0 { 0.0 } else { d / max };
        (self.hue(), sat, max)
    }
    pub fn scale(&self, f: f64) -> Rgb {
        let f = f.clamp(0.0, 1.0);
        Rgb::new(to_byte(self.r as f64 * f), to_byte(self.g as f64 * f), to_byte(self.b as f64 * f))
    }
    pub fn hue(&self) -> f64 {
        let (r, g, b) = (self.r as f64 / 255.0, self.g as f64 / 255.0, self.b as f64 / 255.0);
        let max = r.max(g.max(b));
        let min = r.min(g.min(b));
        let d = max - min;
        if d < 1e-6 {
            return 0.0;
        }
        let h = if max == r {
            ((g - b) / d) % 6.0
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        ((h * 60.0) + 360.0) % 360.0
    }
}

/// C# `(byte)Math.Round(x)`: banker's rounding.
fn to_byte(x: f64) -> u8 {
    x.round_ties_even().clamp(0.0, 255.0) as u8
}

pub trait Lighting: Send + Sync {
    fn kind(&self) -> LightKind;
    /// Addressable colour groups (1 or 4 on HP firmware).
    fn zones(&self) -> usize;
    /// The firmware answers every lighting call but does not drive this keyboard. True on the per-key boards: they keep the
    /// four-zone colour table and the backlight byte, both of which change nothing on the hardware. Colours there need the
    /// keyboard's own USB HID interface.
    fn inert(&self) -> bool;
    /// Layout hint for the drawing.
    fn numpad(&self) -> bool;
    /// "4 zones", "1 zone", "per-key", "white backlight"
    fn describe(&self) -> String;
    /// C# `(Light as BiosLighting).WhiteOnly`: a single-colour white backlight, nothing to set.
    fn white_only(&self) -> bool {
        false
    }
    fn get_colors(&self) -> Result<Vec<Rgb>>;
    fn set_colors(&self, zones: &[Rgb]) -> Result<()>;
    /// Backlight byte: bit 7 = on, low bits = level 0..100 (OGH itself only ever writes 100).
    fn get_backlight(&self) -> Result<i32>;
    fn set_backlight(&self, on: bool, level: i32) -> Result<()>;
    /// C# `Light is BiosLighting`.
    fn is_bios(&self) -> bool {
        false
    }
    /// C# `Light is McuKeyboardLighting` (item 6b).
    fn is_mcu(&self) -> bool {
        false
    }
    /// C# `Light is PerKeyLighting` (item 6b).
    fn is_per_key(&self) -> bool {
        false
    }
    /// C# `PerKeyLighting.Release` / `McuKeyboardLighting.Release`: hand the keyboard back. Nothing to do for the firmware paths.
    fn release(&self) {}
    /// C# `McuKeyboardLighting.OldLeaders`: for each key, the key whose colour it took before it was drawn on its own.
    fn old_leaders(&self) -> Vec<i32> {
        Vec::new()
    }
    /// C# `BuildLayout()` (Ui.cs): the drawn keyboard for this machine. Four zones come from the layout itself; a per-key board
    /// overrides this (LampArray binding, or its own Primax table). A fresh list per call: each view owns its keys.
    fn drawing(&self) -> Vec<crate::ui::keyboard::KeyDef> {
        crate::ui::keyboard::build(self.numpad(), self.zones())
    }
}

// ---------- the firmware path ----------
pub const CMD: u32 = 0x20009; // WMI_CMD_LED_LIGHTING_CONTROL in OGH
pub const OP_KBD_TYPE: u32 = 0x2B; // under 0x20008: out4 [0] = keyboard type
pub const OP_PLATFORM_INFO: u32 = 0x01; // legacy models: out128 [0] bit 0 = lighting supported
pub const OP_COLOR_GET: u32 = 0x02;
pub const OP_COLOR_SET: u32 = 0x03;
pub const OP_LIGHT_GET: u32 = 0x04;
pub const OP_LIGHT_SET: u32 = 0x05;
pub const COLOR_OFFSET: usize = 25; // zone i = bytes 25+3i .. 27+3i (R, G, B)
pub const ON_FLAG: i32 = 0x80;

/// The firmware path: 0x20008/0x2B for the keyboard type, 0x20009 for colours and backlight.
pub struct BiosLighting {
    bios: Arc<dyn Hardware>,
    /// keyboard type byte (OGH NbKeyboardLightingType): 0 none, 1/2 four zones (with/without numpad), 3 per-key RGB, 4/5 one zone
    pub kbd_type: i32,
    kind: LightKind,
    zones: usize,
    /// The firmware's answers match a single-colour white backlight: there is no colour to set, and on 88F8 the 0x20009
    /// backlight byte did not move the light either (Fn does it in firmware).
    white_only: bool,
}

fn join(c: &[Rgb]) -> String {
    c.iter().map(|x| x.hex()).collect::<Vec<_>>().join(",")
}

impl BiosLighting {
    /// Asks the firmware what keyboard this is. Read-only. None when there is nothing to control.
    pub fn detect(bios: Arc<dyn Hardware>) -> Option<BiosLighting> {
        // Two independent questions: 0x20009/0x01 bit 0 says whether this keyboard has a controllable backlight at all (OmenMon's
        // HasBacklight(), OpenRGB's isLightingSupported(): both ignore the BIOS return code). 0x2B is the keyboard layout, and
        // both projects fall back to 0 ("standard") when the call fails.
        let mut declared = false;
        let (mut sup0, mut sup1) = (-1i32, -1i32); // the whole first two bytes, for white_only below
        match bios.call_cmd(CMD, OP_PLATFORM_INFO, &[], 128) {
            Ok(d) => {
                if !d.is_empty() {
                    declared = (d[0] & 1) != 0;
                    sup0 = d[0] as i32;
                }
                if d.len() > 1 {
                    sup1 = d[1] as i32;
                }
            }
            Err(e) => log::write(&format!("lighting support probe: {e}")),
        }

        let mut typ = 0i32; // what both reference implementations assume on failure
        let mut type_answered = false; // 0 the firmware said, not 0 because it refused (8574)
        match bios.call_cmd(CMD_DEFAULT, OP_KBD_TYPE, &[], 4) {
            Ok(d) => {
                if !d.is_empty() {
                    typ = d[0] as i8 as i32;
                    type_answered = true;
                }
            }
            Err(e) => log::write(&format!("keyboard type query: {e}; assuming standard layout")),
        }
        if typ < 0 {
            typ = 0; // -1 arrives as 0xFF and means the same thing as 0 here
        }

        // Type 3 keeps the four-zone table and the backlight byte, and neither does anything: reported by three separate owners
        // (OMEN 17-ck, board 88FE, Transcend 16) and confirmed by OmenMon's maintainer. The real interface is the keyboard's own
        // USB HID device (docs/research.md, "Per-key keyboards").
        let (kind, zones) = if typ == 3 {
            (LightKind::PerKey, 4)
        } else if typ == 4 || typ == 5 {
            (LightKind::Zones, 1)
        } else {
            (LightKind::Zones, 4) // 0 standard, 1 numpad, 2 tenkeyless: all four-zone boards
        };
        let mut l = BiosLighting { bios, kbd_type: typ, kind, zones, white_only: false };

        // The colour table is the final word in both directions: a board with no lighting has to actually answer. A board that
        // answers while declaring nothing plainly has lighting: board 8574 returns rc 3 for every 0x20008 command and still
        // answers 0x20009.
        let probe: Result<(Vec<Rgb>, i32)> = (|| {
            let c = l.get_colors()?;
            let b = l.get_backlight()?;
            Ok((c, b))
        })();
        match probe {
            Ok((c, b)) => {
                // White-only backlights, from every report that has the support bytes, the layout byte and an owner saying what
                // the keyboard is:
                //   support 01 00, colour table byte 0 = 00 and black: 88F8, 8BB1, 8DCD (white, owners), 8A26
                //   support byte 0 = 06 (bit 0 clear) with type 0:     878A (#46), 88ED, 8E10, 8E5C, 8DD0 (white, owners)
                // Every RGB or per-key board reports 03, 07 or 0F with a non-zero second byte and 03 at byte 0 of the colour
                // table. Type must have been answered: 8574 refuses all of 0x20008 and its layout is unknown, not standard.
                // Its own step: a failed extra read only means "not known to be white", never "no keyboard at all".
                match l.table() {
                    Ok(t) => {
                        let black = c.iter().all(|x| x.r == 0 && x.g == 0 && x.b == 0);
                        let t0 = t[0] as i32; // OmenMon's ColorTable.ZoneCount; 03 on every RGB board seen
                        l.white_only = type_answered && typ == 0 && ((sup0 == 0x01 && sup1 == 0 && t0 == 0 && black) || sup0 == 0x06);
                    }
                    Err(e) => log::write(&format!("keyboard lighting: white-only check skipped: {e}")),
                }
                // Open question, deliberately not guessed at (see Lighting.cs): a veto on "support bit 0, standard layout, black,
                // backlight off" would re-break board 8574. The support report records the bit for every reporter.
                let sup = if sup0 < 0 {
                    "--".to_string()
                } else {
                    format!("{:02X} {}", sup0, if sup1 < 0 { "--".to_string() } else { format!("{:02X}", sup1) })
                };
                log::write(&format!(
                    "keyboard lighting: type {} -> {}, firmware {} ({}), colours {}, backlight 0x{:02X}",
                    typ,
                    l.describe(),
                    if declared { "declares support" } else { "declares no support" },
                    sup,
                    join(&c),
                    b
                ));
            }
            Err(e) => {
                log::write(&format!(
                    "keyboard lighting: none (type {}, support bit {}, colour table: {})",
                    typ,
                    if declared { "1" } else { "0" },
                    e
                ));
                return None;
            }
        }
        if l.kind == LightKind::PerKey {
            log::write("keyboard lighting: type 3 (per-key). The firmware interface answers but drives nothing on these boards; colours are left to Windows Dynamic Lighting.");
        }
        Some(l)
    }

    fn table(&self) -> Result<Vec<u8>> {
        let d = self.bios.call_cmd(CMD, OP_COLOR_GET, &[0], 128)?;
        if d.len() < COLOR_OFFSET + 3 * self.zones {
            return Err(anyhow!("short colour table ({} bytes)", d.len()));
        }
        Ok(d)
    }
}

impl Lighting for BiosLighting {
    fn is_bios(&self) -> bool {
        true
    }
    fn kind(&self) -> LightKind {
        self.kind
    }
    fn zones(&self) -> usize {
        self.zones
    }
    fn inert(&self) -> bool {
        self.kind == LightKind::PerKey
    }
    fn numpad(&self) -> bool {
        self.kbd_type == 1 || self.kbd_type == 4
    }
    fn describe(&self) -> String {
        if self.white_only {
            "white backlight".to_string()
        } else if self.kind == LightKind::PerKey {
            "per-key".to_string()
        } else if self.zones == 1 {
            "1 zone".to_string()
        } else {
            format!("{} zones", self.zones)
        }
    }
    fn white_only(&self) -> bool {
        self.white_only
    }

    fn get_colors(&self) -> Result<Vec<Rgb>> {
        let d = self.table()?;
        Ok((0..self.zones).map(|i| Rgb::new(d[COLOR_OFFSET + 3 * i], d[COLOR_OFFSET + 3 * i + 1], d[COLOR_OFFSET + 3 * i + 2])).collect())
    }

    fn set_colors(&self, c: &[Rgb]) -> Result<()> {
        let d = self.table()?; // read-modify-write, exactly as OGH does; bytes 0..24 are left alone
        let mut buf = [0u8; 128];
        let n = d.len().min(128);
        buf[..n].copy_from_slice(&d[..n]);
        for i in 0..self.zones.min(c.len()) {
            buf[COLOR_OFFSET + 3 * i] = c[i].r;
            buf[COLOR_OFFSET + 3 * i + 1] = c[i].g;
            buf[COLOR_OFFSET + 3 * i + 2] = c[i].b;
        }
        self.bios.call_cmd(CMD, OP_COLOR_SET, &buf, 4)?;
        Ok(())
    }

    fn get_backlight(&self) -> Result<i32> {
        let d = self.bios.call_cmd(CMD, OP_LIGHT_GET, &[0], 128)?;
        Ok(if d.is_empty() { -1 } else { d[0] as i32 })
    }

    fn set_backlight(&self, on: bool, level: i32) -> Result<()> {
        let v = level.clamp(0, 100) | if on { ON_FLAG } else { 0 }; // OGH writes 0xE4 (on) / 0x64 (off)
        self.bios.call_cmd(CMD, OP_LIGHT_SET, &[v as u8, 0, 0, 0], 4)?;
        Ok(())
    }
}

// ---------- simulated keyboard for the preview build ----------
pub struct DemoLighting {
    // Zone ids are HP's (0 right, 1 middle, 2 left, 3 WASD), so written in that order this is a blue ramp running light on the
    // left to deep on the right, with the WASD cluster picked out in near-white.
    s: Mutex<([Rgb; 4], i32)>,
}

impl DemoLighting {
    pub fn new() -> DemoLighting {
        DemoLighting {
            s: Mutex::new(([Rgb::new(0x2E, 0x6B, 0xFF), Rgb::new(0x33, 0xA5, 0xE6), Rgb::new(0x5F, 0xCB, 0xE0), Rgb::new(0xF2, 0xEC, 0xE6)], 0xE4)),
        }
    }
    fn g(&self) -> std::sync::MutexGuard<'_, ([Rgb; 4], i32)> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for DemoLighting {
    fn default() -> Self {
        Self::new()
    }
}

impl Lighting for DemoLighting {
    fn kind(&self) -> LightKind {
        LightKind::Zones
    }
    fn zones(&self) -> usize {
        4
    }
    fn inert(&self) -> bool {
        false
    }
    fn numpad(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "4 zones".to_string()
    }
    fn get_colors(&self) -> Result<Vec<Rgb>> {
        Ok(self.g().0.to_vec())
    }
    fn set_colors(&self, c: &[Rgb]) -> Result<()> {
        let mut g = self.g();
        for i in 0..4.min(c.len()) {
            g.0[i] = c[i];
        }
        Ok(())
    }
    fn get_backlight(&self) -> Result<i32> {
        Ok(self.g().1)
    }
    fn set_backlight(&self, on: bool, level: i32) -> Result<()> {
        self.g().1 = level.clamp(0, 100) | if on { 0x80 } else { 0 };
        Ok(())
    }
}

// ---------- Windows Dynamic Lighting ----------
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key: isize, sub: *const u16, options: u32, sam: u32, out: *mut isize) -> i32;
    fn RegQueryValueExW(key: isize, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    fn RegCreateKeyExW(
        key: isize,
        sub: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam: u32,
        security: *const c_void,
        out: *mut isize,
        disposition: *mut u32,
    ) -> i32;
    fn RegSetValueExW(key: isize, name: *const u16, reserved: u32, kind: u32, data: *const u8, len: u32) -> i32;
    fn RegEnumKeyExW(
        key: isize,
        index: u32,
        name: *mut u16,
        name_len: *mut u32,
        reserved: *mut u32,
        class: *mut u16,
        class_len: *mut u32,
        last_write: *mut c_void,
    ) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

const HKCU: isize = 0x8000_0001u32 as i32 as isize;
const KEY_READ: u32 = 0x20019;
const KEY_WRITE: u32 = 0x20006;
const WIN_ROOT: &str = r"Software\Microsoft\Lighting";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// HKCU subkey exists? And its DWORD value (None when the value is missing or not a DWORD).
fn hkcu_dword(subkey: &str, name: &str) -> Option<Option<u32>> {
    let k = wide(subkey);
    let n = wide(name);
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExW(HKCU, k.as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return None;
        }
        let mut kind = 0u32;
        let mut buf = [0u8; 8];
        let mut len = buf.len() as u32;
        let v = if RegQueryValueExW(hk, n.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr(), &mut len) == 0 && kind == 4 && len >= 4 {
            Some(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]))
        } else {
            None
        };
        RegCloseKey(hk);
        Some(v)
    }
}

fn hkcu_subkeys(subkey: &str) -> Vec<String> {
    let k = wide(subkey);
    let mut hk: isize = 0;
    let mut out = Vec::new();
    unsafe {
        if RegOpenKeyExW(HKCU, k.as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return out;
        }
        let mut i = 0u32;
        loop {
            let mut name = [0u16; 512];
            let mut len = name.len() as u32;
            let rc = RegEnumKeyExW(hk, i, name.as_mut_ptr(), &mut len, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if rc != 0 {
                break; // ERROR_NO_MORE_ITEMS or a failure: either way the list ends
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
            i += 1;
        }
        RegCloseKey(hk);
    }
    out
}

fn hkcu_set_dword(subkey: &str, name: &str, v: u32) -> Result<(), String> {
    let k = wide(subkey);
    let n = wide(name);
    let mut hk: isize = 0;
    unsafe {
        let rc = RegCreateKeyExW(HKCU, k.as_ptr(), 0, std::ptr::null(), 0, KEY_WRITE, std::ptr::null(), &mut hk, std::ptr::null_mut());
        if rc != 0 {
            return Err(format!("could not open the key (error {rc})"));
        }
        let bytes = v.to_le_bytes();
        let rc = RegSetValueExW(hk, n.as_ptr(), 0, 4, bytes.as_ptr(), 4);
        RegCloseKey(hk);
        if rc != 0 {
            return Err(format!("could not write the value (error {rc})"));
        }
    }
    Ok(())
}

/// Windows Dynamic Lighting owns the keyboard when its per-device "ambient" switch is on; OGH and Ohman take the keyboard by clearing
/// that switch (the same registry value the Settings toggle writes) and give it back by setting it. Only HP's virtual lighting
/// device (VHF) is touched, never external LampArray peripherals.
pub struct WinLighting;

/// Device interface paths of the LampArray devices that are keyboards, cached: enumerating HID opens every lighting device and is not
/// something `has_control` should do on every call. The registry subkey name is the device interface path without its `\\?\`
/// prefix, so a LampArray path maps straight onto one.
static KEYBOARDS: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// The laptop's own keyboards among the LampArray devices (C# `LampArray.All()` filtered to Kind == Keyboard && Internal).
/// PORT-NOTE: the LampArray enumeration is hid.rs (item 6b). `device_keys` falls back to every VHF entry when no keyboard can be
/// identified, which is exactly what the C# does.
fn lamp_keyboard_paths() -> Vec<String> {
    crate::hid::LampArray::all().into_iter().filter(|la| la.kind == crate::hid::KIND_KEYBOARD && la.is_internal() && !la.path.is_empty()).map(|la| la.path.clone()).collect()
}

fn keyboards() -> Vec<String> {
    let mut g = KEYBOARDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = g.as_ref() {
        return k.clone();
    }
    let r: Vec<String> = lamp_keyboard_paths().into_iter().map(|p| p.strip_prefix(r"\\?\").map(|s| s.to_string()).unwrap_or(p)).collect();
    *g = Some(r.clone());
    r
}

/// Every Dynamic Lighting entry Windows holds for a VHF device, unfiltered. Registry only.
fn all_vhf_keys() -> Vec<String> {
    hkcu_subkeys(&format!(r"{WIN_ROOT}\Devices")).into_iter().filter(|n| n.to_ascii_uppercase().contains("HID_DEVICE_SYSTEM_VHF")).collect()
}

/// The Dynamic Lighting entries this application should take, which is the laptop keyboard and nothing else. Every VHF entry used to
/// be taken, which on an OMEN MAX 16 also took the front light bar away from Windows. The keyboard is matched against every entry,
/// not only the VHF ones: a MAX 16's keyboard is a Darfon USB device and its only VHF entry is the light bar. Falling back to every
/// VHF entry when no keyboard can be identified keeps the old behaviour on any machine this cannot work out.
fn device_keys() -> Vec<String> {
    let vhf = all_vhf_keys();
    let kb = keyboards();
    let all = hkcu_subkeys(&format!(r"{WIN_ROOT}\Devices"));
    let entries = all.len();
    let mine: Vec<String> = all.into_iter().filter(|n| kb.iter().any(|k| k.eq_ignore_ascii_case(n))).collect();
    if mine.is_empty() {
        return vhf;
    }
    if mine.len() != entries {
        log::write(&format!("dynamic lighting: taking {} of {} devices (the keyboard, not the rest)", mine.len(), entries));
    }
    mine
}

impl WinLighting {
    /// True when the laptop's own keyboard has a lighting interface Windows can drive. Reads the cache only: the keyboard page asks
    /// this while it draws, and the enumeration belongs on the engine's thread (`warm`). Unknown reads as no.
    pub fn keyboard_found() -> bool {
        KEYBOARDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|k| !k.is_empty())
    }
    pub fn warm() {
        let _ = keyboards();
    }
    /// Drop the cached HID enumeration: a dock, an undock or an external RGB keyboard changes the device set while Ohman sits in the
    /// tray for days. Hangs off the power-mode events, which is where a dock or a resume already shows up.
    pub fn forget() {
        *KEYBOARDS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    /// True when Windows has a Dynamic Lighting entry for a VHF device (HP's HyperX Lighting driver present). Deliberately
    /// unfiltered: which entry is the keyboard only matters when we go to take one.
    pub fn present() -> bool {
        !all_vhf_keys().is_empty()
    }
    pub fn has_control() -> bool {
        if let Some(Some(0)) = hkcu_dword(WIN_ROOT, "AmbientLightingEnabled") {
            return false;
        }
        for n in device_keys() {
            if let Some(v) = hkcu_dword(&format!(r"{WIN_ROOT}\Devices\{n}"), "AmbientLightingEnabled") {
                if v.unwrap_or(1) != 0 {
                    return true;
                }
            }
        }
        false
    }
    pub fn set_control(windows: bool) {
        for n in device_keys() {
            if let Err(e) = hkcu_set_dword(&format!(r"{WIN_ROOT}\Devices\{n}"), "AmbientLightingEnabled", if windows { 1 } else { 0 }) {
                log::write(&format!("dynamic lighting switch: {e}"));
            }
        }
    }
}

// (lamp_keyboard_paths now uses hid.rs LampArray, item 6b)
