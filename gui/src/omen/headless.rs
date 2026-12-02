//! The Omen HOST: this exe started with `--hidden`, with NO window and no window library (see background.rs).
//! It runs the same engine host as the dashboard (host.rs, keys.rs, bench_ctl.rs have no window code), the tray's Omen menu link
//! (omen.cmd / omen.status) and the hotkeys / OMEN key. This loop only keeps house, twice a second.
//! It ends in one of three ways:
//!  * Window: the tray's Open (`show`), the OMEN key's Show, or a benchmark that cannot start. The engine is stopped (fans handed to
//!    the firmware), then the dashboard window is started; it takes control again with the saved settings.
//!  * Release: a window the user started asked the host to let go (`release`); the host ends and starts nothing.
//!  * Quit: "Exit Omen" (Settings or the tray's Omen menu).

use super::host::{self, State};
use super::{background, bench_ctl, keys, tray_cmd};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

enum Next {
    Window,
    Release,
    Quit,
}

pub(super) fn run() {
    background::set_headless();
    background::set_resume(); // the host always wants Omen: it takes control once the read-only start is up
    ohman_rs::log::write("omen: background host started (no window)");
    let next = catch_unwind(AssertUnwindSafe(house_loop)).unwrap_or_else(|_| {
        ohman_rs::log::write("omen: the background host loop panicked; stopping");
        Next::Quit
    });
    // fans back to the firmware, hotkeys off, status files removed (the engine thread does the rest)
    super::shutdown();
    match next {
        Next::Window => {
            ohman_rs::log::write("omen: handing over to the dashboard window");
            background::start_window();
        }
        Next::Release => ohman_rs::log::write("omen: released for a new dashboard window"),
        Next::Quit => ohman_rs::log::write("omen: background host ended"),
    }
}

fn house_loop() -> Next {
    loop {
        // starts the engine thread once, and tries again every 5 s while ohman.exe blocks it
        host::ensure_started();
        if host::snapshot().state == State::ReadOnly && background::auto_arm_due() {
            host::arm();
        }
        background::alive_tick();
        let show = tray_cmd::poll();
        if background::quit_requested() {
            return Next::Quit;
        }
        if background::release_requested() {
            return Next::Release;
        }
        tray_cmd::write_status();
        let key_show = keys::take_show();
        let bench_nav = bench_ctl::take_nav();
        if show || key_show || bench_nav {
            if key_show || bench_nav {
                background::set_landing(true); // the OMEN key and a benchmark want the Omen tab, not Battery
            }
            return Next::Window;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
