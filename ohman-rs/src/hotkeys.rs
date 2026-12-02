// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Hotkeys.cs: the global hotkeys as data. Which actions there are, what each is bound to unless the owner says otherwise, and
// how a binding reads and writes as text ("Ctrl+Alt+E"), so the settings file can carry the owner's own and the panel can draw them.
//
// PORT-NOTE: registering the hotkeys with Windows (RegisterHotKey, the message window) is not here: that is Ui.cs and comes with the
// rest of item 7a. This file is only the data and the text format.
// PORT-NOTE: C# `Hotkey.FromKey(Key, ModifierKeys)` takes WPF types. Here it is `Hotkey::from_vk(vk, mods)`: the UI turns whatever
// key event it gets into a Windows virtual-key code and the modifier bits (ALT/CTRL/SHIFT/WIN below).
// PORT-NOTE: C# falls back on WPF's `Key` enum for key names it has no friendly name for. The names WPF gives to the common keys
// (numpad, OEM punctuation, media keys) are in `wpf_name` below; a virtual key with no name at all reads as "0xNN".
// PORT-NOTE: `HOTKEY_COUNT` / `HOTKEY_KEYS` live in engine/settings.rs (the state file needs them); they are re-exported here.

use std::collections::HashMap;
use std::fmt;

pub use crate::engine::settings::{HOTKEY_COUNT, HOTKEY_KEYS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    Eco = 0,
    Balanced = 1,
    Performance = 2,
    MaxFan = 3,
    Cycle = 4,
    Benchmark = 5,
}

// ---------------------------------------------------------------- Win32

#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "MapVirtualKeyExW"]
    fn MapVirtualKeyExHk(code: u32, map_type: u32, hkl: isize) -> u32;
    #[link_name = "ToUnicodeEx"]
    fn ToUnicodeExHk(vk: u32, scan: u32, state: *const u8, buf: *mut u16, size: i32, flags: u32, hkl: isize) -> i32;
}

// ---------------------------------------------------------------- Hotkey

/// One binding: RegisterHotKey's modifier bits and a virtual key. Vk 0 is "none".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

pub const ALT: u32 = 1;
pub const CTRL: u32 = 2;
pub const SHIFT: u32 = 4;
pub const WIN: u32 = 8;

fn is_function_key(vk: u32) -> bool {
    (0x70..=0x87).contains(&vk)
}

impl Hotkey {
    pub const NONE: Hotkey = Hotkey { mods: 0, vk: 0 };

    pub fn new(mods: u32, vk: u32) -> Hotkey {
        Hotkey { mods, vk }
    }

    pub fn is_empty(&self) -> bool {
        self.vk == 0
    }

    pub fn same(&self, o: &Hotkey) -> bool {
        self.mods == o.mods && self.vk == o.vk
    }

    /// Fit to be global: a modifier held, or a function key on its own. A bare letter would take that letter away from every
    /// program on the machine.
    pub fn valid(&self) -> bool {
        self.vk != 0 && (self.mods != 0 || is_function_key(self.vk))
    }

    /// Windows sends AltGr as Ctrl+Alt, so a Ctrl+Alt binding on a key AltGr types a letter with takes that letter away: Ctrl+Alt+E
    /// ate every Polish "ę" and switched to Eco instead. True when this layout types a character with the combination pressed
    /// through AltGr. `layout` is an HKL (GetKeyboardLayout).
    pub fn types_character(&self, layout: isize) -> bool {
        if (self.mods & (CTRL | ALT)) != (CTRL | ALT) || (self.mods & WIN) != 0 || self.vk == 0 {
            return false;
        }
        let mut state = [0u8; 256];
        // AltGr: Ctrl, left Ctrl, Alt, right Alt
        state[0x11] = 0x80;
        state[0xA2] = 0x80;
        state[0x12] = 0x80;
        state[0xA5] = 0x80;
        if (self.mods & SHIFT) != 0 {
            state[0x10] = 0x80;
            state[0xA0] = 0x80;
        }
        let mut buf = [0u16; 8];
        // Flag 4: leave the keyboard's dead-key state alone, so asking does not change what gets typed next.
        let r = unsafe {
            let scan = MapVirtualKeyExHk(self.vk, 0, layout);
            ToUnicodeExHk(self.vk, scan, state.as_ptr(), buf.as_mut_ptr(), buf.len() as i32, 4, layout)
        };
        r < 0 || (r > 0 && buf[0] >= 0x20) // r < 0 is a dead key: AltGr starts a character
    }

    /// The parts, for drawing as key caps: {"Ctrl", "Alt", "E"}.
    pub fn parts(&self) -> Vec<String> {
        if self.is_empty() {
            return Vec::new();
        }
        self.to_string().split('+').map(|s| s.to_string()).collect()
    }

    pub fn key_name(vk: u32) -> String {
        if (b'A' as u32..=b'Z' as u32).contains(&vk) || (b'0' as u32..=b'9' as u32).contains(&vk) {
            return (vk as u8 as char).to_string();
        }
        if is_function_key(vk) {
            return format!("F{}", vk - 0x6F);
        }
        match vk {
            0x20 => return "Space".to_string(),
            0x1B => return "Esc".to_string(),
            0x0D => return "Enter".to_string(),
            0x09 => return "Tab".to_string(),
            0x21 => return "PageUp".to_string(),
            0x22 => return "PageDown".to_string(),
            0x23 => return "End".to_string(),
            0x24 => return "Home".to_string(),
            0x25 => return "Left".to_string(),
            0x26 => return "Up".to_string(),
            0x27 => return "Right".to_string(),
            0x28 => return "Down".to_string(),
            0x2D => return "Insert".to_string(),
            0x2E => return "Delete".to_string(),
            0x2C => return "PrintScreen".to_string(),
            0x91 => return "ScrollLock".to_string(),
            0x13 => return "Pause".to_string(),
            _ => {}
        }
        match wpf_name(vk) {
            Some(n) => n.to_string(),
            None => format!("0x{vk:02X}"),
        }
    }

    /// "" is a valid, empty binding (Some(NONE)); None means the text could not be read.
    pub fn try_parse(s: &str) -> Option<Hotkey> {
        if s.is_empty() {
            return Some(Hotkey::NONE);
        }
        let mut mods = 0u32;
        let mut vk = 0u32;
        for raw in s.split('+') {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            let u = t.to_uppercase();
            let uc: Vec<char> = u.chars().collect();
            if u == "CTRL" || u == "CONTROL" {
                mods |= CTRL;
            } else if u == "ALT" {
                mods |= ALT;
            } else if u == "SHIFT" {
                mods |= SHIFT;
            } else if u == "WIN" || u == "WINDOWS" {
                mods |= WIN;
            } else if uc.len() == 1 && uc[0].is_alphanumeric() {
                vk = uc[0] as u32;
            } else if uc.len() >= 2 && uc[0] == 'F' && uc[1].is_ascii_digit() {
                if let Ok(n) = u[1..].trim().parse::<u32>() {
                    if (1..=24).contains(&n) {
                        vk = 0x6F + n;
                    }
                }
            } else {
                // The reverse of key_name: a friendly name first, then WPF's own key names.
                for c in 0..256u32 {
                    if Hotkey::key_name(c).eq_ignore_ascii_case(t) {
                        vk = c;
                        break;
                    }
                }
                if vk == 0 {
                    if let Some((_, v)) = WPF_ALIASES.iter().find(|(n, _)| n.eq_ignore_ascii_case(t)) {
                        vk = *v;
                    }
                }
            }
        }
        if vk == 0 {
            return None;
        }
        Some(Hotkey::new(mods, vk))
    }

    /// From a key event: the modifiers held and the key under them. None while only a modifier is down, which is the state between
    /// pressing Ctrl and pressing the letter.
    pub fn from_vk(vk: u32, held_mods: u32) -> Option<Hotkey> {
        match vk {
            0 | 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 => return None,
            _ => {}
        }
        Some(Hotkey::new(held_mods & (ALT | CTRL | SHIFT | WIN), vk))
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return Ok(());
        }
        if self.mods & CTRL != 0 {
            f.write_str("Ctrl+")?;
        }
        if self.mods & ALT != 0 {
            f.write_str("Alt+")?;
        }
        if self.mods & SHIFT != 0 {
            f.write_str("Shift+")?;
        }
        if self.mods & WIN != 0 {
            f.write_str("Win+")?;
        }
        f.write_str(&Hotkey::key_name(self.vk))
    }
}

/// The names WPF's `Key` enum gives the keys that have no friendly name above (what C# `KeyInterop.KeyFromVirtualKey(vk).ToString()`
/// returns for them).
fn wpf_name(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0x08 => "Back",
        0x0C => "Clear",
        0x14 => "Capital",
        0x29 => "Select",
        0x2A => "Print",
        0x2B => "Execute",
        0x2F => "Help",
        0x5B => "LWin",
        0x5C => "RWin",
        0x5D => "Apps",
        0x5F => "Sleep",
        0x60 => "NumPad0",
        0x61 => "NumPad1",
        0x62 => "NumPad2",
        0x63 => "NumPad3",
        0x64 => "NumPad4",
        0x65 => "NumPad5",
        0x66 => "NumPad6",
        0x67 => "NumPad7",
        0x68 => "NumPad8",
        0x69 => "NumPad9",
        0x6A => "Multiply",
        0x6B => "Add",
        0x6C => "Separator",
        0x6D => "Subtract",
        0x6E => "Decimal",
        0x6F => "Divide",
        0x90 => "NumLock",
        0xA6 => "BrowserBack",
        0xA7 => "BrowserForward",
        0xA8 => "BrowserRefresh",
        0xA9 => "BrowserStop",
        0xAA => "BrowserSearch",
        0xAB => "BrowserFavorites",
        0xAC => "BrowserHome",
        0xAD => "VolumeMute",
        0xAE => "VolumeDown",
        0xAF => "VolumeUp",
        0xB0 => "MediaNextTrack",
        0xB1 => "MediaPreviousTrack",
        0xB2 => "MediaStop",
        0xB3 => "MediaPlayPause",
        0xB4 => "LaunchMail",
        0xB5 => "SelectMedia",
        0xB6 => "LaunchApplication1",
        0xB7 => "LaunchApplication2",
        0xBA => "OemSemicolon",
        0xBB => "OemPlus",
        0xBC => "OemComma",
        0xBD => "OemMinus",
        0xBE => "OemPeriod",
        0xBF => "OemQuestion",
        0xC0 => "OemTilde",
        0xDB => "OemOpenBrackets",
        0xDC => "OemPipe",
        0xDD => "OemCloseBrackets",
        0xDE => "OemQuotes",
        0xDF => "Oem8",
        0xE2 => "OemBackslash",
        _ => return None,
    })
}

/// WPF `Key` names that are second names for a key `key_name` already spells another way: accepted when reading a binding.
const WPF_ALIASES: [(&str, u32); 8] = [
    ("Return", 0x0D),
    ("Escape", 0x1B),
    ("Next", 0x22),
    ("Prior", 0x21),
    ("Snapshot", 0x2C),
    ("Scroll", 0x91),
    ("CapsLock", 0x14),
    ("Del", 0x2E),
];

// ---------------------------------------------------------------- HotkeyTable

/// The six actions, their labels, their settings keys and their defaults, in HotkeyAction order. Opening the panel is the OMEN key's
/// job and the tray's, not a shortcut's.
pub struct HotkeyTable;

impl HotkeyTable {
    pub const COUNT: usize = HOTKEY_COUNT;
    pub const NAMES: [&'static str; HOTKEY_COUNT] = ["Eco", "Balanced", "Performance", "Max fan", "Cycle modes", "Benchmark"];
    pub const KEYS: [&'static str; HOTKEY_COUNT] = HOTKEY_KEYS;

    fn ctrl_alt(c: char) -> Hotkey {
        Hotkey::new(CTRL | ALT, c as u32)
    }

    pub fn defaults() -> [Hotkey; HOTKEY_COUNT] {
        [
            HotkeyTable::ctrl_alt('E'),
            HotkeyTable::ctrl_alt('B'),
            HotkeyTable::ctrl_alt('P'),
            HotkeyTable::ctrl_alt('M'),
            Hotkey::new(SHIFT, 0x7A), // Shift+F11, next to the OMEN key. Not F12: Windows reserves it for the debugger
            HotkeyTable::ctrl_alt('R'), // start a benchmark from inside the game, and stop one; R for run
        ]
    }

    /// The line under the Hotkeys row, grouped by modifier set: "Ctrl+Alt: E/B/P modes, M max fan · Shift+F11 cycles". Four
    /// shortcuts that share Ctrl+Alt are one entry that way rather than a line each.
    /// `omen_key`: what the OMEN key (Fn+F12) does, worded for this line, or None. It is set on the row above and is not one of the
    /// bindings here, but it belongs in the list of keys that do things.
    pub fn summary(b: &[Hotkey], omen_key: Option<&str>) -> String {
        let mut order: Vec<u32> = Vec::new();
        let mut items: HashMap<u32, Vec<String>> = HashMap::new();
        let mut add = |mods: u32, text: String| {
            if !items.contains_key(&mods) {
                items.insert(mods, Vec::new());
                order.push(mods);
            }
            if let Some(v) = items.get_mut(&mods) {
                v.push(text);
            }
        };
        let (e, m, p) = (b[0], b[1], b[2]);
        let folded = !e.is_empty()
            && !m.is_empty()
            && !p.is_empty()
            && e.mods == m.mods
            && m.mods == p.mods
            && Hotkey::key_name(e.vk).chars().count() == 1
            && Hotkey::key_name(m.vk).chars().count() == 1
            && Hotkey::key_name(p.vk).chars().count() == 1;
        if folded {
            add(e.mods, format!("{}/{}/{} modes", Hotkey::key_name(e.vk), Hotkey::key_name(m.vk), Hotkey::key_name(p.vk)));
        } else {
            if !e.is_empty() {
                add(e.mods, format!("{} eco", Hotkey::key_name(e.vk)));
            }
            if !m.is_empty() {
                add(m.mods, format!("{} balanced", Hotkey::key_name(m.vk)));
            }
            if !p.is_empty() {
                add(p.mods, format!("{} performance", Hotkey::key_name(p.vk)));
            }
        }
        if !b[3].is_empty() {
            add(b[3].mods, format!("{} max fan", Hotkey::key_name(b[3].vk)));
        }
        if !b[4].is_empty() {
            add(b[4].mods, format!("{} cycles", Hotkey::key_name(b[4].vk)));
        }
        if !b[5].is_empty() {
            add(b[5].mods, format!("{} benchmark", Hotkey::key_name(b[5].vk)));
        }
        if let Some(o) = omen_key {
            add(u32::MAX, o.to_string());
        }
        if order.is_empty() {
            return "No shortcuts set".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        for mods in &order {
            let list_items = &items[mods];
            if *mods == u32::MAX {
                parts.push(format!("Fn+F12 {}", list_items[0]));
                continue;
            }
            let mut prefix = Hotkey::new(*mods, 'X' as u32).to_string();
            prefix.pop(); // "Ctrl+Alt+" or ""
            let list = list_items.join(", ");
            // One item keeps its modifiers attached ("Shift+F11 cycles"); several share them once ("Ctrl+Alt: E/B/P modes, ...").
            parts.push(if prefix.is_empty() {
                list
            } else if list_items.len() == 1 {
                format!("{prefix}{list}")
            } else {
                format!("{}: {}", &prefix[..prefix.len() - 1], list)
            });
        }
        parts.join(" · ")
    }
}
