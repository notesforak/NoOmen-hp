// SPDX-License-Identifier: GPL-3.0-or-later
// The console switches of Program.cs, shared by `ohman.exe` (a windows-subsystem build: no console of its own) and `ohman-cli.exe`:
//   --lamps                       list the HID lighting devices (ListLamps)
//   --support                     write support-info.txt (WriteSupport)
//   --driver [--fantest]          write driver-check.txt (WriteDriverReport)
// All three run before the single-instance guard and work beside a live Ohman. Read-only: the engine only detects (`init_apply(false)`).
//
// Console (Program.cs OpenConsole / HoldConsole): a windows-subsystem exe owns no console. AttachConsole(parent) borrows the caller's,
// which only works from a prompt that is already elevated (the manifest asks for administrator, so an ordinary prompt spawns a process
// whose parent is not that console). When nobody listens at all (no stdout handle) a console of our own is opened and held open until
// Enter, because it dies with the process and takes the output with it. A real destination (a redirect to a file, support-info.cmd)
// is left alone. In ohman-cli (console subsystem) none of this does anything.

use crate::bios::Bios;
use crate::engine::Engine;
use crate::engine::settings::Settings;
use crate::hardware::{DemoHardware, Hardware};
use std::sync::Arc;
use std::sync::atomic::Ordering;

unsafe extern "system" {
    fn AttachConsole(process_id: u32) -> i32;
    fn AllocConsole() -> i32;
    fn GetStdHandle(which: u32) -> isize;
    fn SetStdHandle(which: u32, handle: isize) -> i32;
}

const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;

fn handle_missing(which: u32) -> bool {
    let h = unsafe { GetStdHandle(which) };
    h == 0 || h == -1
}

/// After AttachConsole / AllocConsole make sure the standard handle points at the console (Rust reads the handle on every write, so
/// this is all that is needed; the C# had to re-point its cached Console.Out).
fn point_at_console(which: u32, device: &str, write: bool) {
    if !handle_missing(which) {
        return;
    }
    let mut o = std::fs::OpenOptions::new();
    if write {
        o.write(true);
    } else {
        o.read(true);
    }
    if let Ok(f) = o.open(device) {
        use std::os::windows::io::IntoRawHandle;
        let raw = f.into_raw_handle() as isize; // never closed: it is the process's console for the rest of its life
        unsafe {
            SetStdHandle(which, raw);
        }
    }
}

fn point_all() {
    point_at_console(STD_OUTPUT_HANDLE, "CONOUT$", true);
    point_at_console(STD_ERROR_HANDLE, "CONOUT$", true);
    point_at_console(STD_INPUT_HANDLE, "CONIN$", false);
}

/// Give the console switches somewhere to print. True when the console is ours to hold open (see `hold_console`).
pub fn open_console() -> bool {
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            point_all();
            return false;
        }
        // The guard is the stdout handle: NULL or INVALID means nobody is listening; anything else is a real destination.
        if handle_missing(STD_OUTPUT_HANDLE) && AllocConsole() != 0 {
            point_all();
            return true;
        }
    }
    false
}

/// A console we opened dies with the process and takes the output with it, so wait for a person.
pub fn hold_console(ours: bool) {
    if !ours {
        return;
    }
    println!();
    println!("Press Enter to close.");
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
}

/// `--support`: the report the Settings button produces, for anyone who would rather not open the window.
pub fn support(want_demo: bool) -> anyhow::Result<()> {
    report_to_file(want_demo, "support-info.txt", crate::support::report, "the firmware was not asked anything")
}

/// `--driver [--fantest]`: the same for the driver alone. With `--fantest` the check may also record which EC register pair drives the fans.
pub fn driver(want_demo: bool, fantest: bool) -> anyhow::Result<()> {
    crate::support::FAN_PROBE.store(fantest, Ordering::SeqCst);
    report_to_file(want_demo, "driver-check.txt", crate::support::driver_report, "the driver and the firmware were not asked anything")
}

/// Program.cs WriteReport: its own engine on the real firmware (or simulated hardware with --demo or when the mailbox cannot be
/// opened), settings that are never saved, `init_apply(false)` = describe the laptop, do not touch it. The result is printed and saved
/// as `file_name` beside the exe (where the log is).
fn report_to_file(want_demo: bool, file_name: &str, build: fn(&Engine) -> String, not_elevated: &str) -> anyhow::Result<()> {
    let own = open_console();
    let r = report_body(want_demo, file_name, build, not_elevated);
    hold_console(own);
    r
}

fn report_body(want_demo: bool, file_name: &str, build: fn(&Engine) -> String, not_elevated: &str) -> anyhow::Result<()> {
    let hw: Arc<dyn Hardware> = if want_demo {
        Arc::new(DemoHardware::new())
    } else {
        match Bios::open() {
            Ok(b) => Arc::new(b),
            Err(e) => {
                println!("NOT ELEVATED OR NO HP MAILBOX ({e:#}) - {not_elevated}. Run this from an administrator prompt.\n");
                Arc::new(DemoHardware::new())
            }
        }
    };
    let mut s = Settings::load();
    s.no_persist = true;
    let engine = Engine::new(hw, s);
    engine.init_apply(false); // false: describe the laptop, do not touch it
    let rep = build(&engine);
    println!("{rep}");
    // The fan test's one durable result, in its own file: a running Ohman would write over anything put in the settings
    let pair = crate::support::EC_PAIR_FOUND.load(Ordering::SeqCst);
    if pair != 0 {
        match std::fs::write(crate::engine::driver::ec_pair_path(), if pair == 2 { "percent" } else { "rpm" }) {
            Ok(()) => println!("recorded which fan register pair this board uses; NoOmen reads it at its next start"),
            Err(e) => println!("could not record the fan register pair: {e}"),
        }
    }
    let path = crate::meta::exe_dir().join(file_name);
    match std::fs::write(&path, rep.as_bytes()) {
        Ok(()) => println!("saved to {}", path.display()),
        Err(e) => println!("could not save: {e}"),
    }
    engine.dispose();
    Ok(())
}

/// `--lamps`: everything the keyboard's own HID lighting interface will tell us, and nothing written. On a four-zone laptop this finds
/// HP's virtual device with its four lamps; on a per-key one it should find the keyboard itself with a lamp per key, which is what Ohman
/// would drive. Also goes to the log, because the log is what people end up attaching to an issue.
pub fn lamps() -> anyhow::Result<()> {
    let own = open_console();
    let r = lamps_body();
    hold_console(own);
    r
}

fn lamps_body() -> anyhow::Result<()> {
    use crate::hid;
    let say = |s: &str| {
        println!("{s}");
        crate::log::write(&format!("lamps| {s}"));
    };
    let all = hid::enumerate();
    let mut lighting = 0;
    say(&format!("NoOmen {}: HID lighting devices", crate::meta::VERSION));
    say(&format!("{} HID collections present", all.len()));
    for info in &all {
        if info.usage_page != hid::USAGE_PAGE_LIGHTING {
            continue;
        }
        lighting += 1;
        say("");
        say(&format!("  {info}"));
        say(&format!("  {}", info.path));
    }
    if lighting == 0 {
        say("");
        say("No HID Lighting And Illumination collection (usage page 0x59) on this machine.");
        return Ok(());
    }
    for la in hid::LampArray::all() {
        say("");
        say(&format!("LampArray VID_{:04X} PID_{:04X}  {}", la.vendor_id, la.product_id, la.product));
        say(&format!("  {}", la.describe()));
        say(&format!("  usable for per-key painting: {}", if la.usable_as_per_key() { "yes" } else { "no" }));
        say("  lamp   x(mm)   y(mm)  prog  key usage");
        for i in 0..la.lamp_count {
            say(&format!(
                "  {:>4}  {:>6.1}  {:>6.1}  {}   0x{:02X}",
                i,
                la.x[i] as f64 / 1000.0,
                la.y[i] as f64 / 1000.0,
                if la.programmable(i) { " yes" } else { "  no" },
                la.key_usage[i]
            ));
        }
    }
    Ok(())
}
