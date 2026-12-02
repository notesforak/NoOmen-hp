// SPDX-License-Identifier: GPL-3.0-or-later
//! ohman-cli: probe and test tool. Run as administrator.
//!   ohman-cli read   read-only check of the HP BIOS mailbox and the platform profile (writes nothing)
//!   ohman-cli demo   runs the whole engine against SIMULATED hardware for ~20 s (writes nothing to the laptop; no state file)
//!   ohman-cli driver read-only check of the PawnIO driver: CPU registers (temp, limits, throttle, watts, clock) and the EC map
//!                    check (reads only; the EC is never opened on 2025 OMEN MAX boards)
//!   ohman-cli report  read-only SUPPORT REPORT of this laptop (support::report): board, BIOS answers, driver, OGH logs; saved to
//!                    support_report.txt. The engine is started in probe-only mode: nothing is applied or written
//!   ohman-cli live [fan]  drives the REAL firmware (item 4): Balanced mode + Auto fans for ~12 s, then hands the fans back. `fan` adds
//!                    a 15 s Max-fan test. No state file, no Windows power slider, OMEN Gaming Hub and the keyboard are left alone
//! (Item 4 in PROGRESS.md grows this further: set / fans / guard test and the other Program.cs flags still to come.)
#![cfg(windows)]

use ohman_rs::bios::Bios;
use ohman_rs::engine::Engine;
use ohman_rs::engine::settings::{FanMode, Settings};
use ohman_rs::hardware::{DemoHardware, Hardware};
use ohman_rs::platforms;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

fn main() {
    // Program.cs: the read-only diagnostic switches come first, before anything starts (they run beside a live Ohman)
    let low: Vec<String> = std::env::args().skip(1).map(|a| a.to_ascii_lowercase()).collect();
    let flag = |f: &str| low.iter().any(|a| a == f);
    let diag = if flag("--lamps") {
        Some(ohman_rs::cli::lamps())
    } else if flag("--support") {
        Some(ohman_rs::cli::support(flag("--demo")))
    } else if flag("--driver") {
        Some(ohman_rs::cli::driver(flag("--demo"), flag("--fantest")))
    } else {
        None
    };
    if let Some(result) = diag {
        if let Err(error) = result {
            eprintln!("FAILED: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    let arg = std::env::args().nth(1).unwrap_or_else(|| "read".into());
    let result = match arg.as_str() {
        "read" => read(),
        "demo" => demo(),
        "driver" => driver(),
        "report" => report(),
        "live" => live(std::env::args().nth(2).as_deref() == Some("fan")),
        "gui" => gui(std::env::args().nth(2).as_deref() == Some("demo")),
        _ => {
            eprintln!("usage: ohman-cli read | demo | driver | report | live [fan] | gui [demo] | --support | --driver [--fantest] | --lamps   (gui needs a build with --features gui)");
            std::process::exit(2);
        }
    };
    if let Err(error) = result {
        eprintln!("FAILED: {error:#}");
        std::process::exit(1);
    }
}

/// The window (item 7c). `gui demo` = simulated hardware, `gui` = the real firmware with the same no-trace settings as `live`
/// (no state file, no Windows power slider, OGH and keyboard untouched). Ends with park, like `live`.
#[cfg(feature = "gui")]
fn gui(demo: bool) -> anyhow::Result<()> {
    use ohman_rs::sensors::Sensors;
    // Program.cs: one instance per kind (real / demo). A second start shows the first one's panel; `--exit` asks it to quit.
    let want_exit = std::env::args().any(|a| a.eq_ignore_ascii_case("--exit"));
    let instance = match ohman_rs::instance::acquire(demo, want_exit) {
        ohman_rs::instance::Start::Running => {
            println!("already running: it was asked to {}", if want_exit { "exit" } else { "show its panel" });
            return Ok(());
        }
        ohman_rs::instance::Start::First(i) => i,
    };
    if want_exit {
        return Ok(());
    }
    let (hw, settings): (Arc<dyn Hardware>, Settings) = if demo {
        let mut s = Settings::default();
        s.no_persist = true;
        s.sync_win_power = false;
        (Arc::new(DemoHardware::new()), s)
    } else {
        (Arc::new(Bios::open()?), probe_settings())
    };
    let engine = Engine::new(hw, settings);
    let sensors = Arc::new(Sensors::new());
    engine.init();
    sensors.start();
    let result = ohman_rs::ui::app::run(engine.clone(), sensors.clone(), "NoOmen", Some(instance));
    println!("-- window closed: park and stop --");
    engine.park();
    engine.dispose();
    sensors.dispose();
    result.map_err(|e| anyhow::anyhow!("window: {e}"))
}

#[cfg(not(feature = "gui"))]
fn gui(_demo: bool) -> anyhow::Result<()> {
    anyhow::bail!("this build has no window: build with --features gui (BUILD_GUI.bat)")
}

fn line<T: std::fmt::Debug>(name: &str, value: anyhow::Result<T>) {
    match value {
        Ok(v) => println!("{name:<22} {v:?}"),
        Err(e) => println!("{name:<22} (no answer) {e:#}"),
    }
}

fn read() -> anyhow::Result<()> {
    let (board, model) = platforms::board_and_model();
    println!("model                  {model}");
    println!("board id               {board}");
    println!("desktop                {}", platforms::is_desktop());
    let bios = Bios::open()?;
    println!("mailbox                hpqBIntM found");
    println!("-- read-only queries (nothing is written) --");
    line("fan count (passive)", bios.get_fan_count_passive());
    line("fan speeds (x100rpm)", bios.get_fan_levels());
    line("fan table max", bios.get_fan_table_max());
    line("max fan on", bios.get_max_fan());
    line("ambient temp C", bios.get_temperature());
    line("gpu power", bios.get_gpu_power().map(|g| g.to_string()));
    line("graphics mode", bios.get_gpu_mode());
    let info = bios.get_system_info();
    line("system data", info.as_ref().map(|i| format!("valid={} policy={} pl4={} tdp={} gpu_modes={} raw={}", i.valid, i.thermal_policy, i.default_pl4, i.default_concurrent_tdp, i.gpu_modes, i.hex())).map_err(|e| anyhow::anyhow!("{e:#}")));
    println!("-- platform profile --");
    let info_ref = info.as_ref().ok();
    let profile = platforms::find(&board).or_else(|| platforms::generic(&board, info_ref));
    match profile {
        Some(p) => {
            println!("profile                {}", p.name);
            println!("modes eco/bal/perf/cool {:02X} {:02X} {:02X} {:02X}", p.mode_eco, p.mode_balanced, p.mode_performance, p.mode_cool);
            println!("tdp base               {}  power gain {}  gpu power {}", p.tdp_base, p.has_power_gain, p.has_gpu_power);
            println!("driver needed for      {:?}", p.driver_for);
            println!("ec candidate           {}", p.ec.is_some());
            println!("notes                  {}", p.notes);
        }
        None => println!("profile                none (board stays read-only)"),
    }
    Ok(())
}

/// Read-only look at the driver side: what PawnIO says, what the CPU registers report, whether the EC map fits this board.
/// Nothing here writes: no MSR write, no EC write, no fan command.
fn driver() -> anyhow::Result<()> {
    use ohman_rs::ec::{EmbeddedController, PawnIoEcPorts};
    use ohman_rs::engine::driver::version_text;
    use ohman_rs::{cpu, driver as pawnio};
    let (board, model) = platforms::board_and_model();
    println!("model                  {model}");
    println!("board id               {board}");
    println!("cpu vendor             {}", cpu::vendor());
    let Some(version) = pawnio::installed_version() else {
        println!("pawnio                 not installed (nothing more to check)");
        return Ok(());
    };
    println!("pawnio                 {} (needs {}+)  service {}", version_text(version), version_text(pawnio::MIN_VERSION), pawnio::service_state());
    println!("-- CPU registers (reads only) --");
    let mut die = f64::NAN;
    let cpu_regs = match cpu::open() {
        Ok(c) => Some(c),
        Err(e) => {
            println!("cpu registers         unavailable: {} (device absent: {})", e.why, e.device_absent);
            None
        }
    };
    if let Some(c) = &cpu_regs {
        for i in 0..4 {
            let t = c.poll()?;
            println!(
                "poll {i}  die {:.1} C  tjmax {}  PL1 {:.0} W ({})  PL2 {:.0} W ({})  locked {}  power {:.1} W  clock {:.0} MHz  throttle '{}'",
                t.die_temp, t.tj_max, t.pl1, t.pl1_on, t.pl2, t.pl2_on, t.pl_locked, t.watts, t.mhz, t.throttle
            );
            if !t.die_temp.is_nan() && (die.is_nan() || t.die_temp < die) {
                die = t.die_temp;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        println!("describe               {}", c.describe());
    }
    println!("-- EC map check (reads only) --");
    if ["8D41", "8D42", "8D87", "8D88"].contains(&board.to_ascii_uppercase().as_str()) {
        println!("ec                     2025 OMEN MAX board: the EC is never opened");
        return Ok(());
    }
    let profile = platforms::find(&board).or_else(|| platforms::generic(&board, None));
    let Some(map) = profile.and_then(|p| p.ec.clone()) else {
        println!("ec                     no EC map for this board (not opened)");
        return Ok(());
    };
    let module = match pawnio::open("LpcACPIEC") {
        Ok(m) => m,
        Err(e) => {
            println!("ec                     module unavailable: {}", e.why);
            return Ok(());
        }
    };
    let ec = EmbeddedController::new(Box::new(PawnIoEcPorts::new(module)), map.clone());
    let rpm: Vec<i32> = Bios::open().ok().and_then(|b| b.get_fan_levels().ok()).map(|a| a.to_vec()).unwrap_or_default();
    println!("map                    {}", map.name);
    println!("mailbox fan levels     {rpm:?}  (x100 rpm)");
    println!("cpu die for the check  {die:.1} C");
    println!("ec reading             {:?}", ec.read());
    match ec.verify(&rpm, die) {
        Ok(proof) => println!("verdict                FITS: {proof}"),
        Err(why) => println!("verdict                DOES NOT FIT: {why}"),
    }
    Ok(())
}

fn status(e: &Engine, tag: &str) {
    let fan = e.sg().cur().fan;
    let fans = e.hw.get_fan_levels().map(|f| format!("{}/{}", f[0], f[1])).unwrap_or_else(|_| "?".to_string());
    println!(
        "[{tag}] mode={} fan={:?} fans={} guard_active={} tdp={} read_only={}",
        e.mode_name(),
        fan,
        fans,
        e.guard_active.load(Ordering::SeqCst),
        e.current_tdp(),
        e.read_only()
    );
}

fn wait(secs: u64) {
    std::thread::sleep(Duration::from_secs(secs));
}

/// Settings for runs against the real laptop that must leave no trace: no state file, no Windows power slider, OMEN Gaming Hub
/// and the keyboard untouched.
fn probe_settings() -> Settings {
    let mut s = Settings::default();
    s.no_persist = true;
    s.sync_win_power = false;
    s.suppress_ogh = false;
    s.hide_light = true;
    s
}

/// Read-only support report (Support.cs `Report`). The engine only detects (`init_apply(false)`): no mode byte, fan level, refresh
/// rate or keyboard colour is written.
fn report() -> anyhow::Result<()> {
    let hw: Arc<dyn Hardware> = Arc::new(Bios::open()?);
    let engine = Engine::new(hw, probe_settings());
    engine.init_apply(false);
    let text = ohman_rs::support::report(&engine);
    engine.dispose();
    println!("{text}");
    match std::fs::write("support_report.txt", text.as_bytes()) {
        Ok(()) => println!("-- saved to support_report.txt --"),
        Err(e) => println!("-- could not save support_report.txt: {e} --"),
    }
    Ok(())
}

/// The engine on the REAL firmware, short and fully reversible: Balanced mode, Auto fans, the heartbeat and the thermal guard
/// running; with `fan`, also Max fan for 15 s and back. Ends with park (fans handed back to the firmware's own curve).
fn live(with_fan: bool) -> anyhow::Result<()> {
    let hw: Arc<dyn Hardware> = Arc::new(Bios::open()?);
    let engine = Engine::new(hw, probe_settings());
    engine.on_toast(|m, err| println!("  toast{}: {m}", if err { " (error)" } else { "" }));
    println!("-- LIVE: engine start on the real firmware --");
    engine.init();
    status(&engine, "started");
    wait(6);
    status(&engine, "running");
    if with_fan {
        println!("-- Max fan for 15 s: the fans should go loud --");
        engine.set_fan(FanMode::Max, 0, 0, true);
        wait(8);
        status(&engine, "max fan");
        wait(7);
        println!("-- fans back to Auto --");
        engine.set_fan(FanMode::Auto, 0, 0, true);
        wait(6);
        status(&engine, "auto again");
    }
    println!("-- park and stop (fans handed back to the firmware) --");
    engine.park();
    engine.dispose();
    println!("done");
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(text) = std::fs::read_to_string(dir.join("noomen.log")) {
                println!("-- last lines of noomen.log --");
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(40)..] {
                    println!("{l}");
                }
            }
        }
    }
    Ok(())
}

/// The whole engine on simulated hardware: nothing reaches the real firmware, the state file is not written, Windows' power
/// slider is left alone. Output here, details in ohman.log beside the exe.
fn demo() -> anyhow::Result<()> {
    let mut s = Settings::default();
    s.no_persist = true; // never write the state file
    s.sync_win_power = false; // never touch the Windows power-mode slider
    let engine = Engine::new(Arc::new(DemoHardware::new()), s);
    engine.on_toast(|m, err| println!("  toast{}: {m}", if err { " (error)" } else { "" }));
    println!("-- engine start on simulated hardware --");
    engine.init();
    status(&engine, "started");
    wait(1);
    println!("-- set mode Performance --");
    engine.set_mode(2, true);
    wait(1);
    status(&engine, "performance");
    println!("-- Max fan (the 5 s fan tick keeps it alive) --");
    engine.set_fan(FanMode::Max, 0, 0, true);
    wait(6);
    status(&engine, "max fan");
    println!("-- fans back to Auto, power gain +5 W --");
    engine.set_fan(FanMode::Auto, 0, 0, true);
    engine.set_tdp_offset(5, true);
    wait(6);
    status(&engine, "auto");
    println!("-- screen off / on (hand the fans to the firmware and back) --");
    engine.on_display(false);
    wait(1);
    engine.on_display(true);
    wait(5);
    status(&engine, "display back");
    println!("-- park and stop --");
    engine.park();
    engine.dispose();
    println!("done");
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(text) = std::fs::read_to_string(dir.join("noomen.log")) {
                println!("-- last lines of noomen.log --");
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(40)..] {
                    println!("{l}");
                }
            }
        }
    }
    Ok(())
}
