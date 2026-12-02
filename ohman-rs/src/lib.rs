// SPDX-License-Identifier: GPL-3.0-or-later
//! Rust port of Ohman (HP OMEN / Victus control). See `00_READ_FIRST_INSTRUCTIONS.md` one folder up.
#![cfg(windows)]
// Several modules declare the same Win32 function with their own pointer types (CreateFileW, CloseHandle, PeekMessageW, ...). The ABI is
// identical in every case; the lint only compares Rust types. Declared per file on purpose so each file stays self-contained.
#![allow(clashing_extern_declarations)]

pub mod bios;
pub mod cli;
pub mod cpu;
pub mod display;
pub mod driver;
pub mod ec;
pub mod engine;
pub mod gpu;
pub mod hardware;
pub mod hid;
pub mod hotkeys;
pub mod hotkey_host;
pub mod instance;
pub mod lighting;
pub mod log;
pub mod mcu_keyboard;
pub mod meta;
pub mod net;
pub mod platform;
pub mod platforms;
pub mod power;
#[cfg(feature = "gui")]
pub mod program;
pub mod sensors;
pub mod ui;
pub mod bench;
// support = support.rs + support_diag.rs + support_report.rs in ONE module (the parts share private helpers). Item 10 may merge them.
pub mod support {
    include!("support.rs");
    include!("support_diag.rs");
    include!("support_report.rs");
}
pub mod wmi;
// PORT-MODULES: add every new module here in the same session it is created (hardware, platform, sensors, ...).
