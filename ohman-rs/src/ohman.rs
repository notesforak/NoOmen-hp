// SPDX-License-Identifier: GPL-3.0-or-later
//! ohman.exe: the real app (item 9b). Everything is in `ohman_rs::program` (Program.cs `Main`); this file only gives the exe the
//! windows subsystem, so no console window appears (the console switches open their own, see `ohman_rs::cli`).
#![cfg(windows)]
#![windows_subsystem = "windows"]

fn main() {
    std::process::exit(ohman_rs::program::main());
}
