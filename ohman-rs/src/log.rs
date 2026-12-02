// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the `Log` class (Hardware.cs): everything the app does goes to noomen.log beside the exe (it was ohman.log; moved once).
// Rotates to noomen.log.1 past 1 MB. `delete()` is used by the reset and switches writing off for good.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::System::SystemInformation::GetLocalTime;

static SYNC: Mutex<()> = Mutex::new(());
/// Set by `delete`: the reset is leaving, nothing more should be written.
static OFF: AtomicBool = AtomicBool::new(false);

pub fn path() -> PathBuf {
    crate::meta::migrate_old_names(); // ohman.log -> noomen.log, once
    crate::meta::exe_dir().join(format!("{}.log", crate::meta::FILE_STEM))
}

fn rotated() -> PathBuf {
    let mut p = path().into_os_string();
    p.push(".1");
    PathBuf::from(p)
}

fn stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

/// Append one line. Never fails the caller.
pub fn write(message: &str) {
    let _guard = SYNC.lock().unwrap_or_else(|e| e.into_inner());
    if OFF.load(Ordering::Relaxed) {
        return;
    }
    let file = path();
    if let Ok(meta) = fs::metadata(&file) {
        if meta.len() > 1024 * 1024 {
            let old = rotated();
            let _ = fs::remove_file(&old);
            let _ = fs::rename(&file, &old);
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{}  {}", stamp(), message);
    }
}

/// Remove the log and its rotated copy; writing is switched off first so the teardown cannot recreate it.
pub fn delete() {
    let _guard = SYNC.lock().unwrap_or_else(|e| e.into_inner());
    OFF.store(true, Ordering::Relaxed);
    let _ = fs::remove_file(path());
    let _ = fs::remove_file(rotated());
}
