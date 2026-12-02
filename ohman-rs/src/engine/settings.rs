// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.cs lines 1-376: FanMode / KeyAction / GpuLevel, ModeProfile and Settings (the `noomen.state` file, earlier `ohman.state`).
// The file format, key names and migration steps are identical to the C# build so a state file moves between the two.

use crate::log;
use crate::meta;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

/// PORT-NOTE: C# `HotkeyTable.Count` / `HotkeyTable.Keys` (Hotkeys.cs). hotkeys.rs (item 7a) re-exports these two.
pub const HOTKEY_COUNT: usize = 6;
pub const HOTKEY_KEYS: [&str; HOTKEY_COUNT] = ["Eco", "Balanced", "Performance", "MaxFan", "Cycle", "Benchmark"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanMode {
    Auto = 0,
    Max = 1,
    Manual = 2,
    Custom = 3, // the user's own curve, per mode
}

impl FanMode {
    pub fn from_int(n: i32) -> FanMode {
        match n.clamp(0, 3) {
            0 => FanMode::Auto,
            1 => FanMode::Max,
            2 => FanMode::Manual,
            _ => FanMode::Custom,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Cycle = 0,
    Show = 1,
    MaxFan = 2,
    Off = 3,
    Run = 4,
}

impl KeyAction {
    pub fn from_int(n: i32) -> KeyAction {
        match n.clamp(0, 4) {
            0 => KeyAction::Cycle,
            1 => KeyAction::Show,
            2 => KeyAction::MaxFan,
            3 => KeyAction::Off,
            _ => KeyAction::Run,
        }
    }
}

/// {cTGP, PPAB} = {0,0} / {0,1} / {1,1}, the three payloads OGH sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuLevel {
    Base = 0,
    Boost = 1,
    Max = 2,
}

impl GpuLevel {
    pub fn from_int(n: i32) -> GpuLevel {
        match n.clamp(0, 2) {
            0 => GpuLevel::Base,
            1 => GpuLevel::Boost,
            _ => GpuLevel::Max,
        }
    }
}

/// C# `Settings.TryInt`: decimal, or hex with a 0x prefix.
pub fn try_int(v: &str) -> Option<i32> {
    let t = v.trim();
    if t.len() >= 2 && t.is_char_boundary(2) && t[..2].eq_ignore_ascii_case("0x") {
        // NumberStyles.HexNumber reads 8 hex digits as a two's-complement int
        return u32::from_str_radix(&t[2..], 16).ok().map(|x| x as i32);
    }
    t.parse::<i32>().ok()
}

/// C# `bool.TryParse`: "true"/"false", any case, surrounding white space allowed.
pub fn try_bool(v: &str) -> Option<bool> {
    let t = v.trim();
    if t.eq_ignore_ascii_case("true") {
        Some(true)
    } else if t.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

fn b(v: bool) -> &'static str {
    if v { "True" } else { "False" }
}

fn cut(v: &str, max: usize) -> String {
    v.chars().take(max).collect()
}

/// Fan, power-gain and GPU choices are remembered per performance mode (like tabs): switching to a mode applies its own set.
#[derive(Clone, Debug)]
pub struct ModeProfile {
    pub fan: FanMode,
    pub fan1: i32,
    pub fan2: i32,
    /// fan level at CURVE_TEMPS, the CPU fan (both when linked); None until seeded from the profile
    pub curve_levels: Option<Vec<i32>>,
    /// the GPU fan's own curve, used when curve_linked is off
    pub gpu_curve_levels: Option<Vec<i32>>,
    pub curve_linked: bool, // one curve for both fans (the hotter chip wins)
    pub curve_floor: i32,   // lowest level the curve may drive (0 = the profile's own floor)
    pub curve_ramp: i32,    // seconds the curve must want the fans before they start from off, and per 300 rpm step after (1 = at once, 10 = very gentle)
    pub tdp_offset: i32,
    pub gpu: GpuLevel,
    pub gpu_auto: bool, // follow the mode: Eco->Base, Balanced->Boost, Performance->Max (what OGH does)
}

impl Default for ModeProfile {
    fn default() -> Self {
        ModeProfile {
            fan: FanMode::Auto,
            fan1: 30,
            fan2: 30,
            curve_levels: None,
            gpu_curve_levels: None,
            curve_linked: true,
            curve_floor: 0,
            curve_ramp: 5,
            tdp_offset: 0,
            gpu: GpuLevel::Boost,
            gpu_auto: true,
        }
    }
}

fn parse_curve(v: &str) -> Option<Vec<i32>> {
    let parts: Vec<&str> = v.split(',').collect();
    if parts.len() != super::CURVE_TEMPS.len() {
        return None;
    }
    let mut lv = Vec::with_capacity(parts.len());
    for p in parts {
        lv.push(try_int(p.trim())?);
    }
    Some(lv)
}

fn join_curve(lv: &[i32]) -> String {
    lv.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
}

impl ModeProfile {
    pub fn apply(&mut self, k: &str, v: &str) {
        match k {
            "Fan" => {
                if let Some(n) = try_int(v) {
                    self.fan = FanMode::from_int(n);
                }
            }
            "Curve" => {
                if let Some(lv) = parse_curve(v) {
                    self.curve_levels = Some(lv);
                }
            }
            "GpuCurve" => {
                if let Some(lv) = parse_curve(v) {
                    self.gpu_curve_levels = Some(lv);
                }
            }
            "CurveLink" => {
                if let Some(x) = try_bool(v) {
                    self.curve_linked = x;
                }
            }
            "CurveFloor" => {
                if let Some(n) = try_int(v) {
                    self.curve_floor = n.clamp(0, 99);
                }
            }
            "CurveRamp" => {
                if let Some(n) = try_int(v) {
                    self.curve_ramp = n.clamp(1, 10);
                }
            }
            "Fan1" => {
                if let Some(n) = try_int(v) {
                    self.fan1 = n;
                }
            }
            "Fan2" => {
                if let Some(n) = try_int(v) {
                    self.fan2 = n;
                }
            }
            "TdpOffset" => {
                if let Some(n) = try_int(v) {
                    self.tdp_offset = n.clamp(0, 30); // the engine clamps again to the profile's range
                }
            }
            "Gpu" => {
                if let Some(n) = try_int(v) {
                    self.gpu = GpuLevel::from_int(n);
                }
            }
            "GpuAuto" => {
                if let Some(x) = try_bool(v) {
                    self.gpu_auto = x;
                }
            }
            _ => {}
        }
    }

    pub fn write(&self, sb: &mut String, prefix: &str) {
        let mut line = |s: String| {
            sb.push_str(&s);
            sb.push_str("\r\n");
        };
        line(format!("{prefix}Fan={}", self.fan as i32));
        line(format!("{prefix}Fan1={}", self.fan1));
        line(format!("{prefix}Fan2={}", self.fan2));
        line(format!("{prefix}TdpOffset={}", self.tdp_offset));
        line(format!("{prefix}Gpu={}", self.gpu as i32));
        line(format!("{prefix}GpuAuto={}", b(self.gpu_auto)));
        if let Some(c) = &self.curve_levels {
            line(format!("{prefix}Curve={}", join_curve(c)));
        }
        if let Some(c) = &self.gpu_curve_levels {
            line(format!("{prefix}GpuCurve={}", join_curve(c)));
        }
        line(format!("{prefix}CurveLink={}", b(self.curve_linked)));
        line(format!("{prefix}CurveFloor={}", self.curve_floor));
        line(format!("{prefix}CurveRamp={}", self.curve_ramp));
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub mode_index: i32, // 0 Eco, 1 Balanced, 2 Performance
    /// one profile per mode; Performance defaults to OGH's +15 W gain, the others to +0
    pub modes: [ModeProfile; 3],
    pub key: KeyAction, // what the OMEN key does; Shift+F11 (a normal hotkey) cycles modes
    pub key_id: u32,
    pub key_data: u32, // hpqBEvnt EventID / EventData of the OMEN key; 0 = use the platform profile's values
    pub suppress_ogh: bool,
    pub hotkeys: bool,
    pub eco_on_battery: bool,
    pub sync_win_power: bool, // mirror mode into the Windows power-mode overlay
    pub eco_cool: bool,       // true: Eco uses the BIOS "cool" fan policy (0x50). Off = exactly what OGH sends for Eco (0x30).
    pub heartbeat_sec: i32,   // firmware forgets fan settings after 120 s without a call
    // Both off unless asked for: Max is something a person turns on, and it stays on until they turn it off. They were on by
    // default, and an idle machine at max fan is below 60 C within a minute, so "Max" lasted about four minutes and then read
    // as the app dropping the setting (the maintainer's own log, 2026-11-13).
    pub max_back_when_cool: bool, // leave max fan once the CPU has been below 60 C for two minutes
    pub max_stop_after_min: i32,  // leave max fan after this many minutes (0 = never)
    pub manual_linked: bool,      // the two manual sliders move together
    pub update_checked: i64,      // ticks of the last successful update check (self-update itself is not ported; key kept)
    pub checked_from: String,
    pub latest_version: String,
    pub win_x: i32,
    pub win_y: i32,
    pub start_hidden: bool,
    pub name: String, // display name shown in the window/tray (empty = "Ohman")
    pub light: i32,   // keyboard: 0 off, 1 Ohman's colours, 2 Windows Dynamic Lighting; -1 = not chosen yet
    pub light_colors: String, // zone colours RRGGBB,RRGGBB,... (seeded from the firmware on first run)
    pub light_level: i32,     // brightness 0..100, applied by scaling the colours
    pub light_effect: i32,    // 0 static, 1 breathe, 2 cycle, 3 wave (software effects, ~8 frames/s)
    pub light_speed: i32,     // 1..5
    pub hide_light: bool,     // the owner turned the keyboard controls off: nothing is read or written to it
    pub white_light_seen: bool, // a white-only backlight was detected and hide_light set for it, once
    pub refresh_hz: i32,      // chosen panel refresh rate (0 = leave Windows alone)
    pub low_hz_on_battery: bool, // lowest refresh rate on battery, back to refresh_hz (or the highest) on AC
    pub tray_temp: bool,      // CPU temperature drawn on the tray icon
    pub poll_ms: i32,         // sensor refresh while the window is open
    pub took_win_lighting: bool, // we switched Windows Dynamic Lighting off and owe it back
    pub per_key_reset: bool,  // the one-time clear of the all-white per-key array
    pub mcu_light_chosen: bool, // a Primax per-key keyboard is left alone until its owner picks a mode
    pub mcu_layout_migrated: bool, // 1.2.3: keys first drawn in 1.2.3 took their old neighbour's colour
    pub autostart_exe: String, // the exe the logon task was last registered for
    pub fan_before_max: i32,  // FanMode that Max interrupted; survives a restart
    pub dead_zone: i32,       // the ACPI zone reading (tenths of a kelvin) that proved to be a constant here, 0 = none
    pub info_dismissed: bool, // the first-on-this-board note, closed by the user
    pub guard: bool,          // thermal guard: force max fan when the machine runs away
    pub guard_cpu: i32,
    pub guard_chassis: i32, // the guard's own limits, 0 = the profile's
    pub guard_level: i32,   // what it forces: 0 = max fan, else a fan level
    pub guard_hold: i32,    // seconds below the limits before it lets go, 0 = the profile's
    pub update_on_launch: bool, // (self-update is not ported; key kept for state-file parity)
    pub key_command: String, // KeyAction::Run: command line the OMEN key starts
    pub hotkey_text: Vec<Option<String>>, // per action: None = default, Some("") = none, else "Ctrl+Alt+E"
    pub driver_use: bool,    // use the PawnIO driver when it is installed
    pub fan_ceiling_seen: i32, // top fan level measured on this machine, 0 = not learned yet
    pub max_ignored: bool,   // this firmware takes the max-fan command and does nothing with it
    pub fan_levels_refused_on: String, // board whose firmware refused fan levels with its own error code in an earlier session
    pub driver_installed_by_ohman: bool, // we put it there, so Uninstall may offer to take it away
    pub driver_restart_pending: bool, // the installer asked for a restart and has not had one
    pub driver_nudge_dismissed: String, // the Ohman version whose Home-page nudge was closed
    pub no_persist: bool,    // set when --set overrides are in effect: never write them back to the file
    pub saved_mode_override: i32, // while battery forces Eco, the file keeps the user's own mode
    pub bench_warm: i32,     // benchmark: warm up auto / 2:00 / skip
    pub bench_measure: i32,  // measure 0:30 / 1:00 / 3:00
    pub share_layout: i32,   // share card: 0 Summary, 1 Graphs, 2 Square
    pub bench_pill: bool,    // the small overlay over the game during a run
    /// per game (exe name, lower case): the settings line the owner typed
    pub game_settings: BTreeMap<String, String>,
    pub first_run: bool, // no state file yet: first launch on this machine
    pub ver: i32,        // version of the file this was read from; 0 = written before versioning
}

pub const FILE_VER: i32 = 3;

static SAVE_SYNC: Mutex<()> = Mutex::new(());

pub fn file_path() -> PathBuf {
    meta::migrate_old_names(); // ohman.state -> noomen.state, once
    meta::exe_dir().join(format!("{}.state", meta::FILE_STEM))
}

fn tmp_path() -> PathBuf {
    let mut p = file_path().into_os_string();
    p.push(".tmp");
    PathBuf::from(p)
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode_index: 1,
            modes: [ModeProfile::default(), ModeProfile::default(), ModeProfile { tdp_offset: 15, ..ModeProfile::default() }],
            key: KeyAction::Show,
            key_id: 0,
            key_data: 0,
            suppress_ogh: true,
            hotkeys: true,
            eco_on_battery: false,
            sync_win_power: true,
            eco_cool: false,
            heartbeat_sec: 45,
            max_back_when_cool: false,
            max_stop_after_min: 0,
            manual_linked: true,
            update_checked: 0,
            checked_from: String::new(),
            latest_version: String::new(),
            win_x: -1,
            win_y: -1,
            start_hidden: false,
            name: String::new(),
            light: -1,
            light_colors: String::new(),
            light_level: 100,
            light_effect: 0,
            light_speed: 3,
            hide_light: false,
            white_light_seen: false,
            refresh_hz: 0,
            low_hz_on_battery: false,
            tray_temp: true,
            poll_ms: 2000,
            took_win_lighting: false,
            per_key_reset: false,
            mcu_light_chosen: false,
            mcu_layout_migrated: false,
            autostart_exe: String::new(),
            fan_before_max: 0,
            dead_zone: 0,
            info_dismissed: false,
            guard: true,
            guard_cpu: 0,
            guard_chassis: 0,
            guard_level: 0,
            guard_hold: 0,
            update_on_launch: true,
            key_command: String::new(),
            hotkey_text: vec![None; HOTKEY_COUNT],
            driver_use: true,
            fan_ceiling_seen: 0,
            max_ignored: false,
            fan_levels_refused_on: String::new(),
            driver_installed_by_ohman: false,
            driver_restart_pending: false,
            driver_nudge_dismissed: String::new(),
            no_persist: false,
            saved_mode_override: -1,
            bench_warm: 0,
            bench_measure: 1,
            share_layout: 0,
            bench_pill: true,
            game_settings: BTreeMap::new(),
            first_run: false,
            ver: 0,
        }
    }
}

impl Settings {
    /// The profile of the current mode.
    pub fn cur(&self) -> &ModeProfile {
        &self.modes[self.mode_index.clamp(0, 2) as usize]
    }
    pub fn cur_mut(&mut self) -> &mut ModeProfile {
        let i = self.mode_index.clamp(0, 2) as usize;
        &mut self.modes[i]
    }

    pub fn load() -> Settings {
        let mut s = Settings::default();
        let path = file_path();
        if !path.exists() {
            s.first_run = true;
            return s;
        }
        match fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let text = text.trim_start_matches('\u{feff}');
                for raw in text.lines() {
                    let line = raw.trim();
                    let eq = line.find('=');
                    match eq {
                        Some(e) if !line.is_empty() && !line.starts_with('#') && e >= 1 => {
                            s.apply(line[..e].trim(), line[e + 1..].trim());
                        }
                        _ => {}
                    }
                }
                s.migrate();
            }
            Err(e) => log::write(&format!("settings load: {e}")),
        }
        s
    }

    /// Carry an older file forward. A default that changes is invisible to anyone who already has a file: the old default is
    /// sitting in it as if they had chosen it. Each step here undoes exactly one such change.
    fn migrate(&mut self) {
        // v1: the OMEN key defaulted to Cycle. It now opens the window (Shift+F11 cycles), so a file that never saw the new
        // default and still says Cycle is the old default, not a choice.
        if self.ver < 2 && self.key == KeyAction::Cycle {
            self.key = KeyAction::Show;
            log::write("settings: OMEN key moved to the new default (open the window)");
        }
        // v2: max fan ended by itself by default, when cool and after 30 minutes. Both are off by default now. A file holding
        // exactly that pair never had either one touched; anyone who changed one keeps both.
        if self.ver < 3 && self.max_back_when_cool && self.max_stop_after_min == 30 {
            self.max_back_when_cool = false;
            self.max_stop_after_min = 0;
            log::write("settings: max fan no longer stops by itself (the new default); both switches are on the Fans page");
        }
        if self.ver != FILE_VER {
            self.ver = FILE_VER;
            self.save();
        }
    }

    /// Apply one key=value pair (used by load and by the --set command-line override).
    pub fn apply(&mut self, k: &str, v: &str) {
        let kb = k.as_bytes();
        // per-mode keys: M0.Fan=... M1.TdpOffset=... (M0 Eco, M1 Balanced, M2 Performance)
        if kb.len() > 3 && kb[0] == b'M' && kb[1].is_ascii_digit() && kb[2] == b'.' {
            let mi = (kb[1] - b'0') as usize;
            if mi < 3 {
                self.modes[mi].apply(&k[3..], v);
            }
            return;
        }
        if let Some(rest) = k.strip_prefix("Game.") {
            let g = rest.trim().to_lowercase();
            let t = v.trim();
            if !g.is_empty() && !t.is_empty() {
                self.game_settings.insert(g, cut(t, 80));
            }
            return;
        }
        if let Some(rest) = k.strip_prefix("Hotkey.") {
            if let Some(hi) = HOTKEY_KEYS.iter().position(|x| *x == rest) {
                self.hotkey_text[hi] = Some(v.trim().to_string());
            }
            return;
        }
        // un-prefixed keys apply to every mode (handy for hand edits and --set)
        if matches!(k, "Fan" | "Fan1" | "Fan2" | "TdpOffset" | "Gpu" | "GpuAuto" | "Curve") {
            for m in self.modes.iter_mut() {
                m.apply(k, v);
            }
            return;
        }
        let n = try_int(v);
        let bl = try_bool(v);
        let plain = v.trim().parse::<i32>().ok(); // int.TryParse without the hex form
        match k {
            "Ver" => {
                if let Some(n) = n {
                    self.ver = n;
                }
            }
            "ModeIndex" => {
                if let Some(n) = n {
                    self.mode_index = n.clamp(0, 2);
                }
            }
            "EcoCool" => {
                if let Some(x) = bl {
                    self.eco_cool = x;
                }
            }
            "Key" => {
                if let Some(n) = n {
                    self.key = KeyAction::from_int(n);
                }
            }
            "KeyId" => {
                if let Some(n) = n {
                    self.key_id = n as u32;
                }
            }
            "KeyData" => {
                if let Some(n) = n {
                    self.key_data = n as u32;
                }
            }
            "SuppressOgh" => {
                if let Some(x) = bl {
                    self.suppress_ogh = x;
                }
            }
            "Hotkeys" => {
                if let Some(x) = bl {
                    self.hotkeys = x;
                }
            }
            "EcoOnBattery" => {
                if let Some(x) = bl {
                    self.eco_on_battery = x;
                }
            }
            "SyncWinPower" => {
                if let Some(x) = bl {
                    self.sync_win_power = x;
                }
            }
            "HeartbeatSec" => {
                if let Some(n) = n {
                    self.heartbeat_sec = n.clamp(10, 110);
                }
            }
            "MaxBackWhenCool" => {
                if let Some(x) = bl {
                    self.max_back_when_cool = x;
                }
            }
            "MaxStopAfterMin" => {
                if let Some(n) = n {
                    self.max_stop_after_min = n.clamp(0, 240);
                }
            }
            "ManualLinked" => {
                if let Some(x) = bl {
                    self.manual_linked = x;
                }
            }
            "UpdateChecked" => {
                if let Ok(l) = v.trim().parse::<i64>() {
                    self.update_checked = l;
                }
            }
            "CheckedFrom" => self.checked_from = v.to_string(),
            "PollMs" => {
                if let Some(pm) = plain {
                    if (500..=5000).contains(&pm) {
                        self.poll_ms = pm;
                    }
                }
            }
            "TookWinLighting" => {
                if let Some(x) = bl {
                    self.took_win_lighting = x;
                }
            }
            "PerKeyReset" => {
                if let Some(x) = bl {
                    self.per_key_reset = x;
                }
            }
            "McuLightChosen" => {
                if let Some(x) = bl {
                    self.mcu_light_chosen = x;
                }
            }
            "McuLayoutMigrated" => {
                if let Some(x) = bl {
                    self.mcu_layout_migrated = x;
                }
            }
            "AutostartExe" => self.autostart_exe = if v.chars().count() > 400 { String::new() } else { v.to_string() },
            "FanBeforeMax" => {
                if let Some(n) = n {
                    self.fan_before_max = n.clamp(0, 3);
                }
            }
            "DeadZone" => {
                if let Some(n) = n {
                    self.dead_zone = if (2830..=3980).contains(&n) { n } else { 0 };
                }
            }
            "LatestVersion" => self.latest_version = cut(v, 24),
            "WinX" => {
                if let Some(n) = n {
                    self.win_x = n;
                }
            }
            "WinY" => {
                if let Some(n) = n {
                    self.win_y = n;
                }
            }
            "StartHidden" => {
                if let Some(x) = bl {
                    self.start_hidden = x;
                }
            }
            "Name" => self.name = cut(v, 24),
            "Light" => {
                if let Some(n) = n {
                    self.light = n.clamp(-1, 2);
                }
            }
            "LightColors" => self.light_colors = v.to_string(),
            "LightLevel" => {
                if let Some(n) = n {
                    self.light_level = n.clamp(0, 100);
                }
            }
            "LightEffect" => {
                if let Some(n) = n {
                    self.light_effect = n.clamp(0, 3);
                }
            }
            "LightSpeed" => {
                if let Some(n) = n {
                    self.light_speed = n.clamp(1, 5);
                }
            }
            "HideLight" => {
                if let Some(x) = bl {
                    self.hide_light = x;
                }
            }
            "WhiteLightSeen" => {
                if let Some(x) = bl {
                    self.white_light_seen = x;
                }
            }
            "RefreshHz" => {
                if let Some(n) = n {
                    self.refresh_hz = n.clamp(0, 500);
                }
            }
            "LowHzOnBattery" => {
                if let Some(x) = bl {
                    self.low_hz_on_battery = x;
                }
            }
            "TrayTemp" => {
                if let Some(x) = bl {
                    self.tray_temp = x;
                }
            }
            "Guard" => {
                if let Some(x) = bl {
                    self.guard = x;
                }
            }
            "GuardCpu" => {
                if let Some(n) = plain {
                    if (70..=105).contains(&n) {
                        self.guard_cpu = n;
                    }
                }
            }
            "GuardChassis" => {
                if let Some(n) = plain {
                    if (40..=80).contains(&n) {
                        self.guard_chassis = n;
                    }
                }
            }
            "GuardLevel" => {
                if let Some(n) = plain {
                    if (0..=255).contains(&n) {
                        self.guard_level = n;
                    }
                }
            }
            "GuardHold" => {
                if let Some(n) = plain {
                    if (0..=900).contains(&n) {
                        self.guard_hold = n;
                    }
                }
            }
            "UpdateOnLaunch" => {
                if let Some(x) = bl {
                    self.update_on_launch = x;
                }
            }
            "KeyCommand" => self.key_command = v.to_string(),
            "DriverUse" => {
                if let Some(x) = bl {
                    self.driver_use = x;
                }
            }
            "DriverInstalledByOhman" => {
                if let Some(x) = bl {
                    self.driver_installed_by_ohman = x;
                }
            }
            "DriverRestartPending" => {
                if let Some(x) = bl {
                    self.driver_restart_pending = x;
                }
            }
            "DriverNudgeDismissed" => self.driver_nudge_dismissed = cut(v, 24),
            "FanCeilingSeen" => {
                if let Some(fc) = plain {
                    if (0..=255).contains(&fc) {
                        self.fan_ceiling_seen = fc;
                    }
                }
            }
            "MaxIgnored" => self.max_ignored = v == "1",
            "FanLevelsRefusedOn" => self.fan_levels_refused_on = cut(v, 8),
            "BenchWarm" => {
                if let Some(n) = n {
                    self.bench_warm = n.clamp(0, 2);
                }
            }
            "BenchMeasure" => {
                if let Some(n) = n {
                    self.bench_measure = n.clamp(0, 2);
                }
            }
            "ShareLayout" => {
                if let Some(n) = n {
                    self.share_layout = n.clamp(0, 2);
                }
            }
            "BenchPill" => {
                if let Some(x) = bl {
                    self.bench_pill = x;
                }
            }
            _ => {}
        }
    }

    /// Remove the settings file. Only the reset uses this: it has just undone everything the file described, and leaving it
    /// would put all of it back the moment anything ran again.
    pub fn delete(&mut self) {
        self.no_persist = true;
        let f = file_path();
        let _ = fs::remove_file(&f);
        // A save killed between the write and the replace leaves the tmp behind, and the reset has just promised that
        // nothing of the app is left.
        let _ = fs::remove_file(tmp_path());
    }

    /// The settings line typed for a game (its exe name), or None.
    pub fn game_line(&self, exe: &str) -> Option<String> {
        let _g = SAVE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        self.game_settings.get(&exe.to_lowercase()).cloned()
    }

    pub fn set_game_line(&mut self, exe: &str, text: &str) {
        let k = exe.to_lowercase();
        let _g = SAVE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        if text.is_empty() {
            self.game_settings.remove(&k);
        } else {
            self.game_settings.insert(k, cut(text, 80));
        }
    }

    pub fn save(&self) {
        if self.no_persist {
            return;
        }
        let _g = SAVE_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = self.write_file() {
            log::write(&format!("save settings: {e}"));
        }
    }

    fn write_file(&self) -> std::io::Result<()> {
        let mut sb = String::new();
        {
            let mut line = |s: String| {
                sb.push_str(&s);
                sb.push_str("\r\n");
            };
            line(format!("# {} settings (edited by the app; safe to hand-edit while it is closed)", meta::APP_NAME));
            line(format!("Ver={FILE_VER}"));
            line(format!("ModeIndex={}", if self.saved_mode_override >= 0 { self.saved_mode_override } else { self.mode_index }));
            line(format!("EcoCool={}", b(self.eco_cool)));
            line("# per-mode profiles: M0 = Eco, M1 = Balanced, M2 = Performance".to_string());
        }
        for i in 0..3 {
            self.modes[i].write(&mut sb, &format!("M{i}."));
        }
        let mut lines: Vec<String> = Vec::new();
        lines.push(format!("Key={}", self.key as i32));
        lines.push(format!("KeyId={}", self.key_id));
        lines.push(format!("KeyData={}", self.key_data));
        lines.push(format!("SuppressOgh={}", b(self.suppress_ogh)));
        lines.push(format!("Hotkeys={}", b(self.hotkeys)));
        lines.push(format!("EcoOnBattery={}", b(self.eco_on_battery)));
        lines.push(format!("SyncWinPower={}", b(self.sync_win_power)));
        lines.push(format!("HeartbeatSec={}", self.heartbeat_sec));
        lines.push(format!("Light={}", self.light));
        lines.push(format!("LightColors={}", self.light_colors));
        lines.push(format!("LightLevel={}", self.light_level));
        lines.push(format!("LightEffect={}", self.light_effect));
        lines.push(format!("LightSpeed={}", self.light_speed));
        if self.hide_light {
            lines.push("HideLight=True".to_string());
        }
        if self.white_light_seen {
            lines.push("WhiteLightSeen=True".to_string());
        }
        lines.push(format!("RefreshHz={}", self.refresh_hz));
        lines.push(format!("LowHzOnBattery={}", b(self.low_hz_on_battery)));
        lines.push(format!("TrayTemp={}", b(self.tray_temp)));
        lines.push(format!("KeyCommand={}", self.key_command));
        for i in 0..HOTKEY_COUNT {
            if let Some(t) = &self.hotkey_text[i] {
                lines.push(format!("Hotkey.{}={}", HOTKEY_KEYS[i], t)); // only what differs from the defaults
            }
        }
        lines.push(format!("Guard={}", b(self.guard)));
        if self.guard_cpu > 0 {
            lines.push(format!("GuardCpu={}", self.guard_cpu));
        }
        if self.guard_chassis > 0 {
            lines.push(format!("GuardChassis={}", self.guard_chassis));
        }
        if self.guard_level > 0 {
            lines.push(format!("GuardLevel={}", self.guard_level));
        }
        if self.guard_hold > 0 {
            lines.push(format!("GuardHold={}", self.guard_hold));
        }
        lines.push(format!("UpdateOnLaunch={}", b(self.update_on_launch)));
        lines.push(format!("DriverUse={}", b(self.driver_use)));
        lines.push(format!("DriverInstalledByOhman={}", b(self.driver_installed_by_ohman)));
        lines.push(format!("DriverRestartPending={}", b(self.driver_restart_pending)));
        lines.push(format!("DriverNudgeDismissed={}", self.driver_nudge_dismissed));
        lines.push(format!("FanCeilingSeen={}", self.fan_ceiling_seen));
        if self.max_ignored {
            lines.push("MaxIgnored=1".to_string());
        }
        if !self.fan_levels_refused_on.is_empty() {
            lines.push(format!("FanLevelsRefusedOn={}", self.fan_levels_refused_on));
        }
        lines.push(format!("MaxBackWhenCool={}", b(self.max_back_when_cool)));
        lines.push(format!("MaxStopAfterMin={}", self.max_stop_after_min));
        lines.push(format!("ManualLinked={}", b(self.manual_linked)));
        lines.push(format!("UpdateChecked={}", self.update_checked));
        lines.push(format!("LatestVersion={}", self.latest_version));
        lines.push(format!("CheckedFrom={}", self.checked_from));
        lines.push(format!("PollMs={}", self.poll_ms));
        lines.push(format!("TookWinLighting={}", b(self.took_win_lighting)));
        lines.push(format!("PerKeyReset={}", b(self.per_key_reset)));
        lines.push(format!("McuLightChosen={}", b(self.mcu_light_chosen)));
        if self.mcu_layout_migrated {
            lines.push("McuLayoutMigrated=True".to_string());
        }
        if !self.autostart_exe.is_empty() {
            lines.push(format!("AutostartExe={}", self.autostart_exe));
        }
        lines.push(format!("FanBeforeMax={}", self.fan_before_max));
        if self.dead_zone != 0 {
            lines.push(format!("DeadZone={}", self.dead_zone));
        }
        lines.push(format!("WinX={}", self.win_x));
        lines.push(format!("WinY={}", self.win_y));
        lines.push(format!("StartHidden={}", b(self.start_hidden)));
        lines.push(format!("BenchWarm={}", self.bench_warm));
        lines.push(format!("BenchMeasure={}", self.bench_measure));
        lines.push(format!("ShareLayout={}", self.share_layout));
        lines.push(format!("BenchPill={}", b(self.bench_pill)));
        // BTreeMap iterates in ordinal (byte) order, like the C# sort
        for (g, text) in &self.game_settings {
            if !g.contains('=') {
                // a key with '=' would read back as another
                lines.push(format!("Game.{}={}", g, text.replace(['\r', '\n'], " ")));
            }
        }
        lines.push("# Name=   (optional: a different display name for the window and tray; no rebuild needed)".to_string());
        if !self.name.is_empty() {
            lines.push(format!("Name={}", self.name));
        }
        for l in lines {
            sb.push_str(&l);
            sb.push_str("\r\n");
        }
        // Write beside the file and replace it in one step: a kill or a crash mid-save must not leave a truncated file for
        // load to take half of (a cut-off curve line is dropped and the curve quietly reseeds). A filesystem without an
        // atomic replace gets the plain in-place write back. No tmp stays beside the exe, whatever went wrong.
        let file = file_path();
        let tmp = tmp_path();
        fs::write(&tmp, sb.as_bytes())?;
        let swapped = fs::rename(&tmp, &file).is_ok();
        if !swapped {
            let r = fs::write(&file, sb.as_bytes());
            let _ = fs::remove_file(&tmp);
            r?;
        }
        Ok(())
    }
}
