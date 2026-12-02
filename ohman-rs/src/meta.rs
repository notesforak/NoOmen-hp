// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Meta.cs and the name/path constants of Program.cs: the one place the version and the app name live.

use std::path::PathBuf;

pub const VERSION: &str = "1.3.5";
/// Internal id: file names, mutex, scheduled task.
pub const APP_NAME: &str = "NoOmen";
/// The name of the files the app keeps beside the exe: `noomen.log`, `noomen.state`.
pub const FILE_STEM: &str = "noomen";
/// The name those files had before the rename (`ohman.log`, `ohman.state`). Moved to the new names once, so no setting is lost.
const OLD_FILE_STEM: &str = "ohman";
pub const COPYRIGHT: &str = "Copyright (C) 2026 NoOmen and Ohman contributors - GPL-3.0-or-later";

/// Moves `ohman.state`, `ohman.state.tmp`, `ohman.log` and `ohman.log.1` to `noomen.*` the first time anything asks for a path
/// (only when the new file is not there yet, and only if the rename works; otherwise the old file simply stays where it is).
pub fn migrate_old_names() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = exe_dir();
        for ext in ["state", "state.tmp", "log", "log.1"] {
            let old = dir.join(format!("{OLD_FILE_STEM}.{ext}"));
            let new = dir.join(format!("{FILE_STEM}.{ext}"));
            if old.is_file() && !new.exists() {
                let _ = std::fs::rename(&old, &new);
            }
        }
    });
}

/// The folder the executable sits in. Settings, log and benchmark runs live beside it.
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}
