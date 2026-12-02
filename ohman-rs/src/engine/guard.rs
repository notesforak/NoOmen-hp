// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs 1804-2020: heartbeat, thermal guard, resume, display on/off, power source (eco on battery).
// All `st: &mut Inner` functions run under the engine lock (C# applySync). Lock order: inner -> settings (sg), never the reverse.
// Toasts and `changed()` are never fired while the inner lock is held (a handler may call back into the engine).

use super::fans::since;
use super::settings::FanMode;
use super::{choice_of, Engine, Inner, CHOICE_FAN};
use crate::log;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The guard's limits as they stand right now: the owner's where set, the profile's otherwise.
struct GuardSnap {
    cpu_hot: i32,
    chassis_hot: i32,
    cpu_safe: i32,
    chassis_safe: i32,
    hold: i32,
    stall_cpu: i32,
    stall_sum: i32,
    verified: bool,
}

fn t0(v: f64) -> String {
    if v.is_nan() { "?".to_string() } else { format!("{v:.0}") }
}

impl Engine {
    // ---------- heartbeat ----------
    pub(crate) fn heartbeat(&self) {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.heartbeat_inner()));
        if r.is_err() {
            log::write("heartbeat: panic");
        }
    }

    fn heartbeat_inner(&self) {
        let tries = self.lock().refresh_tries_left;
        if tries > 0 {
            self.apply_refresh_rate(self.on_battery.load(Ordering::Relaxed), true); // display work, not BIOS work: before the BIOS check
        }
        {
            let mut st = self.lock();
            if !st.bios_ok && !self.hw.is_demo() {
                return;
            }
            if self.stopping.load(Ordering::SeqCst) {
                return; // after the exit hand-off: a mode without the BIOS byte would undo it
            }
            if self.guard_active.load(Ordering::SeqCst) {
                self.guard_fans(&mut st);
            }
            // Read-only: no mode to pin, and try_ would log the skip on every heartbeat forever (8574, #97).
            if !self.read_only_st(&st) {
                let mb = self.mode_byte(&st);
                let fb = self.fans_by_bios();
                self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb)); // fans are handled by fan_tick; this only pins mode and power
            }
            self.apply_power_core(&mut st);
            self.retry_gpu_probe(&mut st);
            if st.gpu_write_failed && !self.gpu_asleep.load(Ordering::Relaxed) && Self::gpu_retry_due(&st) {
                self.apply_gpu_core(&mut st, false); // the current level, once the GPU can take it
            }
            st.last_heartbeat = Some(Instant::now());
        }
        let suppress = self.sg().suppress_ogh;
        let supported = self.lock().supported;
        if suppress && !self.hw.is_demo() && supported {
            self.kill_ogh();
        }
    }

    // ---------- the guard's limits ----------
    fn guard_snap(&self) -> GuardSnap {
        let st = self.lock();
        let s = self.sg();
        let g = &st.p.guard;
        let cpu_hot = if s.guard_cpu > 0 { s.guard_cpu } else { g.cpu_hot };
        let chassis_hot = if s.guard_chassis > 0 { s.guard_chassis } else { g.chassis_hot };
        GuardSnap {
            cpu_hot,
            chassis_hot,
            // release sits the same distance under the limit that the profile's does, so moving a limit moves both
            cpu_safe: cpu_hot - (g.cpu_hot - g.cpu_safe),
            chassis_safe: chassis_hot - (g.chassis_hot - g.chassis_safe),
            hold: if s.guard_hold > 0 { s.guard_hold } else { g.safe_seconds },
            stall_cpu: g.stall_cpu,
            stall_sum: g.stall_level_sum,
            verified: st.p.verified,
        }
    }
    pub fn guard_cpu_hot(&self) -> i32 {
        self.guard_snap().cpu_hot
    }
    pub fn guard_chassis_hot(&self) -> i32 {
        self.guard_snap().chassis_hot
    }
    pub fn guard_cpu_safe(&self) -> i32 {
        self.guard_snap().cpu_safe
    }
    pub fn guard_chassis_safe(&self) -> i32 {
        self.guard_snap().chassis_safe
    }
    pub fn guard_hold_seconds(&self) -> i32 {
        self.guard_snap().hold
    }
    pub fn guard_level(&self) -> i32 {
        self.sg().guard_level
    }

    pub fn set_guard_limits(&self, cpu: i32, chassis: i32, level: i32, hold: i32) {
        {
            let mut st = self.lock();
            {
                let mut s = self.sg();
                s.guard_cpu = if cpu == st.p.guard.cpu_hot { 0 } else { cpu };
                s.guard_chassis = if chassis == st.p.guard.chassis_hot { 0 } else { chassis };
                s.guard_level = level.max(0);
                s.guard_hold = if hold == st.p.guard.safe_seconds { 0 } else { hold };
                s.save();
            }
            if self.guard_active.load(Ordering::SeqCst) {
                self.guard_fans(&mut st);
            }
        }
        self.changed();
    }

    /// What the guard holds the fans at. A stalled fan gets max whatever the setting says: a level the fan is not taking is
    /// not a level, and max is the one command with its own path.
    pub(crate) fn guard_fans(&self, st: &mut Inner) {
        // Max when: no level is set; the fans are not answering; this board cannot take a level at all (turning max off and
        // then failing to write one is less cooling than before the guard fired); or the owner is already on Max, which the
        // guard must never undercut. FansByBios: on battery in Auto the firmware owns the levels and drops ours.
        let (glevel, fan) = {
            let s = self.sg();
            (s.guard_level, s.cur().fan)
        };
        if glevel <= 0 || st.guard_stalled || !Self::can_set_fan_levels(st) || self.fans_by_bios() || fan == FanMode::Max {
            self.max_fan(st, true, "Guard max fan");
            return;
        }
        // Never below what the owner's fan setting asks for right now (#102): not what was last written, the curve does not
        // tick while the guard holds.
        let want = self.mode_wants(st);
        let level = glevel.max(want[0].max(want[1]));
        self.max_fan(st, false, "Guard level");
        self.write_levels(st, level, level, "Guard level", 0);
    }

    /// The pair the current fan setting would write at today's temperatures, unstepped: Manual's levels or the curve's target
    /// (its fallback when no temperature is known).
    fn mode_wants(&self, st: &Inner) -> [i32; 2] {
        let (fan, f1, f2) = {
            let s = self.sg();
            (s.cur().fan, s.cur().fan1, s.cur().fan2)
        };
        if fan == FanMode::Manual {
            return [f1, f2];
        }
        let curve = if fan == FanMode::Custom { self.custom_curve(st) } else { st.p.curve.clone() };
        let (cpu, gpu, chassis) = {
            let l = self.lv();
            (l.cpu_temp, l.gpu_temp, l.guard_chassis)
        };
        let ir = if curve.use_chassis && chassis >= 0 { chassis as f64 } else { f64::NAN };
        self.target_for(&curve, cpu, gpu, ir)
    }

    /// Turning the guard off releases it at once; turning it on lets the next tick judge the machine.
    pub fn set_guard(&self, on: bool) {
        {
            let mut s = self.sg();
            s.guard = on;
            s.save();
        }
        if !on && self.guard_active.load(Ordering::SeqCst) {
            self.release_guard_state();
            let fan = self.sg().cur().fan;
            log::write(&format!("thermal guard switched off while engaged; fans back to {}", CHOICE_FAN[choice_of(fan)]));
        }
        self.changed();
    }

    /// Guard is no longer engaged: forget its state and give the fans back to the current mode's own setting.
    fn release_guard_state(&self) {
        self.guard_active.store(false, Ordering::SeqCst);
        let mut st = self.lock();
        st.guard_safe_since = None;
        st.guard_stalled = false;
        st.guard_ignored_ticks = 0;
        st.guard_hot_ticks = 0;
        st.guard_warm_ticks = 0;
        st.cur_level1 = -1; // unknown after max fan; the curve starts again from its floor
        st.cur_level2 = -1;
        if !self.stopping.load(Ordering::SeqCst) {
            self.apply_fan_core(&mut st, false); // the current mode's own fan setting, nothing saved
            st.last_fan_write = Some(Instant::now());
        }
    }

    fn guard_fans_locked(&self) {
        let mut st = self.lock();
        if !self.stopping.load(Ordering::SeqCst) {
            self.guard_fans(&mut st);
        }
    }

    // ---------- thermal guard ----------
    // Independent of everything else: every 10 s read the fans and the chassis sensor; with the CPU temperature the sensor loop
    // feeds in, force max fan when the CPU is hot, the chassis sensor is hot, or the fans read stalled while warm. Release only
    // after the hold time of cool readings.
    pub(crate) fn guard_tick(&self) {
        let ready = {
            let st = self.lock();
            st.bios_ok && !self.hw.is_demo() && !self.read_only_st(&st)
        };
        if !ready || self.stopping.load(Ordering::SeqCst) {
            return; // read-only boards: nothing to force, the firmware's own limits apply
        }
        let guard_on = self.sg().guard;
        if !guard_on {
            if self.guard_active.load(Ordering::SeqCst) {
                self.release_guard_state();
                self.changed();
            }
            // Still read the fans. This is the only tick that runs with the window closed, and somebody running Ohman in the
            // tray with the guard switched off has to be able to learn a ceiling too.
            let idle = {
                let _st = self.lock();
                self.hw.get_fan_levels()
            };
            if let Ok(f) = idle {
                self.note_fan_levels(f);
            }
            return;
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.guard_tick_on())) {
            Ok(Ok(())) => {}
            Ok(Err(ex)) => log::write(&format!("guard: {ex}")),
            Err(_) => log::write("guard: panic"),
        }
    }

    fn guard_tick_on(&self) -> anyhow::Result<()> {
        let (f, c) = {
            let _st = self.lock();
            (self.hw.get_fan_levels()?, self.hw.get_temperature()?)
        };
        self.note_fan_levels(f);
        self.lv().guard_chassis = c;
        let t = self.lv().cpu_temp;
        let gs = self.guard_snap();
        let cpu_known = !t.is_nan();
        // On a board nobody has verified, the chassis sensor may not mean what the profile's thresholds assume. Wait until it
        // has read cool once; until then the CPU and the stall test carry the guard on their own.
        let scale_known = {
            let mut st = self.lock();
            if c >= 0 && c < gs.chassis_safe {
                st.chassis_scale_known = true;
            }
            st.chassis_scale_known
        };
        let chassis_usable = gs.verified || scale_known;
        let hot = (cpu_known && t >= gs.cpu_hot as f64) || (chassis_usable && c >= gs.chassis_hot);
        let stalled = cpu_known && t >= gs.stall_cpu as f64 && f[0] >= 0 && f[1] >= 0 && (f[0] + f[1]) < gs.stall_sum;
        // Two ticks, not one: a single sample landing inside a spike used to force maximum fan on an idle laptop.
        let hot_ticks = {
            let mut st = self.lock();
            if hot || stalled { st.guard_hot_ticks += 1 } else { st.guard_hot_ticks = 0 }
            st.guard_hot_ticks
        };
        let active = self.guard_active.load(Ordering::SeqCst);
        if (hot || stalled) && !active && hot_ticks >= 2 {
            self.guard_active.store(true, Ordering::SeqCst);
            {
                let mut st = self.lock();
                st.guard_stalled = stalled;
                st.guard_safe_since = None;
            }
            log::write(&format!(
                "THERMAL GUARD engaged: cpu={} ambient={} fans={}/{}{}",
                t0(t),
                c,
                f[0],
                f[1],
                if stalled { " (stalled)" } else { "" }
            ));
            // "ambient", matching the Home page. Same 0x23 index 1 either way.
            let cpu_txt = if cpu_known { format!("{}°", t0(t)) } else { "?".to_string() };
            self.fire_toast(&format!("Thermal guard: fans to max (CPU {cpu_txt}, ambient {c}°)"), true);
            self.guard_fans_locked();
            self.changed();
        } else if active {
            // Max fan has been commanded on every tick since this engaged, so the firmware's own level readback should be
            // nowhere near zero. When it is, the command is not arriving, and a guard that keeps reporting "fans to max"
            // while the machine sits at 98 C is worse than no guard. It cannot fix this from here, but it must not be quiet.
            let ignored = {
                let mut st = self.lock();
                if f[0] >= 0 && f[1] >= 0 && (f[0] + f[1]) < gs.stall_sum { st.guard_ignored_ticks += 1 } else { st.guard_ignored_ticks = 0 }
                st.guard_ignored_ticks
            };
            if ignored == 3 {
                log::write(&format!(
                    "THERMAL GUARD is being ignored: commanded every tick and the firmware still reports {}/{}. Fan commands are not reaching the fans.",
                    f[0], f[1]
                ));
                self.fire_toast("The fans are not answering the thermal guard. Save your work and restart the machine.", true);
                // A level the fans are not taking is not a level. Max has its own command path; try it.
                self.lock().guard_stalled = true;
                self.guard_fans_locked();
            }
            let safe = (!cpu_known || t < gs.cpu_safe as f64) && (!chassis_usable || c < gs.chassis_safe);
            // One warm sample no longer restarts the hold. A sensor sitting a degree under its own threshold crosses it now
            // and then, and requiring unbroken cool readings meant the guard could hold max on a machine that had cooled.
            let warm = {
                let mut st = self.lock();
                if safe { st.guard_warm_ticks = 0 } else { st.guard_warm_ticks += 1 }
                st.guard_warm_ticks
            };
            if warm >= 2 {
                self.lock().guard_safe_since = None;
                self.guard_fans_locked();
            } else if !safe {
                self.guard_fans_locked();
            } else {
                let release = {
                    let mut st = self.lock();
                    if st.guard_safe_since.is_none() {
                        st.guard_safe_since = Some(Instant::now());
                        false
                    } else {
                        since(st.guard_safe_since) >= gs.hold as f64
                    }
                };
                if release {
                    let fan = self.sg().cur().fan;
                    log::write(&format!("thermal guard released; fan mode back to {}", CHOICE_FAN[choice_of(fan)]));
                    self.fire_toast("Thermal guard released", false);
                    self.release_guard_state();
                    self.changed();
                }
            }
        }
        Ok(())
    }

    // ---------- resume / display / power source ----------
    pub fn on_resume(&self) {
        // firmware state is lost across sleep; re-apply after the WMI provider is back
        let me = self.me.clone();
        let _ = std::thread::Builder::new().name("resume".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(4000));
            if let Some(e) = me.upgrade() {
                if e.stopping.load(Ordering::SeqCst) {
                    return;
                }
                log::write("resume: re-applying");
                e.apply_all(false);
            }
        });
    }

    /// The console display went off or came back (GUID_CONSOLE_DISPLAY_STATE, from the window).
    ///
    /// Closing the lid on a modern-standby laptop does not suspend this process. Auto and Curve are Ohman's own software curve,
    /// so with the screen off it kept chasing the CPU every 5 s ("spins up and down while it is closed", #68). With the display
    /// off the firmware gets the fans back through the "fan control by BIOS" byte, and the heartbeat keeps sending it
    /// (fans_by_bios) until the display returns. Display, not lid: a lid shut on an external monitor keeps the console display
    /// on, and that is a machine running a game. Manual and Max are explicit and left alone. The thermal guard is untouched.
    pub fn on_display(&self, on: bool) {
        if self.screen_off.load(Ordering::Relaxed) == !on {
            return;
        }
        self.screen_off.store(!on, Ordering::Relaxed);
        {
            let st = self.lock();
            if !st.bios_ok || self.hw.is_demo() || self.read_only_st(&st) {
                return;
            }
        }
        let fan = self.sg().cur().fan;
        if fan != FanMode::Auto && fan != FanMode::Custom {
            log::write(&format!("display {}: fans stay on {}", if on { "on" } else { "off" }, CHOICE_FAN[choice_of(fan)]));
            return;
        }
        {
            let mut st = self.lock();
            if self.stopping.load(Ordering::SeqCst) {
                return; // a display event queued behind the exit hand-off must not take the fans back
            }
            self.clear_max_first(&mut st);
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb));
            if self.guard_active.load(Ordering::SeqCst) {
                self.guard_fans(&mut st);
            } else if on {
                st.cur_level1 = -1; // -1: write even if the target matches the last pair
                st.cur_level2 = -1;
                self.auto_tick(&mut st, true);
                st.last_fan_write = Some(Instant::now());
            } else {
                self.screen_off_handoff(&mut st, false); // the mode just went out; an EC-held pair still has to be let go
            }
        }
        let name = CHOICE_FAN[choice_of(fan)];
        log::write(&if on {
            format!("display on: {name} curve back in charge of the fans")
        } else {
            "display off: fans handed to the firmware's own curve until it is back".to_string()
        });
        self.changed();
    }

    pub fn on_power_source(&self, on_battery: bool) {
        let changed = self.on_battery.load(Ordering::Relaxed) != on_battery;
        self.on_battery.store(on_battery, Ordering::Relaxed);
        self.apply_refresh_rate(on_battery, false);
        let eco = self.sg().eco_on_battery;
        if eco {
            // forced Eco is temporary: the file keeps the user's own mode (saved_mode_override) and it comes back when plugged in
            let mi = self.mode_index();
            let forced = self.lock().eco_forced_by_battery;
            if on_battery && !forced && mi != 0 {
                {
                    let mut st = self.lock();
                    st.eco_forced_by_battery = true;
                    st.mode_before_battery = mi;
                }
                self.sg().saved_mode_override = mi;
                self.say("On battery → Eco");
                self.set_mode_core(0, false);
                return;
            }
            if !on_battery && forced {
                let before = {
                    let mut st = self.lock();
                    st.eco_forced_by_battery = false;
                    st.mode_before_battery
                };
                self.sg().saved_mode_override = -1;
                self.set_mode_core(before, false);
                let name = self.mode_name();
                self.say(&format!("Plugged in → {name}"));
                return;
            }
        }
        if changed {
            let mut st = self.lock();
            let mb = self.mode_byte(&st);
            let fb = self.fans_by_bios();
            self.try_(&mut st, "Set mode", |h| h.set_mode(mb, fb)); // re-send with the DC flag like OGH
        }
    }
}

