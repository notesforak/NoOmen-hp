// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs 1196-1310: the engine's side of the driver: init_driver, close_driver, choose_route.
// The PawnIO side (find, install, open, load module) is driver.rs at the crate root (item 5a), the EC is ec.rs (5b), the CPU
// registers cpu.rs (5c). init_driver, close_driver and choose_route are all here.

use super::{Engine, FanRoute, Inner};
use crate::cpu::{self, DemoCpu};
use crate::driver::{self as pawnio, Version};
use crate::ec::{DemoEcPorts, EcMap, EmbeddedController, PawnIoEcPorts};
use crate::log;
use crate::platform::DriverFor;
use std::sync::Arc;
use std::time::Duration;

/// C# `Version.ToString()` for what PawnIO writes: "2.2.0" rather than "2.2.0.0".
pub fn version_text(v: Version) -> String {
    let mut parts = vec![v.0, v.1, v.2, v.3];
    while parts.len() > 3 && *parts.last().unwrap_or(&1) == 0 {
        parts.pop();
    }
    parts.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".")
}

/// C# `Engine.EcPairPath`: where the fan test records which register pair moved the fans: "rpm" or "percent".
pub fn ec_pair_path() -> std::path::PathBuf {
    log::path().parent().map(|p| p.join("ecpair.txt")).unwrap_or_else(|| std::path::PathBuf::from("ecpair.txt"))
}

impl Engine {
    /// Open what the driver offers on this machine: the CPU's registers always, the EC only where the profile carries a map.
    /// Nothing here writes. Called at init and again after an install. Caller holds the lock.
    pub(crate) fn init_driver(&self, st: &mut Inner) {
        self.close_driver(st);
        st.driver_why.clear();
        st.ec_proof.clear();
        if self.hw.is_demo() {
            // A simulated board that asks for the driver simulates not having it, so the preview shows the row its owner would see.
            if st.p.driver_for != DriverFor::NONE {
                st.driver_why = "not installed".to_string();
                return;
            }
            st.cpu = Some(Arc::new(DemoCpu::new()));
            st.ec = Some(Arc::new(EmbeddedController::new(Box::new(DemoEcPorts::new()), EcMap::legacy())));
            st.ec_verified = true;
            st.ec_proof = "simulated".to_string();
            self.choose_route(st);
            return;
        }
        let version = pawnio::installed_version();
        let driver_use = self.sg().driver_use;
        if !driver_use {
            st.driver_why = "switched off".to_string();
            return;
        }
        let Some(version) = version else {
            st.driver_why = "not installed".to_string();
            return;
        };
        if version < pawnio::MIN_VERSION {
            st.driver_why = format!("PawnIO {} is older than {}; update it", version_text(version), version_text(pawnio::MIN_VERSION));
            return;
        }
        let vtxt = version_text(version);
        let mut device_absent = false;
        match cpu::open() {
            Ok(c) => {
                st.cpu = Some(c);
                let mut g = self.sg();
                if g.driver_restart_pending {
                    g.driver_restart_pending = false;
                    g.save();
                }
            }
            Err(e) => {
                let svc = pawnio::service_state();
                st.driver_why = if e.why.is_empty() { "unavailable".to_string() } else { e.why.clone() };
                log::write(&format!("driver: CPU registers unavailable: {} \u{b7} service {}", st.driver_why, svc));
                // "Restart to finish" is only true while the service is registered and not yet started. Once it is running the
                // restart has happened and something else is wrong; if it is not registered at all the install never took.
                let pending = {
                    let mut g = self.sg();
                    if g.driver_restart_pending && svc != "stopped" && svc != "starting" {
                        g.driver_restart_pending = false;
                        g.save();
                    }
                    g.driver_restart_pending
                };
                if !pending && svc != "running" {
                    st.driver_why.push_str(&format!(" \u{b7} the PawnIO service is {svc}"));
                }
                // Only a device that cannot be opened means the driver itself is not there. A module the driver rejected says
                // nothing about the EC, which is its own module and on the boards that need it the whole reason for the driver.
                device_absent = e.device_absent;
            }
        }
        if device_absent {
            return;
        }
        if st.p.ec.is_some() {
            match pawnio::open("LpcACPIEC") {
                Err(e) => log::write(&format!("driver: EC module unavailable: {}", e.why)),
                Ok(m) => {
                    // Nothing is written until the controller has recognised its own registers here, checked against two readings
                    // of this machine we already have: the firmware's fan speeds and the CPU's own temperature.
                    let map = st.p.ec.clone().unwrap_or_else(EcMap::legacy);
                    let ec = EmbeddedController::new(Box::new(PawnIoEcPorts::new(m)), map);
                    // Which register pair drives the fans is only knowable by driving them, which the fan test does in its own
                    // process and leaves in ecpair.txt.
                    if let Ok(text) = std::fs::read_to_string(ec_pair_path()) {
                        match text.trim() {
                            "percent" => {
                                ec.set_use_percent(true);
                                if let Some(m) = st.p.ec.as_mut() {
                                    m.use_percent = true;
                                }
                                log::write("driver: fan levels go to the percent pair (measured by the fan test)");
                            }
                            "rpm" => {
                                ec.set_use_percent(false);
                                if let Some(m) = st.p.ec.as_mut() {
                                    m.use_percent = false;
                                }
                            }
                            _ => {}
                        }
                    }
                    let rpm: Vec<i32> = self.hw.get_fan_levels().map(|a| a.to_vec()).unwrap_or_default();
                    // The coolest of three light polls. One reading caught the start-up spike on 8A4F (#93): 82 against an EC
                    // reading of 49, and the map was rejected for the whole session. The floor is the die's own temperature.
                    let mut die = f64::NAN;
                    if let Some(c) = &st.cpu {
                        for i in 0..3 {
                            if i > 0 {
                                std::thread::sleep(Duration::from_millis(150));
                            }
                            if let Ok(t) = c.poll_light() {
                                if !t.die_temp.is_nan() && (die.is_nan() || t.die_temp < die) {
                                    die = t.die_temp;
                                }
                            }
                        }
                    }
                    match ec.verify(&rpm, die) {
                        Ok(proof) => {
                            st.ec_verified = true;
                            st.ec_proof = proof;
                        }
                        Err(why) => {
                            st.ec_verified = false;
                            st.ec_proof = why;
                        }
                    }
                    log::write(&format!(
                        "driver: the EC map {} {}",
                        if st.ec_verified { "fits this board:" } else { "does NOT fit this board:" },
                        st.ec_proof
                    ));
                    st.ec = Some(Arc::new(ec));
                }
            }
        }
        let route = self.choose_route(st);
        let cpu_text = st.cpu.as_ref().map_or_else(|| "unavailable".to_string(), |c| c.describe());
        let ec_text = if st.ec.is_none() {
            "no map for this board".to_string()
        } else if st.ec_verified {
            st.p.ec.as_ref().map(|m| m.name.clone()).unwrap_or_default()
        } else {
            "map rejected".to_string()
        };
        log::write(&format!(
            "driver: PawnIO {vtxt} \u{b7} cpu={cpu_text} \u{b7} ec={ec_text} \u{b7} fan route {}",
            if route == FanRoute::Ec { "Ec" } else { "Mailbox" }
        ));
    }

    /// Exit, removal, switched off: as we found it.
    pub(crate) fn close_driver(&self, st: &mut Inner) {
        // Exit, removal, switched off: as we found it. Dropping the handles closes them.
        if let Some(c) = &st.cpu {
            c.restore_package_limits();
        }
        st.cpu = None;
        st.ec = None;
        st.ec_verified = false;
        st.route = FanRoute::Mailbox;
    }

    /// The route as of now. A refusal remembered from an earlier session is not one yet: the mailbox is asked once first, and a
    /// refusal then gives up at once (refused_before), so a board that changed its mind is heard.
    pub(crate) fn ec_fan_route_now(st: &Inner) -> bool {
        st.p.driver_for.contains(DriverFor::FAN_LEVELS) || st.fan_levels_refused
    }

    /// Would a fan level ever go through the EC on this board? False wherever the firmware's own channel works, and there
    /// nothing may write the EC's fan registers: two writers with no arbitration is the whole of the 1.1 stopped-fans bug.
    pub fn ec_fan_route_wanted(&self) -> bool {
        let st = self.lock();
        Self::ec_fan_route_now(&st) || st.refused_before
    }

    /// Where fan levels should go: the EC only when this board's mailbox cannot take them, whether the profile said so or the
    /// firmware has just shown it, and only once the EC has proved it is the one the map describes.
    pub(crate) fn choose_route(&self, st: &mut Inner) -> FanRoute {
        let need = Self::ec_fan_route_now(st);
        let was = st.route;
        let usable = st.ec.as_ref().is_some_and(|e| !e.resting());
        st.route = if usable && st.ec_verified && need { FanRoute::Ec } else { FanRoute::Mailbox };
        // A route taking over starts clean: fan_write_failures counts mailbox refusals, and three of them back auto_tick off to
        // once a minute, which on the one board this route rescues is permanent.
        if st.route == FanRoute::Ec && was != FanRoute::Ec {
            st.fan_write_failures = 0;
            st.fan_failure_shown = false;
            st.ec_failures = 0;
            log::write("fan route: EC");
        }
        st.route
    }
}

impl Engine {
    /// C# `DriverReady`: the CPU registers or a verified EC are open.
    pub fn driver_ready(&self) -> bool {
        let st = self.lock();
        st.cpu.is_some() || (st.ec.is_some() && st.ec_verified)
    }

    fn set_driver_progress(&self, s: &str) {
        *self.driver_progress.lock().unwrap_or_else(|e| e.into_inner()) = s.to_string();
    }

    pub fn driver_progress_text(&self) -> String {
        self.driver_progress.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The line the Home page shows, or None when there is nothing to ask for: the driver is in and working, the owner closed
    /// the note on this version, or this board has nothing to gain from it.
    pub fn driver_nudge(&self) -> Option<String> {
        if self.driver_busy.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        let (ready, fans) = {
            let st = self.lock();
            let ready = st.cpu.is_some() || (st.ec.is_some() && st.ec_verified);
            let fans = st.p.driver_for.contains(DriverFor::FAN_LEVELS) || ((Self::ec_fan_route_now(&st) || st.refused_before) && st.p.ec.is_some());
            (ready, fans)
        };
        let (use_driver, dismissed, pending) = {
            let g = self.sg();
            (g.driver_use, g.driver_nudge_dismissed == crate::meta::VERSION, g.driver_restart_pending)
        };
        if ready || !use_driver || dismissed {
            return None;
        }
        if pending {
            return Some("Restart Windows to finish installing the driver".to_string());
        }
        if self.cpu_blind.load(std::sync::atomic::Ordering::SeqCst) {
            return Some("No CPU temperature without the driver".to_string());
        }
        if fans { Some("Fan levels on this board need a driver".to_string()) } else { None }
    }

    pub fn dismiss_driver_nudge(&self) {
        {
            let mut g = self.sg();
            g.driver_nudge_dismissed = crate::meta::VERSION.to_string();
            g.save();
        }
        self.changed();
    }

    /// Download, verify and install the driver, then open it. Runs on the caller's thread and takes as long as the download
    /// takes; the row in Settings follows `driver_progress_text`.
    pub fn install_driver(&self) {
        use std::sync::atomic::Ordering;
        if self.driver_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.set_driver_progress("Starting...");
        {
            let mut g = self.sg();
            if !g.driver_use {
                g.driver_use = true; // asking for it is switching it on
                g.save();
            }
        }
        self.changed();
        let r = pawnio::install(&|step: &str| {
            self.set_driver_progress(step);
            self.changed();
        });
        match r {
            pawnio::DriverInstallResult::Installed => {
                {
                    let mut g = self.sg();
                    g.driver_installed_by_ohman = true;
                    g.driver_restart_pending = false;
                    g.save();
                }
                let (ready, why) = {
                    let mut st = self.lock();
                    let before = st.route;
                    self.init_driver(&mut st);
                    if st.route != before {
                        self.apply_fan_core(&mut st, false);
                    }
                    (st.cpu.is_some() || (st.ec.is_some() && st.ec_verified), st.driver_why.clone())
                };
                if ready {
                    self.say("Driver installed");
                } else {
                    self.say(&format!("Driver installed, but it could not be opened: {why}"));
                }
            }
            pawnio::DriverInstallResult::RestartNeeded => {
                {
                    let mut g = self.sg();
                    g.driver_installed_by_ohman = true;
                    g.driver_restart_pending = true;
                    g.save();
                }
                // Under the lock, like the other callers: this closes and reopens the CPU and EC modules, and the fan tick, the
                // guard or the heartbeat can be inside them on another thread.
                {
                    let mut st = self.lock();
                    self.init_driver(&mut st);
                    st.driver_why = "installed \u{b7} restart Windows to finish".to_string();
                }
                self.say("Driver installed \u{b7} restart Windows to finish");
            }
            pawnio::DriverInstallResult::Failed(error) => {
                let why = if error.is_empty() { "install failed".to_string() } else { error };
                self.lock().driver_why = why.clone();
                self.fire_toast(&format!("Driver install failed: {why}"), true);
            }
        }
        self.set_driver_progress("");
        self.driver_busy.store(false, Ordering::SeqCst);
        self.changed();
    }

    /// Remove the driver again. Ours to offer only when we put it there; another app may still be using it, which the dialog
    /// says before this is called. `reapply` false: called from a factory reset that has just handed the fans back, which must
    /// stay handed back.
    pub fn remove_driver(&self, reapply: bool) -> bool {
        use std::sync::atomic::Ordering;
        if self.driver_busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.set_driver_progress("Removing...");
        self.changed();
        {
            let mut st = self.lock();
            if st.route == FanRoute::Ec {
                self.release_ec_fans(&mut st, "driver removal");
            }
            self.close_driver(&mut st);
        }
        let res = pawnio::uninstall();
        if res.is_ok() {
            let mut g = self.sg();
            g.driver_installed_by_ohman = false;
            g.driver_restart_pending = false;
            g.save();
        }
        // Either way, re-read the machine: a failed removal re-opens the modules and may pick the EC route, and the fan tick must
        // not see that happen halfway through a write.
        {
            let mut st = self.lock();
            self.init_driver(&mut st);
            if let Err(e) = &res {
                st.driver_why = e.clone();
            }
        }
        match &res {
            Ok(()) => self.say("Driver removed"),
            Err(e) => self.fire_toast(&format!("Could not remove the driver: {e}"), true),
        }
        if reapply {
            let mut st = self.lock();
            self.apply_fan_core(&mut st, false);
        }
        self.set_driver_progress("");
        self.driver_busy.store(false, Ordering::SeqCst);
        self.changed();
        res.is_ok()
    }

    pub fn set_driver_use(&self, on: bool) {
        {
            let mut g = self.sg();
            g.driver_use = on;
            g.save();
        }
        {
            let mut st = self.lock();
            if st.route == FanRoute::Ec && !on {
                self.release_ec_fans(&mut st, "driver switched off");
            }
            self.init_driver(&mut st);
            self.apply_fan_core(&mut st, false);
        }
        self.changed();
    }
}
