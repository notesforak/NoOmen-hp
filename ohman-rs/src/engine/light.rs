// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs 2158-2370 (keyboard lighting hooks) plus SetHideLight (1784), GiveBack (Park/FactoryReset lighting parts) and
// the backlight step of FactoryReset: InitLight, ApplyLightCore, FirmwareLevel, the setters, the effect timer.
//
// PORT-NOTE: the light itself lives in `Inner` (C# `Light`, `LightColors`, `LightHidden`, `fxPhase`, `fxFailures` are all guarded by
// applySync = `Engine::inner`). The effect timer is `Engine::fx` (a Ticker). The "is it a Primax / per-key board" checks are trait
// methods of `Lighting` (is_mcu / is_per_key / release / old_leaders) that hid.rs / mcu_keyboard.rs implement in item 6b.
// Lock order: inner -> settings. Shutdown paths (park, dispose, factory reset) never wait long for the inner lock (`lock_for`).

use super::{Engine, Inner, Ticker};
use crate::lighting::{BiosLighting, DemoLighting, Lighting, ON_FLAG, Rgb, WinLighting};
use crate::log;
use std::sync::{Arc, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// C# `KeyboardLayouts.ZoneRight/ZoneMiddle/ZoneLeft/ZoneWasd` (Keyboard.cs): HP's zone ids. ui/keyboard.rs re-exports these.
pub const ZONE_RIGHT: usize = 0;
pub const ZONE_MIDDLE: usize = 1;
pub const ZONE_LEFT: usize = 2;
pub const ZONE_WASD: usize = 3;

fn parse_colors(s: &str, n: usize) -> Option<Vec<Rgb>> {
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(',').collect();
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        let p = parts.get(i)?;
        r.push(Rgb::try_parse(p.trim())?);
    }
    Some(r)
}

fn join_colors(c: &[Rgb]) -> String {
    c.iter().map(|x| x.hex()).collect::<Vec<_>>().join(",")
}

fn scale_all(c: &[Rgb], level: i32) -> Vec<Rgb> {
    let f = (level as f64 / 100.0).max(0.05);
    c.iter().map(|x| x.scale(f)).collect()
}

/// C# `Engine.SpeedFactor`.
pub fn speed_factor(speed: i32) -> f64 {
    [0.35, 0.6, 1.0, 1.6, 2.4][(speed - 1).clamp(0, 4) as usize]
}

/// Where a zone sits in the wave. The wave used to step through the colour-table numbering, which says nothing about where a zone is,
/// so on a four-zone board the colour jumped instead of flowing across (#87). It goes by position now: left, middle, right, and WASD
/// with the left block it sits in. A step of its own made WASD a different colour from the keys around it (#87).
fn wave_offset(zones: usize, i: usize) -> f64 {
    if zones == 4 {
        let pos = if i == ZONE_LEFT || i == ZONE_WASD {
            0.0
        } else if i == ZONE_MIDDLE {
            1.0
        } else {
            2.0
        };
        return -pos * 70.0; // about 70 degrees of hue per zone, travelling left to right
    }
    i as f64 * (360.0 / zones.max(1) as f64)
}

/// Colour of zone i at a given phase for an effect. Shared with the editor's preview.
pub fn effect_frame(effect: i32, phase: f64, base: &[Rgb], i: usize) -> Rgb {
    match effect {
        1 => base[i].scale(0.15 + 0.85 * (0.5 + 0.5 * (phase * 1.6).sin())), // breathe
        2 => Rgb::from_hue(phase * 25.0),                                      // cycle: every zone through the spectrum
        3 => Rgb::from_hue(phase * 25.0 + wave_offset(base.len(), i)),         // wave: zones offset
        _ => base[i],
    }
}

/// The level bits of the backlight byte as the firmware holds them now, so a mode change or a re-apply does not undo the Fn backlight
/// key. OGH only ever writes 100 (0xE4 / 0x64), but board 8EDE's Fn key moves the byte from 0xE4 to 0xB2 (on, level 50), and writing
/// 100 back on every apply put the keyboard back to full whatever the owner had picked. Anything outside 1..100 (0x00 while Windows
/// drives the Transcend 14, an unreadable byte) is 100, which is what was written before.
fn firmware_level(light: &Arc<dyn Lighting>) -> i32 {
    if !light.is_bios() {
        return 100;
    }
    match light.get_backlight() {
        Ok(v) => {
            let lv = v & 0x7F;
            if (1..=100).contains(&lv) { lv } else { 100 }
        }
        Err(_) => 100,
    }
}

impl Engine {
    // ---------- access ----------
    /// C# `Light != null`: a keyboard lighting object was found and is in use.
    pub fn light_present(&self) -> bool {
        self.lock().light.is_some()
    }

    /// C# `Light`.
    pub fn light(&self) -> Option<Arc<dyn Lighting>> {
        self.lock().light.clone()
    }

    /// C# `LightHidden`: what was detected when the owner had hidden the keyboard page, else None.
    pub fn light_hidden(&self) -> Option<String> {
        self.lock().light_hidden.clone()
    }

    /// C# `LightColors`: what the app believes the zones show.
    pub fn light_colors(&self) -> Vec<Rgb> {
        self.lock().light_colors.clone()
    }

    /// C# `LightUntouched`: a Primax keyboard its owner has not asked us to light yet: nothing is written to it.
    pub fn light_untouched(&self) -> bool {
        let mcu = self.lock().light.as_ref().is_some_and(|l| l.is_mcu());
        mcu && !self.sg().mcu_light_chosen
    }

    /// C# `FrameChanged +=`: an effect frame was written to the keyboard (worker thread).
    pub fn on_frame_changed(&self, f: impl Fn(&[Rgb]) + Send + Sync + 'static) {
        self.handlers.lock().unwrap_or_else(|e| e.into_inner()).frame_changed = Some(Arc::new(f));
    }

    fn fire_frame(&self, frame: &[Rgb]) {
        let h = self.handlers.lock().unwrap_or_else(|e| e.into_inner()).frame_changed.clone();
        if let Some(h) = h {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(frame)));
        }
    }

    /// The engine lock, but never for longer than `ms`: shutdown and effect paths must not hang behind a stuck firmware call.
    fn lock_for(&self, ms: u64) -> Option<MutexGuard<'_, Inner>> {
        let deadline = Instant::now() + Duration::from_millis(ms);
        loop {
            match self.inner.try_lock() {
                Ok(g) => return Some(g),
                Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    fn light_arc(&self) -> Option<Arc<dyn Lighting>> {
        self.lock_for(1000).and_then(|st| st.light.clone())
    }

    /// Not under `Try`: lighting lives behind a different command id (0x20009) from everything else (0x20008), and the two are not
    /// supported together. Board 8574 answers every lighting call and returns rc 3 for every performance one, so gating the backlight
    /// on whether we understand the board's fan and mode bytes hid a keyboard that works. Nothing here writes a performance byte,
    /// so read-only has no say over it.
    fn try_light(&self, what: &str, f: impl FnOnce() -> anyhow::Result<()>) -> bool {
        match f() {
            Ok(()) => true,
            Err(e) => {
                log::write(&format!("FAIL {what}: {e}"));
                self.fire_toast(&format!("{what} failed: {e}"), true);
                false
            }
        }
    }

    fn scaled(&self, c: &[Rgb]) -> Vec<Rgb> {
        let level = self.sg().light_level;
        scale_all(c, level)
    }

    // ---------- init ----------
    pub(crate) fn init_light(&self, apply: bool) {
        let mut st = self.lock();
        if let Err(e) = self.init_light_core(&mut st, apply) {
            log::write(&format!("lighting init: {e}"));
            st.light = None;
        }
    }

    fn init_light_core(&self, st: &mut Inner, apply: bool) -> anyhow::Result<()> {
        let demo = self.hw.is_demo();
        // Not read-only (see try_light), but not a desktop either: there is no built-in keyboard for 0x20009 to light, and on 89B5
        // (#83) 1.3.0 rewrote its backlight byte at start on a machine it showed as read-only.
        let mut light: Option<Arc<dyn Lighting>> = if demo {
            Some(Arc::new(DemoLighting::new()) as Arc<dyn Lighting>)
        } else if st.bios_ok && !st.desktop {
            BiosLighting::detect(self.hw.clone()).map(|b| Arc::new(b) as Arc<dyn Lighting>)
        } else {
            None
        };
        // A keyboard the firmware describes as white-only starts hidden, once. It goes through the owner's own switch rather than
        // around it, so Settings > Keyboard lighting controls still brings the page back and that choice then stands.
        if apply {
            if let Some(l) = &light {
                let seen = self.sg().white_light_seen;
                if l.white_only() && !seen {
                    {
                        let mut s = self.sg();
                        s.white_light_seen = true;
                        s.hide_light = true;
                        s.save();
                    }
                    log::write("keyboard lighting: the firmware describes a white-only backlight; keyboard page hidden (Settings brings it back)");
                }
            }
        }
        // The owner said there is nothing here worth a page. The two white-only shapes above are caught for them; any other white
        // keyboard still looks like a four-zone one from here, so this is their call. Detect has only read; from here on nothing is
        // written, and the Fn key keeps working because the firmware handles it without us. Not on the probe-only path: the support
        // report should still say what keyboard this is.
        let hide = self.sg().hide_light;
        if apply && hide {
            if let Some(l) = &light {
                log::write(&format!("keyboard lighting: hidden in Settings ({} detected); the keyboard is left alone", l.describe()));
                st.light_hidden = Some(l.describe());
                st.light = None;
                return Ok(());
            }
        }
        // A per-key board answers the firmware calls and lights nothing by them. Its colours live on the keyboard's own HID lighting
        // interface, so look for that before giving up on it. The Primax keyboards of the 2021-2024 OMEN 16/17 (0461:4E9A / 4E9B)
        // come first: they have no LampArray at all, HP's own MCU protocol on their mi_02 interface is what OGH uses.
        if !demo && light.as_ref().is_some_and(|l| l.inert()) {
            // The Primax MCU keyboard is asked first. A tested table (Cybug) wins outright; an untested one gives way to a keyboard
            // LampArray that is actually there, and is used only when there is none.
            let mcu = crate::mcu_keyboard::McuKeyboardLighting::detect();
            let lamp = if mcu.as_ref().is_some_and(|m| m.tested()) { None } else { crate::hid::LampArray::find_keyboard() };
            match (mcu, lamp) {
                (m, Some(la)) => {
                    if m.is_some() {
                        log::write("mcu keyboard: untested table, a keyboard LampArray is present and drives it instead");
                    }
                    // C# KeyboardLayouts.Followers(la): lamps no drawn key owns copy the colour of the lamp they sit next to.
                    let lead = crate::ui::keyboard::followers(&la);
                    light = Some(Arc::new(crate::hid::PerKeyLighting::new(la, Some(lead))) as Arc<dyn Lighting>);
                }
                (Some(m), None) => {
                    light = Some(Arc::new(m) as Arc<dyn Lighting>);
                }
                (None, None) => log::write("per-key board with no HID lighting interface we can drive; colours left to Windows"),
            }
            if apply {
                WinLighting::warm();
            }
        }
        let Some(light) = light else {
            return Ok(());
        };
        // Until its owner picks a mode, a Primax keyboard keeps showing whatever its own firmware shows: we cannot read its map back,
        // and a saved mode from the years it was inert (off, mostly) would otherwise blank it the first time this build starts.
        if apply && light.is_mcu() {
            let chosen = self.sg().mcu_light_chosen;
            if !chosen {
                self.sg().light_colors = String::new();
            }
        }
        // One-time repair. Before this build a per-key keyboard was initialised to white for every lamp, and InitLight then saved that
        // array as the owner's own colours. It is the right length, so it parses cleanly and would be painted straight back. Drop it
        // once and let the new default stand.
        if apply && light.is_per_key() {
            let done = self.sg().per_key_reset;
            if !done {
                {
                    let mut s = self.sg();
                    s.light_colors = String::new();
                    s.per_key_reset = true;
                    s.save();
                }
                log::write("cleared the saved per-key colours once; they were the old all-white default");
            }
        }
        let fw = light.get_colors()?;
        let saved = self.sg().light_colors.clone();
        let mut parsed = parse_colors(&saved, light.zones());
        // 1.2.2 drew a Primax keyboard without P1-P6, Menu, the Ins..PgDn block and a few more; those keys copied a drawn neighbour and
        // their own stored colour was never set. Now that each is drawn and lit by itself, give each the colour it was showing, once,
        // so an owner's keyboard looks the same after the update instead of those keys turning white.
        if apply && light.is_mcu() {
            let (chosen, migrated) = {
                let s = self.sg();
                (s.mcu_light_chosen, s.mcu_layout_migrated)
            };
            if chosen && !migrated {
                if let Some(c) = parsed.as_mut() {
                    let from = light.old_leaders();
                    for i in 0..from.len().min(c.len()) {
                        let f = from[i];
                        if f >= 0 && (f as usize) < c.len() {
                            c[i] = c[f as usize];
                        }
                    }
                    {
                        let mut s = self.sg();
                        s.light_colors = join_colors(c);
                        s.mcu_layout_migrated = true;
                        s.save();
                    }
                    log::write("mcu keyboard: keys drawn for the first time take the colour they showed before");
                }
            }
        }
        let colors = match parsed {
            Some(c) => c,
            None => {
                let mut c = fw;
                // Nothing is written until the owner picks a mode, and the map cannot be read back, so a white start is only what the
                // first pick of Static shows, instead of blanking the keyboard.
                if light.is_mcu() {
                    for x in c.iter_mut() {
                        *x = Rgb::new(255, 255, 255);
                    }
                }
                if apply {
                    self.sg().light_colors = join_colors(&c); // first run: keep what the keyboard shows now
                }
                c
            }
        };
        let mut mode = self.sg().light;
        if mode < 0 {
            // A Primax keyboard has no Dynamic Lighting entry of its own; has_control would report whatever other device is listed
            // (a Logitech driver on 8BAD), so it starts as "ours, lit".
            mode = if light.is_mcu() {
                1
            } else if WinLighting::has_control() {
                2
            } else if (light.get_backlight()? & ON_FLAG) != 0 {
                1
            } else {
                0
            };
            if apply {
                self.sg().light = mode;
            }
        }
        let (effect, level, shown) = {
            let s = self.sg();
            (s.light_effect, s.light_level, if apply { s.light } else { mode })
        };
        let win = if WinLighting::present() {
            format!(", Windows Dynamic Lighting present{}", if WinLighting::has_control() { " (in control)" } else { "" })
        } else {
            String::new()
        };
        log::write(&format!("lighting: {}, mode {}, effect {}, level {}{}", light.describe(), shown, effect, level, win));
        st.light_colors = colors;
        st.light = Some(light);
        Ok(())
    }

    // ---------- apply ----------
    /// Push the chosen lighting state to the keyboard. Caller holds the engine lock.
    pub(crate) fn apply_light_core(&self, st: &mut Inner) {
        let Some(light) = st.light.clone() else {
            return;
        };
        self.stop_effect();
        // A keyboard nothing here can light is left entirely alone, Windows' switch included: taking Dynamic Lighting "for" it took
        // whatever else was listed, a Logitech driver on one OMEN 17.
        if light.inert() {
            return;
        }
        let mcu = light.is_mcu();
        let (mode, effect, chosen) = {
            let s = self.sg();
            (s.light, s.light_effect, s.mcu_light_chosen)
        };
        // Windows cannot drive a Primax keyboard (it has no LampArray), so "Windows" there means hands off, and Dynamic Lighting is
        // never switched either way on its behalf.
        if mcu && (!chosen || mode == 2) {
            return;
        }
        if mode == 2 {
            light.release(); // Windows paints; we stay out of it
            WinLighting::set_control(true);
            return;
        }
        // Record that we took it. Plenty of people switch Dynamic Lighting off themselves because it fights vendor software, and
        // handing it back on exit to someone who never had it on would be us turning a Windows feature on behind their back.
        // has_control, not present: present only counts HP's virtual device, and a Darfon per-key keyboard can be listed with no
        // virtual device beside it, which left Windows repainting over us.
        if !mcu && WinLighting::has_control() {
            {
                let mut s = self.sg();
                s.took_win_lighting = true;
                s.save();
            }
            WinLighting::set_control(false); // take the keyboard first or Windows overwrites us
        }
        let colors = self.scaled(&st.light_colors);
        self.try_light("Keyboard lighting", || {
            if mode == 1 {
                light.set_colors(&colors)?;
            }
            // brightness is in the colours; the level byte is the Fn key's
            light.set_backlight(mode == 1, firmware_level(&light))
        });
        if mode == 1 && effect != 0 {
            self.start_effect(st);
        }
    }

    fn release_per_key_st(&self, st: &Inner) {
        if let Some(l) = &st.light {
            l.release();
        }
    }

    /// Hand a per-key / Primax keyboard back. Takes the lock only briefly (shutdown path).
    pub(crate) fn release_per_key(&self) {
        if let Some(l) = self.light_arc() {
            l.release();
        }
    }

    pub(crate) fn dispose_light(&self) {
        if let Some(mut st) = self.lock_for(1000) {
            st.light = None; // dropping the last Arc is C# Dispose()
        }
    }

    // ---------- setters ----------
    pub fn set_light(&self, mode: i32, effect: i32, announce: bool) {
        let mcu = self.lock().light.as_ref().is_some_and(|l| l.is_mcu());
        {
            let mut s = self.sg();
            s.light = mode.clamp(0, 2);
            s.light_effect = effect.clamp(0, 3);
            if mcu {
                s.mcu_light_chosen = true;
            }
            s.save();
        }
        {
            let mut st = self.lock();
            self.apply_light_core(&mut st);
        }
        if announce {
            let (m, e) = {
                let s = self.sg();
                (s.light, s.light_effect)
            };
            let text = if m == 2 {
                "Keyboard: Windows Dynamic Lighting"
            } else if m == 0 {
                "Keyboard off"
            } else {
                ["Keyboard static", "Keyboard breathe", "Keyboard cycle", "Keyboard wave"][e.clamp(0, 3) as usize]
            };
            self.say(text);
        }
        self.changed();
    }

    /// zones = None: every zone.
    pub fn set_light_color(&self, zones: Option<&[usize]>, c: Rgb) {
        {
            let mut st = self.lock();
            let Some(light) = st.light.clone() else {
                return;
            };
            for i in 0..st.light_colors.len() {
                if zones.is_none_or(|z| z.contains(&i)) {
                    st.light_colors[i] = c;
                }
            }
            {
                let mut s = self.sg();
                s.light_colors = join_colors(&st.light_colors);
                if s.light != 1 {
                    s.light = 1;
                }
                if light.is_mcu() {
                    s.mcu_light_chosen = true;
                }
                s.save();
            }
            self.apply_light_core(&mut st);
        }
        self.changed();
    }

    pub fn set_light_speed(&self, speed: i32) {
        {
            let mut s = self.sg();
            s.light_speed = speed.clamp(1, 5);
            s.save();
        }
        self.changed();
    }

    pub fn set_light_level(&self, level: i32) {
        {
            let mut s = self.sg();
            s.light_level = level.clamp(0, 100);
            s.save();
        }
        {
            let st = self.lock();
            let (mode, effect, chosen) = {
                let s = self.sg();
                (s.light, s.light_effect, s.mcu_light_chosen)
            };
            if let Some(light) = st.light.clone() {
                let untouched = light.is_mcu() && !chosen;
                if mode == 1 && effect == 0 && !untouched {
                    let colors = self.scaled(&st.light_colors);
                    self.try_light("Keyboard brightness", || light.set_colors(&colors));
                }
            }
        }
        self.changed();
    }

    /// Hiding takes effect now: the effect timer stops, Windows gets back a keyboard we took from it, and Light goes none so nothing
    /// reaches the keyboard again. Showing it again needs a restart, because the window builds the keyboard page once, from the
    /// keyboard it found at start.
    pub fn set_hide_light(&self, hide: bool) {
        {
            let mut s = self.sg();
            s.hide_light = hide;
            s.save();
        }
        if hide {
            let mut st = self.lock();
            self.stop_effect();
            self.release_per_key_st(&st);
            if !self.hw.is_demo() {
                let took = self.sg().took_win_lighting;
                if took {
                    WinLighting::set_control(true);
                    let mut s = self.sg();
                    s.took_win_lighting = false;
                    s.save();
                }
            }
            // the report said "none detected" after a hide in the session (#103)
            let d = st.light.as_ref().map(|l| l.describe());
            if let Some(d) = d {
                st.light_hidden = Some(d);
            }
            st.light = None;
        }
        log::write(&format!("keyboard lighting {}", if hide { "hidden in Settings" } else { "shown again from the next start" }));
        self.changed();
    }

    // ---------- effects ----------
    // Software effects: a frame every 120 ms through the same colour-table write (OGH animates the same way, ~15 fps).
    pub(crate) fn stop_effect(&self) {
        let t = self.fx.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = t {
            t.stop();
        }
    }

    fn start_effect(&self, st: &mut Inner) {
        st.fx_failures = 0;
        let mut g = self.fx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = g.take() {
            old.stop();
        }
        let me = self.me.clone();
        *g = Some(Ticker::start("light-fx", 120, 120, move || {
            if let Some(e) = me.upgrade() {
                e.effect_tick();
            }
        }));
    }

    fn effect_tick(&self) {
        // C# Monitor.TryEnter(applySync, 50): a tick that cannot get the lock quickly is simply skipped.
        let Some(mut st) = self.lock_for(50) else {
            return;
        };
        let Some(light) = st.light.clone() else {
            return;
        };
        let (mode, effect, speed, level) = {
            let s = self.sg();
            (s.light, s.light_effect, s.light_speed, s.light_level)
        };
        if mode != 1 || effect == 0 || st.light_colors.is_empty() {
            return;
        }
        st.fx_phase += 0.12 * speed_factor(speed);
        let phase = st.fx_phase;
        let frame: Vec<Rgb> = (0..st.light_colors.len()).map(|i| effect_frame(effect, phase, &st.light_colors, i)).collect();
        let scaled = scale_all(&frame, level);
        let mut fire = false;
        let mut stop = false;
        match light.set_colors(&scaled) {
            Ok(()) => {
                st.fx_failures = 0;
                fire = true;
            }
            Err(e) => {
                st.fx_failures += 1;
                if st.fx_failures >= 5 {
                    log::write(&format!("effect stopped: {e}"));
                    stop = true;
                }
            }
        }
        drop(st);
        if stop {
            self.stop_effect();
        }
        if fire {
            self.fire_frame(&scaled); // never with the engine lock held: a handler may call back in
        }
    }

    // ---------- hand-back ----------
    /// Hand the keyboard back to Windows Dynamic Lighting; true when something was given back. To paint it at all we switch Windows
    /// Dynamic Lighting off, and we were never switching it back: quitting left the keyboard frozen on the last thing we wrote, with
    /// Windows told to keep out of it. One owner uninstalled Ohman, rebooted, and still had our colours.
    /// `park_path` true = the Park path (state saved and logged); false = FactoryReset (the dialog reports it, the next save keeps it).
    /// `_what` is the C# catch-block label; `WinLighting::set_control` logs its own failures.
    pub(crate) fn give_back_win_lighting(&self, _what: &str, park_path: bool) -> bool {
        if self.hw.is_demo() {
            return false;
        }
        let took = self.sg().took_win_lighting;
        if !took {
            return false;
        }
        WinLighting::set_control(true);
        {
            let mut s = self.sg();
            s.took_win_lighting = false;
            if park_path {
                s.save();
            }
        }
        if park_path {
            log::write("handed the keyboard back to Windows Dynamic Lighting");
        }
        true
    }

    /// Factory reset step: puts the backlight back on, adds a line to `done` when it did something.
    /// A Primax keyboard has no backlight byte to put back; releasing it afterwards and the next restart do.
    pub(crate) fn reset_backlight(&self, done: &mut Vec<String>) {
        if self.hw.is_demo() {
            return;
        }
        if let Some(l) = self.light_arc() {
            if !l.is_mcu() {
                self.try_light("Reset backlight", || l.set_backlight(true, 100));
                done.push("turned the keyboard backlight back on".to_string());
            }
        }
    }
}

