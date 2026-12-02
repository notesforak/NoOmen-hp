// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs fan, power and GPU-power logic (lines ~813-1000 and 1090-1700, 1405-1700): max fan, fan level writes with the
// EC route, the auto / custom curve, ceiling learning, power gain, CPU limits, GPU power.
// All `st: &mut Inner` functions are C# code that runs under `applySync`: the caller holds `Engine::inner`.

use super::{CURVE_TEMPS, Engine, FanRoute, Inner};
use crate::bios::bios_code;
use crate::log;
use crate::platform::{CpuLimitRoute, DriverFor, FanCurve, PlatformProfile};
use crate::sensors::SensorSnapshot;
use super::settings::{FanMode, GpuLevel};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

pub const FAN_WRITE_GIVE_UP: i32 = 8;
const CEILING_SETTLE_TICKS: i32 = 8; // readings spent asking for the top before the answer is believed
// The high-water mark is the fastest reading seen, so it is a lower bound and the two directions are not the same claim.
// Seeing the fans go past the ceiling proves the ceiling is too low, whatever the margin. Falling short of it only means they
// did not get there this time, which a stuck fan or a cold room also explains, so that direction has to clear a gap noise cannot.
const CEILING_OVER: i32 = 2;
const CEILING_SHORT: i32 = 10;
// Rescale stretches the level tables but never moves Floor, so a ceiling close to it would leave the curve, the sliders and the
// whole fan page with a handful of levels between them. Below this it is a misread unit or a stuck fan, not a ceiling.
const CEILING_USABLE_RANGE: i32 = 15;
const HOLD_OVER: i32 = 10; // about 1000 rpm over what was asked, for longer than any spin-down
const HOLD_SECONDS: f64 = 60.0;
// A CPU temperature at idle swings several degrees every few seconds. Feeding that straight into the curve makes the fans hunt
// audibly and writes the firmware every tick, so the curve follows a smoothed reading and ignores a target that has not moved
// far enough to be worth hearing.
const SMOOTHING: f64 = 0.4; // per 5 s tick: ~4 ticks to travel 85 % of a step
const DEADBAND: i32 = 2; // 200 rpm
/// OMEN-TAB ADDITION (limiter's copy only): how many fan ticks in a row may skip the first write because no temperature was read yet.
static NO_READING_SKIPS: AtomicI32 = AtomicI32::new(0);

/// Seconds since `t`; a time never set (C# DateTime.MinValue) is infinitely long ago.
pub(crate) fn since(t: Option<Instant>) -> f64 {
    t.map_or(f64::INFINITY, |x| x.elapsed().as_secs_f64())
}

fn fmt(v: f64) -> String {
    if v.is_nan() { "?".to_string() } else { format!("{v:.0}") }
}

/// The vendor curve sampled at the editor's temperatures, for the dashed reference line.
pub fn vendor_curve_at(p: &PlatformProfile, gpu: bool) -> Vec<i32> {
    CURVE_TEMPS
        .iter()
        .map(|t| {
            let t = *t as f64;
            if gpu { p.curve.target(f64::NAN, t, f64::NAN)[0] } else { p.curve.target(t, f64::NAN, f64::NAN)[0] }
        })
        .collect()
}

/// A temperature source that has stopped must go back to NaN so `target` falls back instead of trusting old numbers. `gone`
/// counts consecutive ticks with no reading: a couple are a hiccup and the last value still stands.
fn smooth(now: f64, was: f64, gone: &mut i32) -> f64 {
    if now.is_nan() {
        *gone += 1;
        return if *gone >= 3 { f64::NAN } else { was };
    }
    *gone = 0;
    if was.is_nan() {
        return now;
    }
    if now > was {
        return now; // rising: follow at once, cooling can wait
    }
    was + (now - was) * SMOOTHING
}

impl Engine {
    // ---------- max-fan session: a length, and two ways to end by itself ----------
    /// The max-fan session starts wherever the fans actually go to maximum: an explicit choice, a mode whose remembered setting
    /// is Max, or a restored setting at startup. Otherwise "stop after" would never fire for those.
    pub(crate) fn note_fan_mode(&self, st: &mut Inner, mode: FanMode) {
        if mode == FanMode::Max {
            if st.max_since.is_none() {
                st.max_since = Some(Instant::now());
                st.max_cool_since = None;
            }
        } else {
            st.max_since = None;
            st.max_cool_since = None;
        }
    }

    pub fn max_minutes(&self) -> i32 {
        self.lock().max_since.map_or(0, |t| (t.elapsed().as_secs_f64() / 60.0) as i32)
    }
    pub fn max_left_seconds(&self) -> f64 {
        let st = self.lock();
        let stop_after = self.sg().max_stop_after_min;
        match st.max_since {
            Some(t) if stop_after > 0 => (stop_after as f64 * 60.0 - t.elapsed().as_secs_f64()).max(0.0),
            _ => 0.0,
        }
    }

    /// True when the max-fan session has run its course: the chips are cool again, or the timer expired.
    fn max_should_stop(&self, st: &mut Inner) -> bool {
        let Some(since_t) = st.max_since else { return false };
        let (stop_after, back_cool) = {
            let s = self.sg();
            (s.max_stop_after_min, s.max_back_when_cool)
        };
        if stop_after > 0 && since_t.elapsed().as_secs_f64() / 60.0 >= stop_after as f64 {
            st.max_stop_reason = format!("{stop_after} min elapsed");
            return true;
        }
        if !back_cool {
            st.max_cool_since = None;
            return false;
        }
        let (cpu, gpu) = {
            let l = self.lv();
            (l.cpu_temp, l.gpu_temp)
        };
        let t = if cpu.is_nan() { gpu } else if gpu.is_nan() { cpu } else { cpu.max(gpu) };
        if t.is_nan() || t >= st.p.guard.max_fan_cool_below as f64 {
            st.max_cool_since = None;
            return false;
        }
        if st.max_cool_since.is_none() {
            st.max_cool_since = Some(Instant::now());
            return false;
        }
        if since(st.max_cool_since) < st.p.guard.max_fan_cool_seconds as f64 {
            return false;
        }
        st.max_stop_reason = format!("below {}° for {} minutes", st.p.guard.max_fan_cool_below, st.p.guard.max_fan_cool_seconds / 60);
        true
    }

    pub(crate) fn fan_tick(&self) {
        let mut leave_max: Option<String> = None;
        {
            let mut st = self.lock();
            if !st.bios_ok && !self.hw.is_demo() {
                return;
            }
            if self.read_only_st(&st) {
                return; // nothing to keep alive; a Max that never started must not toast its end (#83)
            }
            // A tick queued behind the exit hand-off must not take the fans back from the firmware (Park sets stopping under
            // this lock before its own writes).
            if self.stopping.load(Ordering::SeqCst) || self.guard_active.load(Ordering::SeqCst) {
                return;
            }
            let (fan, f1, f2) = {
                let s = self.sg();
                (s.cur().fan, s.cur().fan1, s.cur().fan2)
            };
            match fan {
                FanMode::Auto | FanMode::Custom => self.auto_tick(&mut st, false),
                FanMode::Manual => {
                    if since(st.last_fan_write) >= 30.0 {
                        self.write_levels(&mut st, f1, f2, "Fan level", 0);
                        st.last_fan_write = Some(Instant::now());
                    }
                }
                FanMode::Max => {
                    if since(st.last_fan_write) >= 30.0 {
                        self.max_fan(&mut st, true, "Max fan");
                        st.last_fan_write = Some(Instant::now());
                    }
                    if self.max_should_stop(&mut st) {
                        log::write(&format!("max fan: {}, back to auto", st.max_stop_reason));
                        leave_max = Some(st.max_stop_reason.clone());
                    }
                }
            }
        }
        if let Some(reason) = leave_max {
            self.say(&format!("Max fan off · {reason}"));
            let (before, f1, f2) = {
                let s = self.sg();
                (FanMode::from_int(s.fan_before_max), s.cur().fan1, s.cur().fan2)
            };
            self.set_fan(before, f1, f2, false);
        }
    }

    // ---------- measured fan ceiling ----------
    // The documented place to find a board's top fan level is its own fan table on 0x2F, and on some boards that table is not
    // populated: 8A26 answers with one fan and one row out of twelve. So measure it instead. 0x2D reports the speed the fans
    // are turning, not the level asked for, which is why it has to settle: a fan still spooling up reads low and means nothing.
    /// Use what this machine was measured doing, whichever way it points. A verified profile's ceiling is no more measured than
    /// a generic one's. What differs is the curve underneath: a generic board is running the Transcend 14's curve on loan and
    /// wants it stretched to its own range; a verified board's curve is already its own, so there only the ceiling moves.
    pub(crate) fn apply_measured_ceiling(&self, st: &mut Inner) {
        // Remember the profile's own value and always derive from it, so the measurement can be taken back as well as applied.
        if st.pristine_ceiling == 0 {
            st.pristine_ceiling = st.p.curve.ceiling;
        }
        let seen = self.sg().fan_ceiling_seen;
        let want = if seen > st.p.curve.floor + CEILING_USABLE_RANGE { seen } else { st.pristine_ceiling };
        let was = st.p.curve.ceiling;
        if want == was {
            return;
        }
        if st.generic {
            st.p.curve.rescale(want);
        } else {
            st.p.curve.ceiling = want;
        }
        log::write(&format!(
            "fan ceiling {} -> {}{}{}",
            was,
            st.p.curve.ceiling,
            if want == st.pristine_ceiling { ", back to the profile's own" } else { ", measured on this machine" },
            if st.generic { " (curve rescaled with it)" } else { "" }
        ));
    }

    /// The last fan levels anything read, if no older than `max_age_sec`: the benchmark samples these rather than making
    /// firmware calls of its own inside the time it measures.
    pub fn recent_fan_levels(&self, max_age_sec: f64) -> Option<[i32; 2]> {
        // PORT-NOTE: reads under the engine lock; mod.rs gets its own small mutex for this at the parity review (item 10).
        let st = self.lock();
        match (st.recent_fans, st.recent_fans_at) {
            (Some(f), Some(t)) if t.elapsed().as_secs_f64() <= max_age_sec => Some(f),
            _ => None,
        }
    }

    /// One fan reading, from wherever Ohman happened to take it.
    pub fn note_fan_levels(&self, f: [i32; 2]) {
        let mut st = self.lock();
        st.recent_fans = Some(f);
        st.recent_fans_at = Some(Instant::now());
        self.note_fan_levels_core(&mut st, f);
    }

    fn note_fan_levels_core(&self, st: &mut Inner, f: [i32; 2]) {
        let seen = f[0].max(f[1]);
        if !(0..=255).contains(&seen) {
            return;
        }
        st.last_fan_seen = seen;
        self.note_firmware_hold(st, f);
        if st.max_asked_at.is_some() && since(st.max_asked_at) >= 15.0 {
            st.max_asked_at = None;
            // Near the top counts as working too: that is where max puts the fans, and it is the only verdict available when
            // the ask came before any reading.
            if (st.max_asked_from >= 0 && seen >= st.max_asked_from + 3) || seen >= st.p.curve.ceiling - CEILING_SHORT {
                st.max_proven = true;
                st.max_ignored_verdicts = 0;
            } else if st.max_asked_from > 0 && Self::can_set_fan_levels(st) {
                st.max_ignored_verdicts += 1;
                if st.max_ignored_verdicts >= 2 {
                    // Slow and unmoved 15 s after two separate asks.
                    {
                        let mut s = self.sg();
                        s.max_ignored = true;
                        s.save();
                    }
                    log::write(&format!(
                        "max fan: the firmware took the command twice and the fans stayed at {} (from {}); Max and the thermal guard write the ceiling as a level from now on",
                        seen, st.max_asked_from
                    ));
                    st.last_fan_write = None; // the Max keep-alive re-sends on its next tick; the guard re-sends every tick
                }
            }
        }
        if seen == 0 {
            return;
        }
        // Only while asking for everything. Any lower and a low reading says nothing about the limit. A max flag not yet seen
        // to work counts for nothing: on firmware that ignores it, these readings are the curve's.
        let max_fan_mode = self.sg().cur().fan == FanMode::Max;
        let max_asking = (self.guard_active.load(Ordering::SeqCst) || max_fan_mode) && st.max_proven;
        // While the firmware drives the fans (on battery in Auto, or with the screen off) cur_level is the last thing we asked
        // for, not what they are following, so their speed says nothing about our ceiling.
        if self.fans_by_bios() && !max_asking {
            st.ceiling_ticks = 0;
            st.ceiling_high_water = 0;
            return;
        }
        if !(max_asking || st.cur_level1.max(st.cur_level2) >= st.p.curve.ceiling) {
            st.ceiling_ticks = 0;
            st.ceiling_high_water = 0;
            return;
        }
        // A reading that is still climbing is a fan spooling up, not a limit: the settle count starts again until the fastest
        // reading stops rising. The same holds above the ceiling, where the top probe in write_levels asks for more than the
        // learned value and the fans take a while to get there.
        if seen > st.ceiling_high_water {
            st.ceiling_high_water = seen;
            st.ceiling_ticks = 0;
        }
        st.ceiling_ticks += 1;
        if st.ceiling_ticks < CEILING_SETTLE_TICKS {
            return;
        }
        st.ceiling_ticks = 0;
        let real = st.ceiling_high_water;
        let gap = real - st.p.curve.ceiling;
        let seen_saved = self.sg().fan_ceiling_seen;
        if gap < CEILING_OVER && gap > -CEILING_SHORT {
            // The fans reach this session's ceiling. A lower one learned earlier in the same session is still only pending (it
            // applies at the next start), and this disproves it before it is ever used.
            if seen_saved > 0 && seen_saved < st.p.curve.ceiling && real > seen_saved + CEILING_OVER {
                let back = if st.p.curve.ceiling == st.pristine_ceiling { 0 } else { st.p.curve.ceiling };
                log::write(&format!(
                    "fan ceiling: {} learned earlier this run is withdrawn, the fans reached {}; keeping {}",
                    seen_saved, real, st.p.curve.ceiling
                ));
                let mut s = self.sg();
                s.fan_ceiling_seen = back;
                s.save();
            }
            return;
        }
        if real <= st.p.curve.floor + CEILING_USABLE_RANGE || real == seen_saved {
            return;
        }
        {
            let mut s = self.sg();
            s.fan_ceiling_seen = real;
            s.save();
        }
        log::write(&format!(
            "fan ceiling learned: asked for {} and these fans never went past {}; using {} from the next start",
            st.p.curve.ceiling, real, real
        ));
    }

    /// The firmware running the fans at its own speed while every level written is accepted and ignored. #84 (8BCD): written
    /// 26/26, 0x2D reading 55/57 with the max flag clear, through a restart of Ohman and every heartbeat. Ohman cannot undo it
    /// from here and sends nothing because of it; it only stops the window saying all is well.
    fn note_firmware_hold(&self, st: &mut Inner, f: [i32; 2]) {
        let fan = self.sg().cur().fan;
        let ours = st.route == FanRoute::Mailbox
            && Self::can_set_fan_levels(st)
            && !st.max_flag_on
            && !self.guard_active.load(Ordering::SeqCst)
            && !self.fans_by_bios()
            && !self.screen_off.load(Ordering::Relaxed)
            && fan != FanMode::Max
            && st.cur_level1 > 0
            && st.cur_level2 > 0;
        let over = ours && f[0] >= st.cur_level1 + HOLD_OVER && f[1] >= st.cur_level2 + HOLD_OVER;
        if !over {
            st.hold_since = None;
            if st.firmware_holding {
                st.firmware_holding = false;
                log::write(&format!("fans back with the curve: reading {}/{}, written {}/{}", f[0], f[1], st.cur_level1, st.cur_level2));
            }
            return;
        }
        if st.hold_since.is_none() {
            st.hold_since = Some(Instant::now());
            return;
        }
        if st.firmware_holding || since(st.hold_since) < HOLD_SECONDS {
            return;
        }
        st.firmware_holding = true;
        log::write(&format!(
            "fans held by the firmware: written {}/{}, reading {}/{} for {} s with max fan off; level writes are accepted and ignored",
            st.cur_level1, st.cur_level2, f[0], f[1], HOLD_SECONDS as i32
        ));
        let msg = format!(
            "The firmware is holding the fans at {} and ignoring the curve. Switching modes usually frees them.",
            self.rpm_st(st, f[0].max(f[1]))
        );
        self.fire_toast(&msg, true);
    }

    /// No driver, and the only CPU temperature Windows offers has proved to be a constant (Sensors, DeadZoneHint). cpu_temp is
    /// NaN then, which the curve reads as "the GPU is all there is": under a CPU-only load that is the idle level. So while
    /// this is set the curve never asks for less than its Fallback.
    /// Fed from the sensor loop with every snapshot; remembers the constant across restarts.
    pub fn note_cpu_source(&self, s: &SensorSnapshot) {
        {
            let mut set = self.sg();
            if s.acpi_dead && set.dead_zone != s.acpi_deci_kelvin {
                set.dead_zone = s.acpi_deci_kelvin;
                set.save();
                log::write(&format!(
                    "cpu temperature: the ACPI zone has read {:.1} through a minute of load without moving; it is not the CPU and is no longer used",
                    s.acpi_temp
                ));
            } else if s.acpi_moved && set.dead_zone != 0 {
                set.dead_zone = 0;
                set.save();
                log::write("cpu temperature: the ACPI zone moved after all; it is used again");
            }
        }
        let blind = s.acpi_dead && !s.cpu_from_driver;
        if blind == self.cpu_blind.load(Ordering::Relaxed) {
            return;
        }
        self.cpu_blind.store(blind, Ordering::Relaxed);
        log::write(if blind {
            "cpu temperature: none without the driver; the fan curve holds at least its fallback level"
        } else {
            "cpu temperature: available again"
        });
        self.changed();
    }

    /// The curve target, lifted to the fallback while the CPU cannot be seen.
    pub(crate) fn target_for(&self, curve: &FanCurve, cpu: f64, gpu: f64, ir: f64) -> [i32; 2] {
        let mut t = curve.target(cpu, gpu, ir);
        if self.cpu_blind.load(Ordering::Relaxed) {
            t[0] = t[0].max(curve.fallback);
            t[1] = t[1].max(curve.fallback);
        }
        t
    }

    // ---------- fan level writes ----------
    /// Whether this firmware still takes fan levels. Driven by what it does, not by what it says: HP's "software fan control
    /// supported" flag (system-design byte 4 bit 0) is not the answer (8A26 clears it and takes fan levels perfectly). So count
    /// the refusals instead and stop asking once the firmware has made itself clear. Max fan and the performance modes go
    /// through their own commands and are unaffected.
    pub(crate) fn can_set_fan_levels(st: &Inner) -> bool {
        !st.fan_levels_refused || st.route == FanRoute::Ec
    }
    pub fn can_set_fan_levels_now(&self) -> bool {
        Self::can_set_fan_levels(&self.lock())
    }

    /// `top`: a higher cap than the curve's for this one write (Max as a level, see max_fan). The mailbox only: the firmware
    /// caps a level it cannot reach, the EC has not been shown to.
    pub(crate) fn write_levels(&self, st: &mut Inner, l1: i32, l2: i32, what: &str, top: i32) -> bool {
        // clamp_or_off, not clamp: clamp floors at the profile's own floor (18 on every profile we ship), which turned every 0
        // back into 18 on the way out, and the whole of "let the fans stop" was inert.
        let above = top > st.p.curve.ceiling && st.route == FanRoute::Mailbox && !st.fan_levels_refused;
        let (l1, l2) = if above {
            (st.p.curve.floor.max(top.min(l1)), st.p.curve.floor.max(top.min(l2)))
        } else {
            (st.p.curve.clamp_or_off(l1), st.p.curve.clamp_or_off(l2))
        };
        if st.route == FanRoute::Ec {
            return self.write_levels_ec(st, l1, l2, what);
        }
        // A refusing board whose EC route was dropped (three failures, or a rest after timeouts) gets it back the moment the
        // controller is usable again.
        if st.fan_levels_refused && st.ec.is_some() && self.choose_route(st) == FanRoute::Ec {
            return self.write_levels_ec(st, l1, l2, what);
        }
        if st.fan_levels_refused {
            return false;
        }
        // Under a ceiling learned below the profile's, a level at the top asks for the profile's top instead. Asked for exactly
        // the learned value the fans reach exactly that, so a ceiling learned from one bad reading could never be beaten on the
        // curve or Manual, only by Max. More cooling at a moment that already wants all of it is safe, the firmware caps what
        // it cannot reach, and note_fan_levels_core learns any gain upwards for the next start. cur_level keeps the level the
        // curve asked for.
        if !above && !st.top_refused && st.pristine_ceiling > st.p.curve.ceiling && (l1 >= st.p.curve.ceiling || l2 >= st.p.curve.ceiling) {
            let a1 = if l1 >= st.p.curve.ceiling { st.pristine_ceiling } else { l1 };
            let a2 = if l2 >= st.p.curve.ceiling { st.pristine_ceiling } else { l2 };
            let label = format!("{what} at the profile's top");
            let (ok, _) = self.try_hw(st, &label, false, |h| {
                h.get_fan_count()?;
                h.set_fan_levels(a1, a2)
            });
            if ok {
                st.cur_level1 = l1;
                st.cur_level2 = l2;
                st.fan_write_failures = 0;
                st.fan_failure_shown = false;
                self.fan_levels_taken(st);
                return true;
            }
            st.top_refused = true;
            log::write(&format!("fan ceiling: a level above the learned {} was refused; the top stays there", st.p.curve.ceiling));
        }
        let (ok, write_error) = self.try_hw(st, what, true, |h| {
            h.get_fan_count()?;
            h.set_fan_levels(l1, l2)
        });
        if ok {
            st.cur_level1 = l1;
            st.cur_level2 = l2;
            st.fan_write_failures = 0;
            st.fan_failure_shown = false;
            self.fan_levels_taken(st);
            return true;
        }
        // A level above the ceiling that is refused says nothing about levels the fans can reach; counting it toward giving up
        // would switch fan levels off, and with them Max-as-a-level and the guard's level.
        if above {
            return false;
        }
        st.fan_write_failures += 1;
        // Only the firmware's own error code counts towards giving up. A WMI call that fails outright says nothing about fan
        // levels: 8D2F in iGPU-only mode fails every call that way (#81), and the board's own channel works.
        if write_error.as_ref().is_some_and(|e| bios_code(e).is_some()) {
            st.fan_refusals += 1;
        }
        if st.fan_refusals >= FAN_WRITE_GIVE_UP {
            st.fan_levels_refused = true;
            log::write(&format!(
                "giving up on fan levels after {} refusals; this firmware will not take them. Max fan and the modes are unaffected.",
                st.fan_refusals
            ));
            {
                let mut s = self.sg();
                if s.fan_levels_refused_on != st.board {
                    s.fan_levels_refused_on = st.board.clone();
                    s.save();
                }
            }
            // The refusal is exactly what the EC route exists for. With the driver and a map, switch and carry on; without,
            // tell the owner, and the Home page will point at the driver if a map exists.
            if self.choose_route(st) == FanRoute::Ec {
                self.say("Fan levels now go through the driver");
                return self.write_levels_ec(st, l1, l2, what);
            }
            self.fire_toast("This firmware will not take fan levels; its own curve stays in charge", true);
            self.changed();
        } else if st.fan_write_failures >= 3 && !st.fan_failure_shown {
            st.fan_failure_shown = true;
            self.fire_toast("Fan writes failing; firmware curve will take over", true);
        }
        false
    }

    /// A fan level the firmware took: whatever it refused before was not this board's final word.
    fn fan_levels_taken(&self, st: &mut Inner) {
        st.fan_refusals = 0;
        if !st.refused_before {
            return;
        }
        st.refused_before = false;
        {
            let mut s = self.sg();
            s.fan_levels_refused_on.clear();
            s.save();
        }
        log::write("fan levels: the firmware took one after refusing them in an earlier session; that is forgotten");
    }

    /// Fan levels through the EC. The mailbox's max-fan flag is left alone on purpose: it works on these boards, and the guard
    /// still uses it. Three failures in a row and the route goes back to the mailbox, which on a refusing board means the
    /// firmware's own curve - never nothing.
    pub(crate) fn write_levels_ec(&self, st: &mut Inner, l1: i32, l2: i32, what: &str) -> bool {
        let Some(ec) = st.ec.clone() else {
            st.route = FanRoute::Mailbox;
            return false;
        };
        if ec.hold_fans(l1, l2, st.p.curve.ceiling) {
            st.cur_level1 = l1;
            st.cur_level2 = l2;
            st.ec_failures = 0;
            st.last_error.clear();
            return true;
        }
        st.ec_failures += 1;
        let err = ec.last_error();
        st.last_error = err.clone();
        log::write(&format!("FAIL {what} via EC: {err}"));
        if st.ec_failures >= 3 {
            st.route = FanRoute::Mailbox;
            log::write(&format!("EC fan route abandoned after {} failures; back to the mailbox", st.ec_failures));
            self.fire_toast(&format!("The driver could not hold the fans ({err}); firmware curve in charge"), true);
            self.changed();
        }
        false
    }

    pub(crate) fn release_ec_fans(&self, st: &mut Inner, why: &str) {
        let Some(ec) = st.ec.clone() else { return };
        if ec.release_fans() {
            log::write(&format!("EC fans released on {why}; the controller resumes its own curve"));
        } else {
            log::write(&format!("EC fans NOT released on {why}: {}", ec.last_error()));
        }
        st.cur_level1 = -1;
        st.cur_level2 = -1;
    }

    // ---------- max fan ----------
    /// Max-fan flag with the keep-alive trigger in front of it, the pair every fan path uses.
    /// On the EC route the controller is in manual at whatever level we last wrote, and nothing shows the flag overrides that
    /// (878A's owner reported Max doing nothing), so there Max also holds the ceiling through the EC, which renews its
    /// hand-back countdown too. It only ever adds air, whichever way the flag behaves.
    ///
    /// Some firmware takes the flag, answers success and does nothing: an 8A26 sat at 2300 rpm on "Max" while its curve at
    /// 100% reached 4300. So the first time Max is asked for, the next readings are watched (note_fan_levels_core); a flag
    /// that moved nothing is remembered, and from then on Max is the ceiling written as a level, with the flag still sent.
    pub(crate) fn max_fan(&self, st: &mut Inner, on: bool, what: &str) {
        let sent = self
            .try_hw(st, what, true, |h| {
                h.get_fan_count()?;
                h.set_max_fan(on)
            })
            .0;
        if !on {
            st.max_asked_at = None;
            // Clearing the flag is not enough on these firmwares. hp-wmi's hp_wmi_fan_speed_max_reset: "Disabling max fan speed
            // on Victus s1xxx laptops needs a 2nd step", a 0x2E write straight after 0x27 {0}; the OMEN v1 boards (8BCD, 8C78)
            // take that same fan path. The ceiling first makes the next write a change whatever it is, and it is where the fans
            // already are, so it never costs any air (#57, #21).
            if st.max_flag_on && sent && st.route == FanRoute::Mailbox && Self::can_set_fan_levels(st) {
                let c = st.p.curve.ceiling;
                self.write_levels(st, c, c, &format!("{what}: leaving max"), 0);
            }
            if sent {
                st.max_flag_on = false;
            }
            return;
        }
        if sent {
            st.max_flag_on = true;
        }
        let max_ignored = self.sg().max_ignored;
        if st.route == FanRoute::Ec {
            let c = st.p.curve.ceiling;
            self.write_levels_ec(st, c, c, &format!("{what} via EC"));
        }
        // Max as a level asks for the profile's own top even where a lower ceiling was learned. Written at the learned value
        // it could never be beaten: the fans reach exactly what they are asked for, so a ceiling learned from a worn or clogged
        // fan stayed after the fan was replaced, until a full Reset.
        else if max_ignored {
            let top = if st.top_refused { st.p.curve.ceiling } else { st.p.curve.ceiling.max(st.pristine_ceiling) };
            if !self.write_levels(st, top, top, &format!("{what} as a level"), top) && top > st.p.curve.ceiling {
                // This firmware refuses a level it cannot reach rather than capping it: Max stays at the ceiling.
                st.top_refused = true;
                log::write("max fan: a level above the learned ceiling was refused; Max writes the ceiling from now on");
                let c = st.p.curve.ceiling;
                self.write_levels(st, c, c, &format!("{what} as a level"), 0);
            }
        }
        // Not from a stall: stopped fans that take a while to answer max are the firmware recovering, not ignoring the flag.
        // last_fan_seen -1 (asked before the first reading, e.g. Max restored at start) watches too, but can only prove the
        // flag, never condemn it.
        else if !st.max_proven && st.max_asked_at.is_none() && !st.guard_stalled && st.last_fan_seen != 0 {
            st.max_asked_at = Some(Instant::now());
            st.max_asked_from = st.last_fan_seen;
        }
    }

    /// Before a mode command that may hand the fans to the BIOS (fans_by_bios): a max flag still set and no longer wanted is
    /// cleared first, while its second-step level write can still land. Caller holds the lock.
    pub(crate) fn clear_max_first(&self, st: &mut Inner) {
        let fan = self.sg().cur().fan;
        if st.max_flag_on && fan != FanMode::Max && !self.guard_active.load(Ordering::SeqCst) {
            self.max_fan(st, false, "Max fan off");
        }
    }

    /// `mode_sent`: the caller has just sent the mode with fans_by_bios (apply_all, set_fan), so with the screen off the
    /// hand-off only needs repeating if leaving max wrote a level after it.
    pub(crate) fn apply_fan_core(&self, st: &mut Inner, mode_sent: bool) {
        if self.guard_active.load(Ordering::SeqCst) {
            self.guard_fans(st); // the guard owns the fans until it releases
            return;
        }
        let (fan, f1, f2) = {
            let s = self.sg();
            (s.cur().fan, s.cur().fan1, s.cur().fan2)
        };
        match fan {
            FanMode::Max => self.max_fan(st, true, "Max fan"),
            FanMode::Manual => {
                self.max_fan(st, false, "Max fan off");
                self.write_levels(st, f1, f2, "Fan level", 0);
            }
            _ => {
                let had_max = st.max_flag_on;
                self.max_fan(st, false, "Max fan off");
                if self.screen_off.load(Ordering::Relaxed) {
                    self.screen_off_handoff(st, !mode_sent || had_max);
                } else {
                    self.auto_tick(st, true);
                }
            }
        }
    }

    /// Screen off in Auto or Curve: the curve is not ours to drive (see on_display). Leaving max may just have written the
    /// ceiling as its second step, so the mode goes out again with the BIOS byte unless the caller has just sent it. The EC
    /// route holds the fans in its own manual register, which the mode byte does not touch, so a held pair is released outright.
    pub(crate) fn screen_off_handoff(&self, st: &mut Inner, send_mode: bool) {
        if st.route == FanRoute::Ec && st.ec.is_some() && (st.cur_level1 >= 0 || st.cur_level2 >= 0) {
            self.release_ec_fans(st, "screen off");
        }
        if send_mode {
            let mb = self.mode_byte(st);
            self.try_(st, "Fans to the firmware", |h| h.set_mode(mb, true));
        }
    }

    /// Auto mode: one step of the software curve. Called every 5 s and on every mode change.
    pub(crate) fn auto_tick(&self, st: &mut Inner, immediate: bool) {
        let (fan, ramp) = {
            let s = self.sg();
            (s.cur().fan, s.cur().curve_ramp)
        };
        if (fan != FanMode::Auto && fan != FanMode::Custom) || self.guard_active.load(Ordering::SeqCst) || self.read_only_st(st) {
            return;
        }
        if self.screen_off.load(Ordering::Relaxed) {
            return; // the firmware's own curve has the fans until the display is back (on_display)
        }
        if st.fan_write_failures >= 3 && since(st.last_fan_write) < 60.0 {
            return; // back off; retry once a minute
        }
        let (cpu_t, gpu_t, guard_chassis) = {
            let l = self.lv();
            (l.cpu_temp, l.gpu_temp, l.guard_chassis)
        };
        // OMEN-TAB ADDITION (limiter's copy only): the first write of a run. When the dashboard window and the background host hand
        // Omen over, a new engine starts and its first tick comes before any temperature has been read. The curve then falls back to
        // its idle level (35), which is louder than where the fans were, and walks down 3 levels per tick: an audible bump. So with no
        // reading at all, the fans stay with the firmware for a few seconds (at most 3 ticks in a row), and the first write that has a
        // temperature goes straight to the curve's target. The thermal guard is a separate timer and is not touched by this.
        let first_write = st.last_fan_write.is_none();
        if first_write && cpu_t.is_nan() && gpu_t.is_nan() && NO_READING_SKIPS.fetch_add(1, Ordering::Relaxed) < 3 {
            return;
        }
        NO_READING_SKIPS.store(0, Ordering::Relaxed);
        let immediate = immediate || first_write;
        if immediate {
            st.smooth_cpu = cpu_t;
            st.smooth_gpu = gpu_t;
            st.cpu_gone = 0;
            st.gpu_gone = 0;
        } else {
            let (mut cg, mut gg) = (st.cpu_gone, st.gpu_gone);
            st.smooth_cpu = smooth(cpu_t, st.smooth_cpu, &mut cg);
            st.smooth_gpu = smooth(gpu_t, st.smooth_gpu, &mut gg);
            st.cpu_gone = cg;
            st.gpu_gone = gg;
        }
        let curve = if fan == FanMode::Custom { self.custom_curve(st) } else { st.p.curve.clone() };
        // Every BIOS call runs firmware code in the ACPI driver, and this one ran every 5 s for a number the curve throws away
        // wherever use_chassis is off (every generic board). Ask only when the curve uses it; otherwise show the guard's last
        // reading of the same sensor, which costs nothing (#72).
        let ir = if curve.use_chassis {
            self.hw.get_temperature().map_or(f64::NAN, |t| t as f64)
        } else if guard_chassis >= 0 {
            guard_chassis as f64
        } else {
            f64::NAN
        };
        self.lv().ir_temp = ir;
        let target = self.target_for(&curve, st.smooth_cpu, st.smooth_gpu, ir);
        let mut n1 = if immediate { target[0] } else { curve.step(st.cur_level1, target[0]) };
        let mut n2 = if immediate { target[1] } else { curve.step(st.cur_level2, target[1]) };
        // Ramp delay: fans that are off stay off until the curve has wanted them for that long. The guard is not delayed: it
        // returns before this runs.
        if immediate || st.cur_level1 != 0 || st.cur_level2 != 0 || (n1 <= 0 && n2 <= 0) {
            st.spin_up_since = None;
        } else {
            if st.spin_up_since.is_none() {
                st.spin_up_since = Some(Instant::now());
            }
            // +1: the tick is 5 s and lands a few ms either side, so 10 s means the second tick, not the third
            if since(st.spin_up_since) + 1.0 < ramp as f64 {
                n1 = 0;
                n2 = 0;
            }
        }
        let mut changed = n1 != st.cur_level1 || n2 != st.cur_level2;
        let refresh = since(st.last_fan_write) >= 30.0; // keep-alive even when steady
        // a change smaller than the deadband is not worth a write, unless it is on its way up or we are refreshing
        if changed
            && !immediate
            && !refresh
            && st.cur_level1 > 0
            && n1 <= st.cur_level1
            && n2 <= st.cur_level2
            && (n1 - st.cur_level1).abs() < DEADBAND
            && (n2 - st.cur_level2).abs() < DEADBAND
        {
            changed = false;
        }
        if !changed && !refresh {
            return;
        }
        let ok = self.write_levels(st, n1, n2, "Fan curve", 0);
        st.last_fan_write = Some(Instant::now());
        if changed && ok {
            log::write(&format!("curve {}/{} (target {}, cpu {} gpu {} ir {})", n1, n2, target[0], fmt(st.smooth_cpu), fmt(st.smooth_gpu), fmt(ir)));
        }
    }

    /// The mode's own curve as a FanCurve: the same points for CPU and GPU, the vendor's chassis table and bounds.
    pub(crate) fn custom_curve(&self, st: &Inner) -> FanCurve {
        let s = self.sg();
        let c = s.cur();
        let lv = c.curve_levels.clone().unwrap_or_else(|| vendor_curve_at(&st.p, false));
        let gl = if c.curve_linked { lv.clone() } else { c.gpu_curve_levels.clone().unwrap_or_else(|| lv.clone()) };
        let ceiling = st.p.curve.ceiling;
        // the floor slider raises the lowest level the curve may drive; the ramp is how many levels a 5 s tick may move (5 s per step = the vendor's 3)
        let floor = 0.max(ceiling.min(c.curve_floor));
        let step = 1.max(ceiling.min((st.p.curve.step_per_tick as f64 * 5.0 / (1.max(c.curve_ramp) as f64)).round_ties_even() as i32));
        // use_chassis has to come across too. It is false on a board nobody has measured, and leaving it to the field default
        // meant Custom mode quietly went back to letting an uncalibrated chassis sensor raise the fans.
        FanCurve {
            cpu_temps: CURVE_TEMPS.to_vec(),
            cpu_levels: lv,
            gpu_temps: CURVE_TEMPS.to_vec(),
            gpu_levels: gl,
            ir_temps: st.p.curve.ir_temps.clone(),
            ir_levels: st.p.curve.ir_levels.clone(),
            floor,
            ceiling,
            step_per_tick: step,
            fallback: floor.max(st.p.curve.fallback),
            use_chassis: st.p.curve.use_chassis,
            linked: c.curve_linked,
        }
    }

    pub fn vendor_curve(&self, gpu: bool) -> Vec<i32> {
        vendor_curve_at(&self.lock().p, gpu)
    }

    fn custom_curve_applied(&self, st: &mut Inner) {
        if self.sg().cur().fan == FanMode::Custom && !self.guard_active.load(Ordering::SeqCst) {
            self.auto_tick(st, true);
            st.last_fan_write = Some(Instant::now());
        }
    }

    /// The mode's own points for the CPU fan, or for the GPU fan when the curves are unlinked.
    pub fn set_curve(&self, levels: &[i32], gpu: bool) {
        if levels.len() != CURVE_TEMPS.len() {
            return;
        }
        let mut st = self.lock();
        let lv: Vec<i32> = levels.iter().map(|l| st.p.curve.clamp_or_off(*l)).collect();
        {
            let mut s = self.sg();
            if gpu {
                s.cur_mut().gpu_curve_levels = Some(lv);
            } else {
                s.cur_mut().curve_levels = Some(lv);
            }
            s.save();
        }
        self.custom_curve_applied(&mut st);
        drop(st);
        self.changed();
    }

    pub fn set_curve_floor(&self, level: i32) {
        let mut st = self.lock();
        {
            let mut s = self.sg();
            s.cur_mut().curve_floor = if level <= st.p.curve.floor { 0 } else { st.p.curve.clamp(level) };
            s.save();
        }
        self.custom_curve_applied(&mut st);
        drop(st);
        self.changed();
    }

    pub fn set_curve_ramp(&self, seconds: i32) {
        {
            let mut s = self.sg();
            s.cur_mut().curve_ramp = seconds.clamp(1, 10);
            s.save();
        }
        self.changed();
    }

    pub fn set_max_back_when_cool(&self, on: bool) {
        {
            let mut st = self.lock();
            let mut s = self.sg();
            s.max_back_when_cool = on;
            if !on {
                st.max_cool_since = None;
            }
            s.save();
        }
        self.changed();
    }
    pub fn set_max_stop_after(&self, minutes: i32) {
        {
            let mut s = self.sg();
            s.max_stop_after_min = minutes.max(0);
            s.save();
        }
        self.changed();
    }
    pub fn set_manual_linked(&self, on: bool) {
        {
            let mut s = self.sg();
            s.manual_linked = on;
            s.save();
        }
        self.changed();
    }

    /// Start a custom curve from this model's own points (the "Edit as curve" link on the Auto page).
    pub fn seed_curve_from_vendor(&self) {
        let (cpu, gpu, f1, f2) = {
            let st = self.lock();
            let s = self.sg();
            (vendor_curve_at(&st.p, false), vendor_curve_at(&st.p, true), s.cur().fan1, s.cur().fan2)
        };
        {
            let mut s = self.sg();
            s.cur_mut().curve_levels = Some(cpu);
            s.cur_mut().gpu_curve_levels = Some(gpu);
            s.save();
        }
        self.set_fan(FanMode::Custom, f1, f2, false);
    }

    pub fn set_curve_linked(&self, linked: bool) {
        let mut st = self.lock();
        {
            let mut s = self.sg();
            if s.cur().curve_linked == linked {
                return;
            }
            if !linked {
                let shared = s.cur().curve_levels.clone(); // unlinking starts the GPU curve where the shared one is
                s.cur_mut().gpu_curve_levels = shared;
            }
            s.cur_mut().curve_linked = linked;
            s.save();
        }
        self.custom_curve_applied(&mut st);
        drop(st);
        self.changed();
    }

    /// A fan level as the user should read it: this model's rpm, or a percentage when levels are already one.
    pub(crate) fn rpm_st(&self, st: &Inner, level: i32) -> String {
        if level < 0 {
            return "--".to_string();
        }
        if st.p.rpm_per_level > 0 {
            format!("{} rpm", level * st.p.rpm_per_level)
        } else {
            format!("{} of top speed", Self::percent_st(st, level))
        }
    }
    pub fn rpm(&self, level: i32) -> String {
        self.rpm_st(&self.lock(), level)
    }
    pub(crate) fn percent_st(st: &Inner, level: i32) -> String {
        format!("{}%", (100.0 * level as f64 / (1.max(st.p.curve.ceiling) as f64)).round_ties_even() as i32)
    }
    pub fn percent(&self, level: i32) -> String {
        Self::percent_st(&self.lock(), level)
    }

    // ---------- power gain, CPU limits, GPU power ----------
    // A firmware that refuses 0x29 refuses it on every heartbeat. 8D26 in iGPU-only mode answers "Generic failure" (the WMI
    // call itself fails, not a BIOS return code), and the toast came back every 45 s. Three refusals in a row are an answer:
    // stop sending it, hide the row, say so once. A new start asks again.
    pub(crate) fn apply_power_core(&self, st: &mut Inner) {
        if st.p.has_power_gain && !st.power_refused && !self.read_only_st(st) {
            let tdp = self.current_tdp_st(st);
            let first = st.power_failures == 0;
            if self.try_hw(st, "Set power", first, |h| h.set_concurrent_tdp(tdp)).0 {
                st.power_failures = 0;
            } else {
                st.power_failures += 1;
                if st.power_failures >= 3 {
                    st.power_refused = true;
                    log::write(&format!(
                        "power gain: 0x29 refused {} times running ({}){}; not sent again this session",
                        st.power_failures,
                        st.last_error,
                        if st.gpu_mode == 3 { " in iGPU-only mode" } else { "" }
                    ));
                    self.changed();
                }
            }
        }
        self.apply_cpu_limits(st);
    }

    /// The package limit OGH sets for this mode, where the profile has one from OGH's own log. Re-sent with the heartbeat, as
    /// OGH re-applies it: a limit some other HP component left behind does not survive.
    fn apply_cpu_limits(&self, st: &mut Inner) {
        let Some(pl) = st.p.cpu_pl1.clone() else { return };
        if pl.len() < 3 || self.read_only_st(st) || st.cpu_limit_failures >= 3 {
            return;
        }
        let mi = self.mode_index() as usize;
        let pl1 = pl[mi];
        let pl2 = if st.p.cpu_pl2 > 0 { pl1.max(st.p.cpu_pl2) } else { pl1 };
        match st.p.cpu_limit_via {
            CpuLimitRoute::Mailbox => {
                let first = st.cpu_limit_failures == 0;
                if self.try_hw(st, "CPU power limit", first, |h| h.set_cpu_power_limits(pl1, pl2)).0 {
                    st.cpu_limit_failures = 0;
                } else {
                    st.cpu_limit_failures += 1;
                    if st.cpu_limit_failures >= 3 {
                        log::write("cpu power limit: refused three times; not sent again this session");
                    }
                }
            }
            CpuLimitRoute::Msr => {
                if let Some(cpu) = st.cpu.clone() {
                    let why = cpu.set_package_limits(pl1, pl2);
                    if why != st.cpu_limit_why {
                        st.cpu_limit_why = why.clone();
                        match why {
                            None => log::write(&format!(
                                "cpu limits: PL1 {pl1} W, PL2 {pl2} W ({}, OGH's values)",
                                super::MODE_NAMES[mi.min(2)]
                            )),
                            Some(w) => log::write(&format!("cpu limits not set: {w}")),
                        }
                    }
                }
            }
            CpuLimitRoute::None => {}
        }
    }

    // The failure follows the GPU, not the board: 8D2F fails 0x21 in iGPU-only mode and answers it in Hybrid (#81). So ask on
    // every heartbeat while the dGPU is awake, which is when the call can answer and when the setting matters, until the
    // firmware answers. Its own no (a BIOS return code) still ends it. 0x21 is a read.
    // Both GPU retries (the 0x21 question and a failed 0x22) back off from one heartbeat to 15 minutes. Where the GPU's sleep
    // cannot be seen nothing else would stop a call that always fails as a call from going out every 45 s all session.
    pub(crate) fn gpu_retry_due(st: &Inner) -> bool {
        st.gpu_retry_at.is_none_or(|t| Instant::now() >= t)
    }
    fn gpu_retry_failed(st: &mut Inner) {
        st.gpu_retry_gap = if st.gpu_retry_gap == 0 { 45 } else { 900.min(st.gpu_retry_gap * 2) };
        st.gpu_retry_at = Some(Instant::now() + std::time::Duration::from_secs(st.gpu_retry_gap as u64));
    }
    fn gpu_retry_reset(st: &mut Inner) {
        st.gpu_retry_gap = 0;
        st.gpu_retry_at = None;
    }

    /// Under the lock (the heartbeat). The first answer turns GPU power on exactly as if the start had seen it.
    pub(crate) fn retry_gpu_probe(&self, st: &mut Inner) {
        if !st.gpu_probe_pending || st.p.has_gpu_power || self.read_only_st(st) || self.gpu_asleep.load(Ordering::Relaxed) || !Self::gpu_retry_due(st) {
            return;
        }
        match self.hw.get_gpu_power() {
            Ok(_) => {
                st.p.has_gpu_power = true;
                st.gpu_probe_pending = false;
                Self::gpu_retry_reset(st);
                log::write(&format!("generic profile: the GPU power query answered after {} more failures; gpuPower=True", st.gpu_probe_failures));
                self.apply_gpu_core(st, true);
                self.changed();
            }
            Err(ex) => {
                if bios_code(&ex).is_some() {
                    st.gpu_probe_pending = false;
                    log::write(&format!("generic: no GPU power control ({ex})"));
                } else {
                    Self::gpu_retry_failed(st);
                    st.gpu_probe_failures += 1;
                    if st.gpu_probe_failures == 5 {
                        log::write(&format!("generic: GPU power query still failing with the GPU awake ({ex}); asking less and less often"));
                    }
                }
            }
        }
    }

    pub(crate) fn apply_gpu_core(&self, st: &mut Inner, toast: bool) {
        if !st.p.has_gpu_power {
            st.gpu_write_failed = false;
            return;
        }
        // payloads come from the platform profile (Transcend 14: Base {0,0,1,75}, Boost {0,1,1,87}, Max {1,1,1,87} as OGH sends them)
        let g = self.effective_gpu();
        let p = match g {
            GpuLevel::Max => st.p.gpu_max,
            GpuLevel::Boost => st.p.gpu_boost,
            GpuLevel::Base => st.p.gpu_base,
        };
        let (ok, err) = self.try_hw(st, "GPU power", toast, |h| h.set_gpu_power(p[0] != 0, p[1] != 0, p[3] as i32));
        st.gpu_write_failed = !ok && err.as_ref().is_some_and(|e| bios_code(e).is_none());
        if st.gpu_write_failed {
            Self::gpu_retry_failed(st);
        } else if ok {
            Self::gpu_retry_reset(st);
        }
    }

    pub fn driver_wants_fans(st: &Inner) -> bool {
        st.p.driver_for.contains(DriverFor::FAN_LEVELS)
    }
}

// PORT-NOTE: `crate::settings_alias` does not exist; the import at the top stands for `use super::settings::{FanMode, GpuLevel}`.
// It is replaced by that line in the parity review (item 10) - see Open problems in PROGRESS.md.
