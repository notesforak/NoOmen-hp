// SPDX-License-Identifier: GPL-3.0-or-later
// Port of McuKeyboard.cs: per-key lighting on HP's Primax keyboards (OMEN 17 "Cybug" 0461:4E9A, OMEN 16 "Ralph" 0461:4E9B, and the
// later OMEN 16 / Transcend 16 on 4F03, 4F11 and 4F1E that share Ralph's map), 2021-2024.
//
// These keyboards have no HID LampArray, so Windows Dynamic Lighting cannot drive them. What lights them is HP's own MCU protocol on
// the keyboard's vendor interface (mi_02, usage page FF13), the one OMEN Gaming Hub speaks through McuSDK2. Wire format, as read from
// OGH's assemblies and confirmed on an OMEN 17-ck2013nl (board 8BAD, issue #20, 2026-09-22):
//
//   65-byte output report, report id 0, written with WriteFile; replies come back as 65-byte input reports on the same handle.
//   Packet = [cmd][index][len lo][len hi][60 bytes]. A SET is acked with EC AC at data bytes 4..5 (EC FA = refused); a GET answers
//   with its data from byte 4. Unsolicited key events carry EC BD there and are skipped.
//
//   0x80/01  device info: 4..7 firmware, 8 device type (1 = keyboard)          GET, sent once on open
//   0x83/00  current effect record                                               GET, logged on open
//   0x09/00  {01} lighting on                                                    before the first map
//   0x05/0x06/0x07 x page 0..2   R, G, B channel, 60 LEDs per page, length 0     the static map, nine packets
//
// What is never sent, and cannot be: 0x0A (store to flash) and 0x10 (factory restore, firmware update mode). `guard` refuses everything
// outside the rows above whatever the caller asks. Brightness is done by scaling the colours. Nothing here is persistent.
//
// PORT-NOTE: C# uses FileStream async I/O with timeouts; here the handle is opened overlapped and every wait is a
// WaitForSingleObject with the same 1000 ms limits; a timed-out read stays outstanding (like the C# `pending` task) until the handle
// is closed, which cancels it.
// PORT-NOTE: `McuBoard::Layout()` (the drawing, C# KeyDef) belongs to ui/keyboard.rs (7d); the key data it needs (names, usage, px, py,
// pw, `label_of`) is public here.

use crate::hid;
use crate::lighting::{LightKind, Lighting, Rgb};
use crate::log;
use anyhow::{Result, anyhow};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- key tables

// Entry format: "name usage(hex) slots @x,y,w". Slots are a comma list or a range a-b; x, y, w are the key's rectangle in the JSON.
// Source: HP.Omen.DraxLightingModule.JSON.PerKey.CybugKBKeysGlobalData.json, null slots from NbPerKeyRgbLightingModel.SetNullBytes
// (Cybug branch). Verified on 8BAD, Italian keyboard (see McuKeyboard.cs for the key-by-key notes: 140 = the key right of ']',
// 163/164 = '<>'/Ctrl, 101/107 = AltGr/Menu).
const CYBUG_KEYS: &[&str] = &[
    "P1 00 0,6 @352,125,24", "Esc 29 1,7 @386,125,24", "F1 3A 2,8 @412,125,24", "F2 3B 3,9 @438,125,24", "F3 3C 4,10 @464,125,24", "F4 3D 5,11 @490,125,24", "F5 3E 60,66 @516,125,24", "F6 3F 61,67 @542,125,24", "F7 40 62,68 @568,125,24", "F8 41 63,69 @594,125,24", "F9 42 64,70 @620,125,24", "F10 43 65,71 @646,125,24", "F11 44 120,126 @672,125,24", "F12 45 121,127 @698,125,24", "Power 66 122,128 @724,125,24", "Del 4C 123,129 @750,125,24", "Omen 00 124,130 @782,125,24", "NumPad 00 125,131 @808,125,24", "PrtSc 46 137,143 @834,125,24",
    "P2 00 12 @352,147,24", "Tilde 35 13 @386,147,24", "1 1E 14 @412,147,25", "2 1F 15 @439,147,25", "3 20 16 @466,147,25", "4 21 17 @493,147,25", "5 22 72 @520,147,25", "6 23 73 @547,147,25", "7 24 74 @574,147,25", "8 25 75 @601,147,25", "9 26 76 @628,147,25", "0 27 77 @655,147,25", "Hyphen 2D 132 @682,147,25", "Equal 2E 133 @709,147,25", "Back 2A 134-136 @736,147,38", "Ins 49 150 @782,147,24", "Home 4A 151 @808,147,24", "PageUp 4B 152 @834,147,24",
    "P3 00 18 @352,174,24", "Tab 2B 19,25,31 @386,174,37", "Q 14 20 @425,174,25", "W 1A 21 @452,174,25", "E 08 22 @479,174,25", "R 15 23 @506,174,25", "T 17 78 @533,174,25", "Y 1C 79 @560,174,25", "U 18 80 @587,174,25", "I 0C 81 @614,174,25", "O 12 82 @641,174,25", "P 13 83 @668,174,25", "BracketL 2F 138 @695,174,25", "BracketR 30 139 @722,174,25", "Backslash 31 140 @749,174,25", "Pause 48 153 @782,174,24", "End 4D 154 @808,174,24", "PageDn 4E 155 @834,174,24",
    "P4 00 24 @352,201,24", "Caps 39 26,27 @386,201,44", "A 04 28 @432,201,25", "S 16 29 @459,201,25", "D 07 35 @486,201,25", "F 09 84 @513,201,25", "G 0A 85 @540,201,25", "H 0B 86 @567,201,25", "J 0D 87 @594,201,25", "K 0E 88 @621,201,25", "L 0F 89 @648,201,25", "Semicolon 33 144 @675,201,25", "Quote 34 145 @702,201,25", "Enter 28 146-148 @729,201,44",
    "P5 00 30 @352,228,24", "ShiftL E1 36-38 @386,228,57", "Z 1D 32 @445,228,25", "X 1B 33 @472,228,25", "C 06 34 @499,228,25", "V 19 90 @526,228,25", "B 05 91 @553,228,25", "N 11 92 @580,228,25", "M 10 93 @607,228,25", "Comma 36 94 @634,228,25", "Dot 37 95 @661,228,25", "Slash 38 156 @688,228,25", "ShiftR E5 157-159 @715,228,58", "Up 52 160 @807,228,24",
    "P6 00 42 @352,255,24", "CtrlL E0 43 @386,255,24", "FnL 00 44 @412,255,25", "Win E3 45 @439,255,25", "AltL E2 46 @466,255,25", "Space 2C 96-100 @493,255,172", "AltR E6 101 @667,255,25", "Menu 65 107 @694,255,25", "FnR 00 163 @721,255,25", "CtrlR E4 164 @748,255,25", "Left 50 165 @781,255,24", "Down 51 166 @807,255,24", "Right 4F 167 @833,255,24",
];
const CYBUG_NULL: &str = "39-41,47-59,102-106,108-119,141-142,149,161-162";

// Source: RalphKBKeysGlobalData.json, null slots from StarmadeKBLightingModel.SetNullBytes (the branch OGH takes for Ralph). UNTESTED.
const RALPH_KEYS: &[&str] = &[
    "Esc 29 0,6 @352,125,25", "F1 3A 1,7 @380,125,25", "F2 3B 2,8 @408,125,25", "F3 3C 3,9 @436,125,25", "F4 3D 4,10 @464,125,25", "F5 3E 5,11 @492,125,25", "F6 3F 60,66 @520,125,25", "F7 40 61,67 @548,125,25", "F8 41 62,68 @576,125,25", "F9 42 63,69 @604,125,25", "F10 43 64,70 @632,125,25", "F11 44 65,71 @660,125,25", "F12 45 120,126 @688,125,25", "Power 66 121,127 @716,125,25", "Del 4C 122,128 @744,125,25", "Omen 00 123,129 @777,125,25", "NumPad 00 124,130 @805,125,25", "PrtSc 46 125,131 @833,125,25",
    "Tilde 35 12,18 @352,149,19", "1 1E 13 @374,149,26", "2 1F 14 @403,149,26", "3 20 15 @432,149,26", "4 21 16 @461,149,26", "5 22 17 @490,149,26", "6 23 72 @519,149,26", "7 24 73 @548,149,26", "8 25 74 @577,149,26", "9 26 75 @606,149,26", "0 27 76 @635,149,26", "Hyphen 2D 77 @664,149,26", "Equal 2E 132 @693,149,26", "Back 2A 133-135 @722,149,47", "Ins 49 138,139 @777,149,25", "Home 4A 140,141 @805,149,25", "PageUp 4B 142,143 @833,149,25",
    "Tab 2B 24,25 @352,178,34", "Q 14 19 @389,178,26", "W 1A 20 @418,178,26", "E 08 21 @447,178,26", "R 15 22 @476,178,26", "T 17 23 @505,178,26", "Y 1C 78 @534,178,26", "U 18 79 @563,178,26", "I 0C 80 @592,178,26", "O 12 81 @621,178,26", "P 13 82 @650,178,26", "BracketL 2F 83 @679,178,26", "BracketR 30 150 @708,178,26", "Backslash 31 136,137 @737,178,32", "Pause 48 144,145 @777,178,25", "End 4D 146,147 @805,178,25", "PageDn 4E 148,149 @833,178,25",
    "Caps 39 30-32 @352,207,41", "A 04 26 @396,207,26", "S 16 27 @425,207,26", "D 07 28 @454,207,26", "F 09 29 @483,207,26", "G 0A 84 @512,207,26", "H 0B 85 @541,207,26", "J 0D 86 @570,207,26", "K 0E 87 @599,207,26", "L 0F 88 @628,207,26", "Semicolon 33 89 @657,207,26", "Quote 34 151 @686,207,26", "Enter 28 152-154 @715,207,54",
    "ShiftL E1 36-38 @352,236,55", "Z 1D 33 @410,236,26", "X 1B 34 @439,236,26", "C 06 35 @468,236,26", "V 19 41 @497,236,26", "B 05 90 @526,236,26", "N 11 91 @555,236,26", "M 10 92 @584,236,26", "Comma 36 93 @613,236,26", "Dot 37 94 @642,236,26", "Slash 38 95 @671,236,26", "ShiftR E5 156-158 @700,236,69", "Up 52 159 @805,236,25",
    "CtrlL E0 42 @352,265,26", "FnL 00 43 @381,265,26", "Win E3 44 @410,265,26", "AltL E2 45 @439,265,26", "Space 2C 96-101 @468,265,185", "AltR E6 102 @656,265,26", "Menu 65 103 @685,265,26", "FnR 00 162 @714,265,26", "CtrlR E4 163 @743,265,26", "Left 50 164 @777,265,25", "Down 51 165 @805,265,25", "Right 4F 166 @833,265,25",
];
const RALPH_NULL: &str = "39-40,46-59,104-119,155,160-161";

/// One Primax keyboard model: its PID, how many LED slots its map has, and every physical key in reading order (row by row, left to
/// right) with the slots that light it and where OGH draws it. Slots not listed are the ones OGH forces to 0 (SetNullBytes); they are
/// sent as 0 here too.
pub struct McuBoard {
    pub name: &'static str,
    pub model: &'static str,
    pub pid: u16,
    pub slots: usize,
    pub tested: bool,
    /// Per key, in reading order: its name, HID usage (0 = none), LED slots, and OGH's drawing of it (left edge, row top and width).
    pub names: Vec<String>,
    pub usage: Vec<u16>,
    pub leds: Vec<Vec<usize>>,
    pub px: Vec<i32>,
    pub py: Vec<i32>,
    pub pw: Vec<i32>,
}

static BOARDS: Mutex<Vec<(u16, Arc<McuBoard>)>> = Mutex::new(Vec::new());

fn ranges(s: &str) -> std::result::Result<Vec<usize>, String> {
    let mut r = Vec::new();
    for part in s.split(',') {
        match part.find('-') {
            None => r.push(part.parse::<usize>().map_err(|_| format!("bad number '{part}'"))?),
            Some(d) => {
                let a: usize = part[..d].parse().map_err(|_| format!("bad number '{part}'"))?;
                let b: usize = part[d + 1..].parse().map_err(|_| format!("bad number '{part}'"))?;
                for i in a..=b {
                    r.push(i);
                }
            }
        }
    }
    Ok(r)
}

impl McuBoard {
    /// The board for a Primax PID, or None. A table that fails its own checks is never used.
    pub fn for_pid(pid: u16) -> Option<Arc<McuBoard>> {
        let mut cache = BOARDS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, b)) = cache.iter().find(|(p, _)| *p == pid) {
            return Some(b.clone());
        }
        let built = match pid {
            0x4E9A => Some(McuBoard::new("Cybug", "OMEN 17", pid, 168, true, CYBUG_KEYS, CYBUG_NULL)),
            0x4E9B => Some(McuBoard::new("Ralph", "OMEN 16", pid, 167, false, RALPH_KEYS, RALPH_NULL)),
            // Hendricks (2022 OMEN 16, 0461:4F03), Brunobear (2023-24 OMEN 16) and Quaker (Transcend 16), the last two on 0461:4F11 or
            // 4F1E. OGH drives all three through the same path as Ralph and ships each one's key data byte for byte identical to
            // Ralph's. So: Ralph's table under their own PID. UNTESTED on hardware.
            0x4F03 | 0x4F11 | 0x4F1E => Some(McuBoard::new(
                if pid == 0x4F03 { "Hendricks" } else { "Brunobear/Quaker" },
                if pid == 0x4F03 { "OMEN 16" } else { "OMEN 16 / Transcend 16" },
                pid,
                167,
                false,
                RALPH_KEYS,
                RALPH_NULL,
            )),
            _ => None,
        };
        match built {
            Some(Ok(b)) => {
                let a = Arc::new(b);
                cache.push((pid, a.clone()));
                Some(a)
            }
            Some(Err(e)) => {
                log::write(&format!("mcu keyboard table {pid:04X}: {e}"));
                None
            }
            None => None,
        }
    }

    fn new(name: &'static str, model: &'static str, pid: u16, slots: usize, tested: bool, keys: &[&str], nulls: &str) -> std::result::Result<McuBoard, String> {
        let n = keys.len();
        let mut b = McuBoard {
            name,
            model,
            pid,
            slots,
            tested,
            names: Vec::with_capacity(n),
            usage: Vec::with_capacity(n),
            leds: Vec::with_capacity(n),
            px: Vec::with_capacity(n),
            py: Vec::with_capacity(n),
            pw: Vec::with_capacity(n),
        };
        let mut owner = vec![-1i32; slots];
        for s in ranges(nulls)? {
            if s >= slots {
                return Err(format!("null slot {s} out of range"));
            }
            owner[s] = -2;
        }
        for (k, entry) in keys.iter().enumerate() {
            let p: Vec<&str> = entry.split(' ').collect();
            if p.len() != 4 || !p[3].starts_with('@') {
                return Err(format!("bad entry '{entry}'"));
            }
            b.names.push(p[0].to_string());
            b.usage.push(u16::from_str_radix(p[1], 16).map_err(|_| format!("{}: bad usage", p[0]))?);
            let leds = ranges(p[2])?;
            let g: Vec<&str> = p[3][1..].split(',').collect();
            if g.len() != 3 {
                return Err(format!("{}: bad position '{}'", p[0], p[3]));
            }
            let num = |s: &str| s.parse::<i32>().map_err(|_| format!("{}: bad position '{}'", p[0], p[3]));
            b.px.push(num(g[0])?);
            b.py.push(num(g[1])?);
            let w = num(g[2])?;
            if w <= 0 {
                return Err(format!("{}: width {}", p[0], w));
            }
            b.pw.push(w);
            for &s in &leds {
                if s >= slots {
                    return Err(format!("{}: slot {} out of range", p[0], s));
                }
                if owner[s] == -2 {
                    return Err(format!("{}: slot {} is one OGH blanks", p[0], s));
                }
                if owner[s] >= 0 {
                    return Err(format!("{}: slot {} already belongs to {}", p[0], s, b.names[owner[s] as usize]));
                }
                owner[s] = k as i32;
            }
            b.leds.push(leds);
        }
        let q = b.names.iter().position(|x| x == "Q");
        let w = b.names.iter().position(|x| x == "W");
        match (q, w) {
            (Some(q), Some(w)) if b.px[w] > b.px[q] && b.py[w] == b.py[q] => {}
            _ => return Err("no Q and W to measure the key pitch by".to_string()),
        }
        Ok(b)
    }
}

/// Label the keyboard drawing shows for a key name (C# `McuBoard.LabelOf`).
pub fn label_of(name: &str) -> String {
    match name {
        "Tilde" => "`",
        "Hyphen" => "-",
        "Equal" => "=",
        "Back" => "⌫",
        "BracketL" => "[",
        "BracketR" => "]",
        "Backslash" => "\\",
        "Semicolon" => ";",
        "Quote" => "'",
        "Comma" => ",",
        "Dot" => ".",
        "Slash" => "/",
        "ShiftL" | "ShiftR" => "Shift",
        "CtrlL" | "CtrlR" => "Ctrl",
        "AltL" | "AltR" => "Alt",
        "FnL" => "Fn",
        "FnR" => "<>", // OGH's "FNR": the ISO '<>' key on the Italian 8BAD (#20)
        "Space" => "",
        "Left" => "◀",
        "Right" => "▶",
        "Up" => "▲",
        "Down" => "▼",
        "PageUp" => "PgUp",
        "PageDn" => "PgDn",
        "NumPad" => "Num",
        "Power" => "Pwr",
        "Omen" => "◆",
        other => other,
    }
    .to_string()
}

// ---------------------------------------------------------------- Win32

#[repr(C)]
#[derive(Default)]
struct Ov {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    event: isize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "CreateFileW"]
    fn CreateFileMcu(path: *const u16, access: u32, share: u32, sec: *const c_void, disp: u32, flags: u32, template: isize) -> isize;
    #[link_name = "ReadFile"]
    fn ReadFileMcu(h: isize, buf: *mut u8, n: u32, read: *mut u32, ov: *mut Ov) -> i32;
    #[link_name = "WriteFile"]
    fn WriteFileMcu(h: isize, buf: *const u8, n: u32, written: *mut u32, ov: *mut Ov) -> i32;
    #[link_name = "GetOverlappedResult"]
    fn GetOverlappedResultMcu(h: isize, ov: *mut Ov, n: *mut u32, wait: i32) -> i32;
    #[link_name = "CancelIoEx"]
    fn CancelIoExMcu(h: isize, ov: *mut Ov) -> i32;
    #[link_name = "CreateEventW"]
    fn CreateEventMcu(sec: *const c_void, manual: i32, initial: i32, name: *const u16) -> isize;
    #[link_name = "ResetEvent"]
    fn ResetEventMcu(h: isize) -> i32;
    #[link_name = "WaitForSingleObject"]
    fn WaitMcu(h: isize, ms: u32) -> u32;
    #[link_name = "CreateMutexW"]
    fn CreateMutexMcu(sec: *const c_void, owner: i32, name: *const u16) -> isize;
    #[link_name = "ReleaseMutex"]
    fn ReleaseMutexMcu(h: isize) -> i32;
    #[link_name = "GetLastError"]
    fn GetLastErrorMcu() -> u32;
}

const ERROR_IO_PENDING: u32 = 997;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_ABANDONED: u32 = 0x80;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- transport

pub const VID: u16 = 0x0461;
const REPORT_LEN: usize = 65; // report id + 64 data bytes, both directions (HidP_GetCaps on 4E9A)
const REPORT_ID: u8 = 0; // HidP value caps on 4E9A mi_02: input and output report id 0
const WRITE_TIMEOUT_MS: u32 = 1000;
const READ_TIMEOUT_MS: u128 = 1000;
const MUTEX_WAIT_MS: u32 = 1000;

/// The transport: one open handle on the keyboard's mi_02 interface, and the exchange of one packet for one reply. Every batch holds
/// OGH's own named mutex so our packets never interleave with a running OGH's.
pub struct McuKeyboard {
    pub board: Arc<McuBoard>,
    path: String,
    /// what the device said about itself, for the log
    pub info: String,
    handle: isize,
    ev_r: isize,
    ev_w: isize,
    rd_ov: Box<Ov>,
    rd_buf: Box<[u8; REPORT_LEN]>,
    rd_pending: bool, // at most one read outstanding; a late reply is not left to a later read
    wr_ov: Box<Ov>,
    wr_buf: Box<[u8; REPORT_LEN]>,
    mutex: isize,
    mutex_failed: bool,
    mutex_busy_logged: bool,
}

unsafe impl Send for McuKeyboard {}

fn mi02(path: &str) -> bool {
    path.to_ascii_lowercase().contains("mi_02")
}

impl McuKeyboard {
    fn new(path: String, board: Arc<McuBoard>) -> McuKeyboard {
        McuKeyboard {
            board,
            path,
            info: String::new(),
            handle: hid::INVALID,
            ev_r: 0,
            ev_w: 0,
            rd_ov: Box::default(),
            rd_buf: Box::new([0; REPORT_LEN]),
            rd_pending: false,
            wr_ov: Box::default(),
            wr_buf: Box::new([0; REPORT_LEN]),
            mutex: 0,
            mutex_failed: false,
            mutex_busy_logged: false,
        }
    }

    /// The Primax keyboard's MCU interface, opened and answering as a keyboard, or None. OGH matches on VID, PID and "mi_02" in the
    /// path; the report lengths are checked as well so nothing else is ever written. Sends one GET (device info, what OGH sends on
    /// every open) and one more GET for the log. Changes nothing.
    pub fn find() -> Option<McuKeyboard> {
        for info in hid::enumerate() {
            if info.vendor_id != VID {
                continue;
            }
            let Some(board) = McuBoard::for_pid(info.product_id) else { continue };
            if !mi02(&info.path) {
                continue;
            }
            if info.output_len != REPORT_LEN || info.input_len != REPORT_LEN {
                log::write(&format!("mcu keyboard: {info} is mi_02 but not 65/65-byte reports; not touched"));
                continue;
            }
            let mut k = McuKeyboard::new(info.path.clone(), board);
            let p = k.path.clone();
            if k.open_path(&p) {
                match k.handshake() {
                    Ok(true) => return Some(k),
                    Ok(false) => {}
                    Err(e) => log::write(&format!("mcu keyboard {info}: {e}")),
                }
            }
            k.dispose();
        }
        None
    }

    /// Reopen after the handle went bad (a resume or a USB reset re-enumerates the keyboard).
    pub fn reopen(&mut self) -> bool {
        self.close();
        for info in hid::enumerate() {
            if info.vendor_id == VID && info.product_id == self.board.pid && mi02(&info.path) && info.output_len == REPORT_LEN && info.input_len == REPORT_LEN {
                return self.open_path(&info.path);
            }
        }
        false
    }

    fn open_path(&mut self, path: &str) -> bool {
        // read/write, shared (OGH opens it the same way), overlapped so every wait has a timeout
        let w = wide(path);
        let h = unsafe { CreateFileMcu(w.as_ptr(), 0xC000_0000, 3, std::ptr::null(), 3, 0x4000_0000, 0) };
        if h == hid::INVALID {
            log::write(&format!("mcu keyboard: cannot open (error {})", unsafe { GetLastErrorMcu() }));
            return false;
        }
        unsafe {
            if self.ev_r == 0 {
                self.ev_r = CreateEventMcu(std::ptr::null(), 1, 0, std::ptr::null());
            }
            if self.ev_w == 0 {
                self.ev_w = CreateEventMcu(std::ptr::null(), 1, 0, std::ptr::null());
            }
        }
        self.handle = h;
        true
    }

    fn handshake(&mut self) -> Result<bool> {
        let d = self.batch(|s| s.exchange(0x80, 0x01, None, 0))?;
        if d[4] == 0xEC && d[5] == 0xFA {
            log::write("mcu keyboard: device info refused (EC FA)");
            return Ok(false);
        }
        if d[8] != 0x01 {
            log::write(&format!("mcu keyboard: device type {}, not a keyboard; not touched", d[8]));
            return Ok(false);
        }
        self.info = format!(
            "0461:{:04X} ({}, {}{}) firmware {:02X}.{:02X}.{:02X}.{:02X} language 0x{:02X} profile {} effect 0x{:02X} brightness {}",
            self.board.pid,
            self.board.name,
            self.board.model,
            if self.board.tested { "" } else { ", UNTESTED" },
            d[4],
            d[5],
            d[6],
            d[7],
            d[9],
            d[10],
            d[11],
            d[12]
        );
        match self.batch(|s| s.exchange(0x83, 0x00, None, 0)) {
            Ok(e) => {
                let len = (e[2] as usize).min(60);
                let hex = e[4..4 + len].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ");
                self.info.push_str(&format!("; stored effect record ({len} bytes): {hex}"));
            }
            Err(ex) => self.info.push_str(&format!("; effect record: {ex}")),
        }
        Ok(true)
    }

    /// The only packets this class can send. 0x0A (write the current lighting to flash) and 0x10 (factory restore / firmware update
    /// mode) are named here so nobody has to wonder: they are refused like everything else that is not on the list, whatever index
    /// or payload comes with them.
    fn guard(cmd: u8, index: u8, data: Option<&[u8]>, len: usize) -> Result<()> {
        if cmd == 0x0A || cmd == 0x10 {
            return Err(anyhow!("MCU command 0x{cmd:02X} is never sent"));
        }
        let ok = (cmd == 0x80 && (index == 0x01 || index == 0x02) && len == 0)
            || (cmd == 0x83 && index == 0x00 && len == 0)
            || (cmd == 0x09 && index == 0x00 && len == 1 && data.is_some_and(|d| d.len() == 1 && d[0] <= 1))
            || ((cmd == 0x05 || cmd == 0x06 || cmd == 0x07) && index <= 2 && len == 0);
        if !ok {
            return Err(anyhow!("MCU command 0x{cmd:02X}/{index:02X} is not on the allow-list"));
        }
        Ok(())
    }

    fn write_report(&mut self, cmd: u8) -> Result<()> {
        unsafe {
            ResetEventMcu(self.ev_w);
            *self.wr_ov = Ov { event: self.ev_w, ..Default::default() };
            let ok = WriteFileMcu(self.handle, self.wr_buf.as_ptr(), REPORT_LEN as u32, std::ptr::null_mut(), &mut *self.wr_ov);
            if ok == 0 {
                let e = GetLastErrorMcu();
                if e != ERROR_IO_PENDING {
                    return Err(anyhow!("write 0x{cmd:02X}: error {e}"));
                }
                if WaitMcu(self.ev_w, WRITE_TIMEOUT_MS) != WAIT_OBJECT_0 {
                    CancelIoExMcu(self.handle, &mut *self.wr_ov);
                    let mut n = 0u32;
                    GetOverlappedResultMcu(self.handle, &mut *self.wr_ov, &mut n, 1);
                    return Err(anyhow!("write 0x{cmd:02X} timed out"));
                }
            }
            let mut n = 0u32;
            if GetOverlappedResultMcu(self.handle, &mut *self.wr_ov, &mut n, 1) == 0 {
                return Err(anyhow!("write 0x{cmd:02X}: error {}", GetLastErrorMcu()));
            }
        }
        Ok(())
    }

    fn start_read(&mut self) -> Result<()> {
        unsafe {
            ResetEventMcu(self.ev_r);
            *self.rd_ov = Ov { event: self.ev_r, ..Default::default() };
            let ok = ReadFileMcu(self.handle, self.rd_buf.as_mut_ptr(), REPORT_LEN as u32, std::ptr::null_mut(), &mut *self.rd_ov);
            if ok == 0 {
                let e = GetLastErrorMcu();
                if e != ERROR_IO_PENDING {
                    return Err(anyhow!("read: error {e}"));
                }
            }
        }
        self.rd_pending = true;
        Ok(())
    }

    /// One write, one matching reply (64 data bytes, report id stripped). Key events (EC BD) and replies to anything else are skipped.
    /// Errors on a timeout; the caller closes the handle, so nothing late can be mistaken for the next command's answer.
    fn exchange(&mut self, cmd: u8, index: u8, data: Option<&[u8]>, len: usize) -> Result<Vec<u8>> {
        Self::guard(cmd, index, data, len)?;
        if self.handle == hid::INVALID {
            return Err(anyhow!("keyboard not open"));
        }
        let mut b = [0u8; REPORT_LEN];
        b[0] = REPORT_ID;
        b[1] = cmd;
        b[2] = index;
        b[3] = (len & 0xFF) as u8;
        b[4] = (len >> 8) as u8;
        if let Some(d) = data {
            let n = d.len().min(60);
            b[5..5 + n].copy_from_slice(&d[..n]);
        }
        *self.wr_buf = b;
        self.write_report(cmd)?;
        let clock = Instant::now();
        loop {
            if !self.rd_pending {
                self.start_read()?;
            }
            let left = READ_TIMEOUT_MS as i128 - clock.elapsed().as_millis() as i128;
            if left <= 0 || unsafe { WaitMcu(self.ev_r, left as u32) } != WAIT_OBJECT_0 {
                return Err(anyhow!("no reply to 0x{cmd:02X}/{index:02X}"));
            }
            let mut n = 0u32;
            let got = unsafe { GetOverlappedResultMcu(self.handle, &mut *self.rd_ov, &mut n, 0) };
            self.rd_pending = false;
            if got == 0 {
                return Err(anyhow!("read: error {}", unsafe { GetLastErrorMcu() }));
            }
            let r = *self.rd_buf;
            if n < 7 {
                continue;
            }
            if r[5] == 0xEC && r[6] == 0xBD {
                continue; // a key event (OMEN key, Fn toggles), not our answer
            }
            if r[1] != cmd || r[2] != index {
                continue; // an answer to something else
            }
            return Ok(r[1..65].to_vec());
        }
    }

    /// A SET, which must come back acked.
    fn set(&mut self, cmd: u8, index: u8, data: &[u8], len: usize) -> Result<()> {
        let d = self.exchange(cmd, index, Some(data), len)?;
        if d[4] == 0xEC && d[5] == 0xAC {
            return Ok(());
        }
        if d[4] == 0xEC && d[5] == 0xFA {
            return Err(anyhow!("keyboard refused 0x{cmd:02X}/{index:02X} (EC FA)"));
        }
        Err(anyhow!("no ack for 0x{cmd:02X}/{index:02X}: {:02X} {:02X}", d[4], d[5]))
    }

    /// Run a group of exchanges under OGH's mutex. If the mutex cannot be had (an OGH that holds it for good, or one we are not
    /// allowed to open) we go ahead without it and say so once: Ohman closes OGH at start on supported boards, and a frame that loses
    /// a race is repainted by the next one.
    fn batch<T>(&mut self, body: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.mutex == 0 && !self.mutex_failed {
            let name = wide(&format!("omen_device_vid[0461]_pid[{:04x}]_interface_string[mi_02]", self.board.pid));
            let h = unsafe { CreateMutexMcu(std::ptr::null(), 0, name.as_ptr()) };
            if h == 0 {
                self.mutex_failed = true;
                log::write(&format!("mcu keyboard: OGH's mutex unavailable (error {}); going without it", unsafe { GetLastErrorMcu() }));
            } else {
                self.mutex = h;
            }
        }
        let mut held = false;
        if self.mutex != 0 {
            let w = unsafe { WaitMcu(self.mutex, MUTEX_WAIT_MS) };
            held = w == WAIT_OBJECT_0 || w == WAIT_ABANDONED; // abandoned: an OGH that died holding it; ours now
            if !held && !self.mutex_busy_logged {
                self.mutex_busy_logged = true;
                log::write(&format!("mcu keyboard: OGH's mutex busy for {MUTEX_WAIT_MS} ms; sending anyway"));
            }
        }
        let r = body(self);
        if held {
            unsafe {
                ReleaseMutexMcu(self.mutex);
            }
        }
        r
    }

    /// The static map, R then G then B, three 60-LED pages each (OGH's order). Arrays are `board.slots` long; the last page is short
    /// and the rest of its payload stays 0. `lighting_on` sends 09 00 {01} first.
    pub fn write_map(&mut self, r: &[u8], g: &[u8], b: &[u8], lighting_on: bool) -> Result<()> {
        let slots = self.board.slots;
        self.batch(|s| {
            if lighting_on {
                s.set(0x09, 0x00, &[1], 1)?;
            }
            let ch = [r, g, b];
            for c in 0..3 {
                for page in 0..3 {
                    let mut p = [0u8; 60];
                    let from = page * 60;
                    let n = (slots as i64 - from as i64).clamp(0, 60) as usize;
                    p[..n].copy_from_slice(&ch[c][from..from + n]);
                    s.set(0x05 + c as u8, page as u8, &p, 0)?;
                }
            }
            Ok(())
        })
    }

    fn close(&mut self) {
        if self.handle != hid::INVALID {
            if self.rd_pending {
                // cancel the outstanding read and wait for it to finish before its buffer can go away
                unsafe {
                    CancelIoExMcu(self.handle, &mut *self.rd_ov);
                    let mut n = 0u32;
                    GetOverlappedResultMcu(self.handle, &mut *self.rd_ov, &mut n, 1);
                }
            }
            hid::close(self.handle);
            self.handle = hid::INVALID;
        }
        self.rd_pending = false;
    }

    pub fn dispose(&mut self) {
        self.close();
        if self.mutex != 0 {
            hid::close(self.mutex);
            self.mutex = 0;
        }
        if self.ev_r != 0 {
            hid::close(self.ev_r);
            self.ev_r = 0;
        }
        if self.ev_w != 0 {
            hid::close(self.ev_w);
            self.ev_w = 0;
        }
    }
}

impl Drop for McuKeyboard {
    fn drop(&mut self) {
        self.dispose();
    }
}

// ---------------------------------------------------------------- the lighting device

const MIN_FRAME_MS: u128 = 100; // at most 10 maps a second: nine acked packets each
const LIGHTING_ON_EVERY_MS: u128 = 2000; // re-send 09 {01} before a map that is not part of a running effect

struct SyncState {
    shown: Vec<Rgb>,
    backlight: i32,
    release_wanted: bool,
    writer_started: bool,
}

struct IoState {
    dev: McuKeyboard,
    open: bool,
    lighting_on: bool,
    last: Option<(Vec<u8>, Vec<u8>, Vec<u8>)>,
    since_send: Option<Instant>,
    timed: bool,
    failures: i32,
}

struct Shared {
    board: Arc<McuBoard>,
    sync: Mutex<SyncState>,
    io: Mutex<IoState>, // one conversation with the device at a time
    wake: (Mutex<bool>, Condvar),
    closing: AtomicBool,
}

impl Shared {
    fn wake_set(&self) {
        *self.wake.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.1.notify_one();
    }
    /// AutoResetEvent.WaitOne
    fn wake_wait(&self) {
        let mut g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        while !*g {
            g = self.wake.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        *g = false;
    }
    fn s(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.sync.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn io(&self) -> std::sync::MutexGuard<'_, IoState> {
        self.io.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn close_device(io: &mut IoState) {
    if !io.open {
        return;
    }
    io.dev.dispose();
    io.open = false;
    io.lighting_on = false;
    io.last = None;
}

fn build(board: &McuBoard, s: &SyncState) -> (Vec<u8>, Vec<u8>, Vec<u8>, bool) {
    let on = s.backlight & 0x80 != 0;
    let f = if on { (s.backlight & 0x7F) as f64 / 100.0 } else { 0.0 };
    let mut r = vec![0u8; board.slots];
    let mut g = vec![0u8; board.slots];
    let mut b = vec![0u8; board.slots];
    for (k, c) in s.shown.iter().enumerate() {
        let c = if f < 1.0 { c.scale(f) } else { *c };
        for &sl in &board.leds[k] {
            r[sl] = c.r;
            g[sl] = c.g;
            b[sl] = c.b;
        }
    }
    (r, g, b, on)
}

/// One map, on the writer thread only (io held).
fn send(io: &mut IoState, r: &[u8], g: &[u8], b: &[u8], on: bool) -> Result<()> {
    // the engine sets colours and then the backlight in one apply; the second map is the same one
    let since: u128 = io.since_send.map_or(u128::MAX, |t| t.elapsed().as_millis());
    if let Some((lr, lg, lb)) = &io.last {
        if since < 1000 && lr == r && lg == g && lb == b {
            return Ok(());
        }
    }
    if since < MIN_FRAME_MS {
        std::thread::sleep(Duration::from_millis((MIN_FRAME_MS - since) as u64));
    }
    let mut send_on = on && (!io.lighting_on || since >= LIGHTING_ON_EVERY_MS);
    let clock = Instant::now();
    let first: Result<()> = (|| {
        if !io.open {
            if !io.dev.reopen() {
                return Err(anyhow!("keyboard not found"));
            }
            io.open = true;
            send_on = on;
        }
        io.dev.write_map(r, g, b, send_on)
    })();
    if let Err(first) = first {
        // A resume or a USB reset leaves the old handle dead. One reopen and one retry, then give up; the writer backs off and tries
        // again with the next frame.
        if io.failures == 0 {
            log::write(&format!("mcu keyboard: {first}; reopening")); // once per failing streak
        }
        io.lighting_on = false;
        io.last = None;
        if !io.dev.reopen() {
            io.open = false;
            return Err(anyhow!("keyboard lighting: {first}"));
        }
        io.open = true;
        io.dev.write_map(r, g, b, on)?;
        send_on = on;
    }
    if send_on {
        io.lighting_on = true;
    }
    io.last = Some((r.to_vec(), g.to_vec(), b.to_vec()));
    io.since_send = Some(Instant::now());
    if !io.timed {
        io.timed = true;
        log::write(&format!("mcu keyboard: first map sent and acked in {} ms", clock.elapsed().as_millis()));
    }
    Ok(())
}

fn write_loop(sh: Arc<Shared>) {
    let mut retry_after: Option<Instant> = None;
    loop {
        sh.wake_wait();
        if sh.closing.load(Ordering::SeqCst) {
            return;
        }
        let release = {
            let mut s = sh.s();
            let r = s.release_wanted;
            s.release_wanted = false;
            r
        };
        if release {
            close_device(&mut sh.io());
            continue;
        }
        // after repeated failures, wait a little rather than hammer a keyboard that is not there
        if let Some(t) = retry_after {
            let now = Instant::now();
            if t > now {
                std::thread::sleep(t - now);
                if sh.closing.load(Ordering::SeqCst) {
                    return;
                }
            }
        }
        let (r, g, b, on) = {
            let s = sh.s();
            build(&sh.board, &s)
        };
        let mut io = sh.io();
        if sh.closing.load(Ordering::SeqCst) {
            return;
        }
        match send(&mut io, &r, &g, &b, on) {
            Ok(()) => {
                io.failures = 0;
                retry_after = None;
            }
            Err(ex) => {
                io.failures += 1;
                if io.failures == 1 || io.failures % 20 == 0 {
                    log::write(&format!("mcu keyboard: {ex}{}", if io.failures > 1 { format!(" ({} in a row)", io.failures) } else { String::new() }));
                }
                if io.failures >= 3 {
                    retry_after = Some(Instant::now() + Duration::from_secs(5));
                }
            }
        }
    }
}

/// A Primax per-key keyboard as Ohman's lighting device. One zone per physical key, in reading order, so the effects that walk the
/// zones (wave) walk the board the way it is read rather than in LED-chain order. Wide keys light all their LEDs. There is no colour
/// readback on this protocol: what we last wrote is all we know. The engine hands a frame over and returns: the keyboard is written on
/// this class's own thread, because one map is nine acked packets with a 1 s timeout each, and a keyboard that stops answering would
/// otherwise hold the engine's lock (the one every fan and thermal-guard write needs) for seconds per frame. Only the newest frame is
/// sent; frames in between are simply skipped.
pub struct McuKeyboardLighting {
    sh: Arc<Shared>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

impl McuKeyboardLighting {
    /// The Primax keyboard if this machine has one that answers, else None. Only asks (two GETs).
    pub fn detect() -> Option<McuKeyboardLighting> {
        let k = McuKeyboard::find()?;
        log::write(&format!("mcu keyboard: {}", k.info));
        let board = k.board.clone();
        Some(McuKeyboardLighting {
            sh: Arc::new(Shared {
                sync: Mutex::new(SyncState { shown: vec![Rgb::new(0, 0, 0); board.names.len()], backlight: 0x80 | 100, release_wanted: false, writer_started: false }),
                io: Mutex::new(IoState { dev: k, open: true, lighting_on: false, last: None, since_send: None, timed: false, failures: 0 }),
                wake: (Mutex::new(false), Condvar::new()),
                closing: AtomicBool::new(false),
                board,
            }),
            writer: Mutex::new(None),
        })
    }

    /// The key table has been confirmed on a real keyboard (Cybug on 8BAD); the rest are OGH's maps only.
    pub fn tested(&self) -> bool {
        self.sh.board.tested
    }

    /// This keyboard's key data, for the drawing (ui/keyboard.rs builds the C# `Layout()` from it).
    pub fn board(&self) -> Arc<McuBoard> {
        self.sh.board.clone()
    }

    fn kick(&self) {
        {
            let mut s = self.sh.s();
            if self.sh.closing.load(Ordering::SeqCst) {
                return;
            }
            if !s.writer_started {
                s.writer_started = true;
                let sh = self.sh.clone();
                if let Ok(h) = std::thread::Builder::new().name("mcu keyboard".into()).spawn(move || write_loop(sh)) {
                    *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
                }
            }
        }
        self.sh.wake_set();
    }
}

impl Drop for McuKeyboardLighting {
    fn drop(&mut self) {
        self.sh.closing.store(true, Ordering::SeqCst);
        self.sh.wake_set();
        let w = self.writer.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(h) = w {
            let deadline = Instant::now() + Duration::from_millis(2500);
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
        let deadline = Instant::now() + Duration::from_millis(2000);
        loop {
            match self.sh.io.try_lock() {
                Ok(mut io) => {
                    close_device(&mut io);
                    break;
                }
                Err(std::sync::TryLockError::Poisoned(p)) => {
                    close_device(&mut p.into_inner());
                    break;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
}

impl Lighting for McuKeyboardLighting {
    fn drawing(&self) -> Vec<crate::ui::keyboard::KeyDef> {
        crate::ui::keyboard::mcu_layout(&self.sh.board)
    }
    fn kind(&self) -> LightKind {
        LightKind::PerKey
    }
    fn zones(&self) -> usize {
        self.sh.board.names.len()
    }
    fn inert(&self) -> bool {
        false
    }
    fn numpad(&self) -> bool {
        false // neither Cybug nor Ralph has one
    }
    fn describe(&self) -> String {
        format!("{} keys", self.sh.board.names.len())
    }
    fn get_colors(&self) -> Result<Vec<Rgb>> {
        Ok(self.sh.s().shown.clone())
    }
    fn set_colors(&self, c: &[Rgb]) -> Result<()> {
        {
            let mut s = self.sh.s();
            for i in 0..s.shown.len().min(c.len()) {
                s.shown[i] = c[i];
            }
            s.release_wanted = false;
        }
        self.kick();
        Ok(())
    }
    fn get_backlight(&self) -> Result<i32> {
        Ok(self.sh.s().backlight)
    }
    fn set_backlight(&self, on: bool, level: i32) -> Result<()> {
        {
            let mut s = self.sh.s();
            s.backlight = level.clamp(0, 100) | if on { 0x80 } else { 0 };
            s.release_wanted = false;
        }
        self.kick();
        Ok(())
    }
    fn is_mcu(&self) -> bool {
        true
    }
    /// For each key, the key whose colour it showed in 1.2.2, where 1.2.2 did not draw it and copied a drawn neighbour instead; -1 for
    /// the rest. Used once, to carry an owner's colours over the layout change.
    fn old_leaders(&self) -> Vec<i32> {
        const PAIRS: [&str; 19] = [
            "P1>Esc", "P2>Tilde", "P3>Tab", "P4>Caps", "P5>ShiftL", "P6>CtrlL", "Power>F12", "Omen>Del", "NumPad>Del", "PrtSc>Del", "Ins>Back", "Home>Back",
            "PageUp>Back", "Pause>Backslash", "End>Backslash", "PageDn>Backslash", "Menu>AltR", "FnR>CtrlR", "Down>Up",
        ];
        let names = &self.sh.board.names;
        let mut r = vec![-1i32; names.len()];
        for pr in PAIRS {
            let mut it = pr.split('>');
            let (a, b) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
            let f = names.iter().position(|x| x == a);
            let l = names.iter().position(|x| x == b);
            if let (Some(f), Some(l)) = (f, l) {
                r[f] = l as i32;
            }
        }
        r
    }
    /// Stop talking to the keyboard. The colours stay (the MCU keeps rendering its current map, as it does when OGH exits) until a
    /// restart reloads what the keyboard has in flash. The next paint reopens. Done on the writer thread when there is one, so a
    /// caller holding the engine's lock never waits on the device.
    fn release(&self) {
        let now = {
            let mut s = self.sh.s();
            let now = !s.writer_started;
            if !now {
                s.release_wanted = true;
            }
            now
        };
        if now {
            close_device(&mut self.sh.io());
        } else {
            self.sh.wake_set();
        }
    }
}
