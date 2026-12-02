// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Program.cs `Main` (item 9b): the entry point of the real `ohman.exe`. Only built with `--features gui`.
//
//   ohman.exe                 normal start (the manifest asks for administrator once)
//   ohman.exe --hidden        start in the tray (the autostart task uses this)
//   ohman.exe --demo          force simulated hardware (its own single-instance name, so it can sit beside the real one)
//   ohman.exe --support       write support-info.txt (src/cli.rs)
//   ohman.exe --lamps         list the HID lighting devices and exit (src/cli.rs)
//   ohman.exe --driver [--fantest]   what the PawnIO driver, the CPU registers and the EC say (src/cli.rs)
//   ohman.exe --demo --board 8A25   simulate another board id
//   ohman.exe --set Key=Value override one setting for this run only (nothing is written back)
//   ohman.exe --page home|fans|keyboard|settings|bench   open that page first (update/driver = settings, the C# pages that moved there)
//   ohman.exe --keyboard      open the keyboard page first
//   ohman.exe --exit          stop the running instance
//
// PORT-NOTE (deviations): `--updated` is accepted and ignored (self-update is not ported), `--make-ico` is not needed (build.rs draws the
// icon). `--flash`, `--bench-state X`, `--bench-selftest` (simulated hardware only) and `--screenshot f.png [--settings]` are wired through
// StartOpts (the screenshot: egui ViewportCommand::Screenshot about 1.5 s after the start, PNG written with tiny-skia, then the normal exit).
// The scheduled-task / mutex / event names are the C# ones (instance.rs).

use crate::bios::Bios;
use crate::engine::Engine;
use crate::engine::settings::Settings;
use crate::hardware::{DemoHardware, Hardware};
use crate::instance::{self, Start};
use crate::sensors::Sensors;
use crate::ui::app::{self, StartOpts};
use crate::ui::rail::Page;
use crate::{log, meta, platforms};
use std::sync::Arc;

#[link(name = "shell32")]
unsafe extern "system" {
    fn IsUserAnAdmin() -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The error box of Program.cs (`MessageBox.Show(... MessageBoxImage.Error)`): the window could not be built.
fn error_box(text: &str) {
    let (t, c) = (wide(text), wide(meta::APP_NAME));
    unsafe {
        MessageBoxW(0, t.as_ptr(), c.as_ptr(), 0x10); // MB_OK | MB_ICONERROR
    }
}

#[derive(Default)]
struct Args {
    demo: bool,
    hidden: bool,
    want_exit: bool,
    screenshot: bool,
    shot_path: Option<String>,
    settings: bool,
    overrides: Vec<String>,
    page: Option<Page>,
    flash: bool,
    bench_pose: Option<String>,
    bench_selftest: bool,
}

/// `--page` values of Program.cs StartPage: home|fans|keyboard|settings|update|driver (update and driver live on Settings now).
fn page_of(name: &str) -> Option<Page> {
    match name {
        "home" => Some(Page::Home),
        "fans" => Some(Page::Fans),
        "keyboard" => Some(Page::Keyboard),
        "settings" | "update" | "driver" => Some(Page::Settings),
        "bench" | "benchmark" => Some(Page::Bench),
        _ => None,
    }
}

fn parse(args: &[String]) -> Args {
    let mut a = Args::default();
    let mut i = 0;
    while i < args.len() {
        let low = args[i].to_ascii_lowercase();
        let has_next = i + 1 < args.len();
        match low.as_str() {
            "--demo" => a.demo = true,
            "--hidden" => a.hidden = true,
            "--exit" => a.want_exit = true,
            "--keyboard" => a.page = Some(Page::Keyboard),
            "--flash" => a.flash = true,
            "--bench-selftest" => a.bench_selftest = true,
            "--bench-state" if has_next => {
                i += 1;
                a.bench_pose = Some(args[i].to_ascii_lowercase());
            }
            "--settings" => a.settings = true,
            "--screenshot" if has_next => {
                a.screenshot = true;
                i += 1;
                a.shot_path = Some(args[i].clone());
            }
            "--set" if has_next => {
                i += 1;
                a.overrides.push(args[i].clone()); // --set Key=Value: this run only
            }
            "--page" if has_next => {
                i += 1;
                if let Some(p) = page_of(&args[i].to_ascii_lowercase()) {
                    a.page = Some(p);
                }
            }
            "--board" if has_next => {
                i += 1;
                platforms::set_board_override(&args[i]); // pretend to be another board (with --demo: what generic mode would build)
            }
            _ => {}
        }
        i += 1;
    }
    a
}

/// Runs the whole program and returns the exit code. Called by `src/ohman.rs`.
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = parse(&args);
    let low: Vec<String> = args.iter().map(|x| x.to_ascii_lowercase()).collect();
    let has = |f: &str| low.iter().any(|x| x == f);
    // The read-only diagnostic switches run before the single-instance guard: with Ohman already running, anything after it would
    // just signal the live window and exit, which made them silently do nothing.
    let diag = if has("--lamps") {
        Some(crate::cli::lamps())
    } else if has("--support") {
        Some(crate::cli::support(a.demo))
    } else if has("--driver") {
        Some(crate::cli::driver(a.demo, has("--fantest")))
    } else {
        None
    };
    if let Some(r) = diag {
        return match r {
            Ok(()) => 0,
            Err(e) => {
                log::write(&format!("diagnostic switch failed: {e:#}"));
                1
            }
        };
    }
    let demo = a.demo || a.screenshot; // screenshots never touch firmware and may run beside a live instance
    // a simulated instance is its own app: it can sit next to the real one, and --exit aimed at one never stops the other
    let instance = match instance::acquire(demo, a.want_exit) {
        Start::Running => return 0, // the first instance was asked to show its panel (or to exit)
        Start::First(i) => i,
    };
    if a.want_exit {
        return 0;
    }
    // every panic goes to the log (C# UnhandledException / DispatcherUnhandledException)
    std::panic::set_hook(Box::new(|info| log::write(&format!("UNHANDLED: {info}"))));

    let elevated = unsafe { IsUserAnAdmin() } != 0;
    let hw: Arc<dyn Hardware> = if demo || !elevated {
        Arc::new(DemoHardware::new())
    } else {
        match Bios::open() {
            Ok(b) => Arc::new(b),
            Err(e) => {
                log::write(&format!("no HP mailbox ({e:#}): simulated hardware"));
                Arc::new(DemoHardware::new())
            }
        }
    };
    log::write(&format!(
        "---- {} {} start · elevated={} · hardware={}{}",
        meta::APP_NAME,
        meta::VERSION,
        elevated,
        if hw.is_demo() { "demo" } else { "bios" },
        if a.hidden { " · hidden" } else { "" }
    ));

    let mut settings = Settings::load();
    for o in &a.overrides {
        if let Some(eq) = o.find('=') {
            if eq > 0 {
                settings.apply(&o[..eq], &o[eq + 1..]);
            }
        }
    }
    if !a.overrides.is_empty() || a.screenshot {
        settings.no_persist = true;
    }
    let hidden = a.hidden || settings.start_hidden;
    let display_name = if settings.name.trim().is_empty() { meta::APP_NAME.to_string() } else { settings.name.trim().to_string() };
    let dead_zone = settings.dead_zone;

    let engine = Engine::new(hw, settings);
    engine.init();
    let sensors = Arc::new(Sensors::new());
    {
        // Sensors.CpuSource: asked on every tick, because the engine opens and closes the CPU registers as the driver comes and goes
        let eng = engine.clone();
        sensors.set_cpu_source(move || eng.lock().cpu.clone());
    }
    sensors.set_dead_zone_hint(dead_zone);
    sensors.start();

    // A panic inside the window code (winit, egui, a page) must not skip the hand-back: C# had a dispatcher handler that kept the app
    // alive, a Rust panic would unwind out of here and leave the fans/OGH exactly as the app had them. Caught here, then the normal exit path.
    // C# `--settings` with `--screenshot`: the shot shows the Settings page (an explicit --page wins)
    let page = a.page.or(if a.screenshot && a.settings { Some(Page::Settings) } else { None });
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        app::run_with(
            engine.clone(),
            sensors.clone(),
            &display_name,
            Some(instance),
            StartOpts { hidden: hidden && !a.screenshot, page, flash: a.flash, bench_pose: a.bench_pose.clone(), bench_selftest: a.bench_selftest, screenshot: a.shot_path.clone() },
        )
    }));
    let result: Result<(), String> = match run {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("the window stopped unexpectedly".to_string()),
    };
    log::write("window closed: park and stop");
    engine.park();
    engine.dispose();
    sensors.dispose();
    match result {
        Ok(()) => 0,
        Err(e) => {
            log::write(&format!("window init failed: {e}"));
            error_box(&format!("{} could not build its window:\n\n{e}\n\nSee {}.log.", meta::APP_NAME, meta::FILE_STEM));
            1
        }
    }
}
