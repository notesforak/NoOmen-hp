// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs 2026-2160: OMEN Gaming Hub takeover (kill, scheduled tasks), the OMEN key event watcher and handler,
// graphics mode, display refresh rate.
//
// PORT-NOTE: C# kills processes with Process.Kill; here `taskkill /F /IM` does the same (no extra crate, no Win32 signatures
// to get wrong). Scheduled tasks go through schtasks.exe exactly as in C#, with the same 5 s limits.
// PORT-NOTE: C# ManagementEventWatcher is replaced by a thread that waits on an ExecNotificationQuery enumerator for
// `SELECT * FROM hpqBEvnt` in root\wmi, one second at a time so it notices shutdown.

use super::settings::KeyAction;
use super::{Engine, GPU_MODE_NAMES};
use crate::log;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Run a console program with no window and wait at most `limit_ms`. Ok((exit code, stdout)); a program that does not finish is
/// killed and reported as Err("timed out").
fn run_limited(exe: &str, args: &[&str], limit_ms: u64) -> Result<(i32, String), String> {
    // System32 copy first: a bare name is searched in the exe's own folder first, and this runs with the admin token
    let mut child = Command::new(crate::net::system32_tool(exe, exe))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut o) = out {
            let mut buf = Vec::new();
            let _ = o.read_to_end(&mut buf);
            s = String::from_utf8_lossy(&buf).to_string();
        }
        s
    });
    let deadline = Instant::now() + Duration::from_millis(limit_ms);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = reader.join().unwrap_or_default();
                return Ok((status.code().unwrap_or(-1), text));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return Err("timed out".to_string());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

impl Engine {
    // ---------- OGH suppression ----------
    // OGH's key handler (OmenCommandCenterBackground) is launched at logon by HP's "OmenInstallMonitor" scheduled tasks (its own
    // startup task is disabled). Taking over the key = stop both processes now and disable those tasks so they do not come back at
    // the next logon. Turning the switch off re-enables the tasks.
    pub fn kill_ogh(&self) {
        for name in ["OmenCommandCenterBackground", "OmenInstallMonitor"] {
            let image = format!("{name}.exe");
            match run_limited("taskkill.exe", &["/F", "/IM", &image], 5000) {
                Ok((0, _)) => log::write(&format!("stopped {name}")),
                Ok(_) => {} // not running
                Err(e) => log::write(&format!("kill {name}: {e}")),
            }
        }
    }

    pub fn set_ogh_tasks(&self, disable: bool) {
        if self.hw.is_demo() {
            return;
        }
        let csv = match run_limited("schtasks.exe", &["/Query", "/FO", "CSV", "/NH"], 5000) {
            Ok((_, text)) => text,
            Err(e) => {
                log::write(&format!("schtasks query {e}"));
                String::new()
            }
        };
        let mut n = 0;
        for line in csv.split('\n') {
            if !line.to_ascii_lowercase().starts_with("\"\\omeninstallmonitor") {
                continue;
            }
            let Some(task) = line.split('"').nth(1) else { continue };
            let flag = if disable { "/DISABLE" } else { "/ENABLE" };
            match run_limited("schtasks.exe", &["/Change", "/TN", task, flag], 5000) {
                Ok((0, _)) => n += 1,
                Ok((rc, _)) => log::write(&format!("schtasks {task} rc={rc}")),
                Err(e) => log::write(&format!("schtasks {task} {e}")),
            }
        }
        log::write(&format!("{} {} OmenInstallMonitor task(s)", if disable { "disabled" } else { "re-enabled" }, n));
    }

    pub fn set_ogh_suppression(&self, on: bool) {
        {
            let mut s = self.sg();
            s.suppress_ogh = on;
            s.save();
        }
        if self.hw.is_demo() {
            self.say("Simulated hardware: OMEN Gaming Hub is left alone");
            self.changed();
            return;
        }
        if self.read_only() {
            self.say("Unsupported board: OMEN Gaming Hub keeps the key");
            self.changed();
            return;
        }
        if on {
            self.kill_ogh();
            self.set_ogh_tasks(true);
            // C# Program.DisplayName: the owner's own name for the app when set (Settings.Name), else Ohman
            let name = {
                let s = self.sg();
                if s.name.trim().is_empty() { crate::meta::APP_NAME.to_string() } else { s.name.trim().to_string() }
            };
            self.say(&format!("The OMEN key now belongs to {name}"));
        } else {
            self.set_ogh_tasks(false);
            self.say("OMEN Gaming Hub's launcher restored at next logon");
        }
    }

    // ---------- OMEN key ----------
    pub(crate) fn start_key_watcher(&self) {
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("hpqBEvnt".into()).spawn(move || {
            // The subscription lives on this thread: connect, subscribe and wait all happen here.
            let ns = match crate::wmi::Namespace::connect("root\\wmi") {
                Ok(n) => n,
                Err(e) => {
                    log::write(&format!("hpqBEvnt watcher failed: {e}"));
                    return;
                }
            };
            let watch = match ns.watch("SELECT * FROM hpqBEvnt") {
                Ok(w) => w,
                Err(e) => {
                    log::write(&format!("hpqBEvnt watcher failed: {e}"));
                    return;
                }
            };
            log::write("hpqBEvnt watcher started");
            loop {
                match me.upgrade() {
                    Some(e) if !e.stopping.load(Ordering::SeqCst) => {}
                    _ => return,
                }
                match watch.next(1000) {
                    Ok(Some(obj)) => {
                        // C# Convert.ToUInt32 of EventID / EventData; an event without them is ignored
                        if let (Some(id), Some(data)) = (obj.u32("EventID"), obj.u32("EventData")) {
                            if let Some(e) = me.upgrade() {
                                e.on_bios_event(id, data);
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::write(&format!("hpqBEvnt watcher stopped: {e}"));
                        return;
                    }
                }
            }
        });
    }

    pub(crate) fn stop_key_watcher(&self) {
        // The watcher thread ends on its own: dispose/park set `stopping` first and it checks every second.
    }

    /// One hpqBEvnt event (C# OnBiosEvent). Called from the watcher thread, never with the engine lock held.
    pub fn on_bios_event(&self, id: u32, data: u32) {
        self.last_event_id.store(id as i32, Ordering::Relaxed);
        self.last_event_data.store(data as i32, Ordering::Relaxed);
        log::write(&format!("hpqBEvnt id={id} data={data}"));
        self.fire_any_key(id, data);
        if self.learning.load(Ordering::SeqCst) {
            if id == 131073 {
                return; // power/AC notification, not a key
            }
            self.learning.store(false, Ordering::SeqCst);
            {
                let mut s = self.sg();
                s.key_id = id;
                s.key_data = data;
                s.save();
            }
            self.say(&format!("OMEN key bound to event {id}/{data}"));
            self.changed();
            return;
        }
        // Fn backlight key: the firmware already toggled, mirror it (OGH: EventID 13)
        if id == 13 && self.light_present() && self.sg().light != 2 {
            {
                let mut s = self.sg();
                s.light = if data == 0 { 0 } else { 1 };
                s.save();
            }
            self.changed();
            return;
        }
        // The learned value wins, else the profile's. (Read in this order, never holding settings while taking the engine
        // lock: the engine lock comes first everywhere else.)
        let (kid, kdata) = {
            let s = self.sg();
            (s.key_id, s.key_data)
        };
        let (want_id, want_data) = {
            let st = self.lock();
            if kid != 0 { (kid, kdata) } else { (st.p.key_event_id, st.p.key_event_data) }
        };
        if id != want_id || data != want_data {
            return;
        }
        {
            let mut st = self.lock();
            if st.last_key.is_some_and(|t| t.elapsed().as_millis() < 400) {
                return; // the key fires twice per press
            }
            st.last_key = Some(Instant::now());
        }
        let (suppress, action) = {
            let s = self.sg();
            (s.suppress_ogh, s.key)
        };
        let supported = self.lock().supported;
        if suppress && !self.hw.is_demo() && supported {
            self.kill_ogh();
        }
        if action == KeyAction::Off {
            return;
        }
        self.fire_key(action);
    }

    // ---------- graphics mode ----------
    /// Writes the graphics mode the way OGH does on this generation; the firmware applies it at the next restart.
    pub fn set_gpu_mode(&self, mode: i32) -> bool {
        if !(0..=3).contains(&mode) || !self.gpu_mode_offered(mode) {
            return false;
        }
        let ok = {
            let mut st = self.lock();
            let ok = self.try_(&mut st, "Graphics mode", |h| h.set_gpu_mode(mode));
            if ok {
                st.gpu_mode_pending = mode;
            }
            ok
        };
        if ok {
            log::write(&format!("graphics mode {} written; live after a restart", GPU_MODE_NAMES[mode as usize]));
        }
        self.changed();
        ok
    }

    // ---------- display refresh rate ----------
    // A switch the display driver refuses at the moment of a power change (rc -5 on unplug, while the same call from the button a
    // minute later worked, #103) is asked again on the next few heartbeats instead of never.
    pub(crate) fn apply_refresh_rate(&self, on_battery: bool, retry: bool) {
        let rates = crate::display::rates();
        if rates.len() < 2 {
            self.lock().refresh_tries_left = 0;
            return;
        }
        // 1.3.1 offered 48 Hz next to 60, and on 8D2F (#81) that mode reads 48 while the panel stays at 144. The button is gone;
        // a rate saved from it moves to 60 once, rather than being reapplied unseen.
        let (rh, low) = {
            let mut s = self.sg();
            if s.refresh_hz > 0 && s.refresh_hz < 60 && rates.contains(&60) {
                log::write(&format!("refresh rate: saved {} Hz is below 60 on a panel that has 60; now 60", s.refresh_hz));
                s.refresh_hz = 60;
                s.save();
            }
            (s.refresh_hz, s.low_hz_on_battery)
        };
        let want = if low && on_battery {
            crate::display::battery_hz()
        } else if rh > 0 {
            rh
        } else if low {
            crate::display::highest_hz() // we lowered it, so we put it back
        } else {
            0
        };
        if want <= 0 || crate::display::current_hz() == want {
            self.lock().refresh_tries_left = 0;
            return;
        }
        let ok = crate::display::set_hz(want);
        let mut st = self.lock();
        st.refresh_tries_left = if ok {
            0
        } else if retry {
            st.refresh_tries_left - 1
        } else {
            4 // four more goes, one a heartbeat (about three minutes)
        };
    }

    pub fn set_refresh_rate(&self, hz: i32) {
        self.lock().refresh_tries_left = 0; // the owner's own pick wins over a pending retry
        {
            let mut s = self.sg();
            s.refresh_hz = hz;
            s.save();
        }
        if crate::display::set_hz(hz) {
            self.say(&format!("{hz} Hz"));
        } else {
            self.fire_toast(&format!("Could not switch to {hz} Hz"), true);
        }
        self.changed();
    }
}
