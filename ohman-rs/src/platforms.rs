// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Platform.cs `class Platforms` (the lookup half; the profile types are in platform.rs).

use crate::bios::ABSOLUTE_FLOOR;
use crate::ec::EcMap;
use crate::hardware::SystemInfo;
use crate::platform::{CpuLimitRoute, DriverFor, FanCurve, PlatformProfile, families};
use crate::wmi::Namespace;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI32, Ordering};

static BOARD_OVERRIDE: Mutex<String> = Mutex::new(String::new());
static DESKTOP: AtomicI32 = AtomicI32::new(-1);

/// `--board`: test aid.
pub fn set_board_override(board: &str) {
    *BOARD_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner()) = board.to_string();
}

fn cimv2_first_string(wql: &str, property: &str) -> String {
    Namespace::connect(r"root\cimv2")
        .ok()
        .and_then(|ns| ns.query(wql).ok())
        .and_then(|rows| rows.into_iter().next())
        .and_then(|row| row.string(property))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// DMI baseboard product id, e.g. "8C58". Empty when unavailable.
pub fn read_board() -> String {
    {
        let o = BOARD_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
        if !o.is_empty() {
            return o.clone();
        }
    }
    cimv2_first_string("SELECT Product FROM Win32_BaseBoard", "Product")
}

pub fn read_model() -> String {
    cimv2_first_string("SELECT Model FROM Win32_ComputerSystem", "Model")
}

/// (board, model), both empty when unknown.
pub fn board_and_model() -> (String, String) {
    (read_board(), read_model())
}

// SMBIOS chassis types: desktop, tower, mini PC, all in one...
const DESKTOP_CHASSIS: [i64; 11] = [3, 4, 5, 6, 7, 13, 15, 16, 24, 35, 36];

/// SMBIOS says desktop, tower, mini PC or all-in-one, or HP's own model name says "Desktop"
/// ("Victus by HP 15L Gaming Desktop TG02-0xxx"). HP laptops report 9 or 10.
pub fn is_desktop() -> bool {
    let cached = DESKTOP.load(Ordering::Relaxed);
    if cached >= 0 {
        return cached == 1;
    }
    let mut d = read_model().to_lowercase().contains("desktop");
    if let Ok(ns) = Namespace::connect(r"root\cimv2") {
        if let Ok(rows) = ns.query("SELECT ChassisTypes FROM Win32_SystemEnclosure") {
            for row in rows {
                if let Some(types) = row.int_array("ChassisTypes") {
                    if types.iter().any(|c| DESKTOP_CHASSIS.contains(c)) {
                        d = true;
                    }
                }
            }
        }
    }
    DESKTOP.store(if d { 1 } else { 0 }, Ordering::Relaxed);
    d
}

/// Boards an owner has run and reported working. The profile stays the one built from the firmware's own answers; this
/// only records that a human confirmed it, which marks it Verified. Verified only ever widens the thermal guard: it lets
/// the chassis sensor arm a trigger before the sensor has read cool once, and makes release stricter, so an unexpected
/// sensor scale costs a noisy fan, never less cooling.
const OWNER_REPORTED: &[&str] = &[
    "8748", "8EEC", "8DCF", "88D2", "88EE", "8BAB", "8A26",
    "8BCD", "8BAD", "8787", "8E10", "8BBE", "8A4C", "8BB3", "8BCA", "8BD5", "8BC2", "8E35", "8C76", "8A25", "8D87", "8E5C", "8C9C", "8D2F", "8912", "8BB1", "8BA9", "8DD0", "8A3F", "8C99", "8600", "8DD2",
    "8DCD", "8E41", "8A17", "88D1", "88EB", "8603", "8BD4", "88FE",
];

pub fn reported(board: &str) -> bool {
    families::is_in(OWNER_REPORTED, board)
}

/// A verified laptop is one entry here. Everything a profile does not say has a default on PlatformProfile, and anything
/// the firmware can answer for itself (zone count, graphics modes, base TDP) is read at run time.
pub fn known() -> Vec<PlatformProfile> {
    vec![PlatformProfile {
        name: "HP OMEN Transcend 14 (2024, 14-fb0xxx)".to_string(),
        boards: vec!["8C58".to_string()],
        thermal_policy: 1,
        mode_eco: 0x30,
        mode_balanced: 0x30,
        mode_performance: 0x31,
        mode_cool: 0x50,
        tdp_base: 30,
        tdp_gain_max: 15,
        gpu_base: [0, 0, 1, 75],
        gpu_boost: [0, 1, 1, 87],
        gpu_max: [1, 1, 1, 87],
        key_event_id: 29,
        key_event_data: 8613,
        rpm_per_level: 100,
        notes: "Core Ultra 9 185H + RTX 4070. Modes, fans, power and GPU verified 2026-09-08 against OMEN Gaming Hub 1101.2608 logs and code; four-zone keyboard lighting verified on the device 2026-09-12.".to_string(),
        ..PlatformProfile::default()
    }]
}

/// Keep a profile's own curve off the 1..17 band, which is a speed no fan holds. 0 is left alone: it is off, which is
/// a thing HP's own tables ask for.
pub fn floor(mut p: PlatformProfile) -> PlatformProfile {
    if p.curve.floor > 0 && p.curve.floor < ABSOLUTE_FLOOR {
        p.curve.floor = ABSOLUTE_FLOOR;
    }
    p
}

pub fn find(board: &str) -> Option<PlatformProfile> {
    for p in known() {
        if p.boards.iter().any(|b| b.eq_ignore_ascii_case(board)) {
            return equip(Some(floor(p)), board);
        }
    }
    None
}

/// Thermal-policy version for boards whose firmware refuses the system-data query. Some older firmware answers 0x1A
/// perfectly well and returns rc 3 for 0x28, which leaves nothing to say whether the mode bytes are the v0 set or the
/// v1 set. Anything in here must come from a readback on the machine itself (an OGH log, or `omenprobe call 1A 4 FF 30
/// 00 00` against `... FF 00 ...`), never from a guess about the model's age.
fn policy_when_firmware_wont_say(_board: &str) -> Option<i32> {
    // ("8574", 0)   // OMEN 15-dc1xxx: 0x28 returns rc 3. Waiting on a readback, see issue tracker.
    None
}

/// The thermal-policy version, from the best source available: the kernel's own force-v0 list, then the firmware's
/// answer, then a readback somebody contributed. -1 when nothing can say.
fn policy_version(board: &str, info: Option<&SystemInfo>) -> i32 {
    if families::is_in(families::OMEN_FORCE_V0, board) {
        return 0; // the kernel decides these without asking either
    }
    if let Some(i) = info {
        if i.valid {
            return i.thermal_policy;
        }
    }
    policy_when_firmware_wont_say(board).unwrap_or(-1)
}

/// A profile for a board without a verified entry. None when the firmware generation is unknown (stay read-only).
pub fn generic(board: &str, info: Option<&SystemInfo>) -> Option<PlatformProfile> {
    // Desktops answer the same mailbox but are not laptops: their fans hang off the motherboard, and the curve, floor and
    // guard thresholds here are a laptop's. Victus 15L 89B5 (#83) answers 0x28 with zeros and refuses every fan and
    // sensor query. Nobody has measured a 15L/25L/30L/40L/45L, so none is driven.
    if is_desktop() {
        return None;
    }
    let have_info = info.is_some_and(|i| i.valid);
    let policy = policy_version(board, info);
    if policy < 0 {
        return None; // no source for the mode bytes: stay read-only
    }
    // "Generic" read to owners as "your laptop is not supported", when it means the opposite: the profile was built from
    // what this firmware itself reported, so the name says which of the two it is.
    let known = reported(board);
    let mut p = PlatformProfile {
        name: format!("OMEN/Victus {} {}", board, if known { "(verified by its owner)" } else { "(from its own firmware)" }),
        boards: vec![board.to_string()],
        verified: known,
        thermal_policy: policy,
        ..PlatformProfile::default()
    };
    p.curve = FanCurve::transcend14();
    p.curve.use_chassis = false; // thresholds measured on one chassis; see FanCurve.use_chassis
    if families::is_in(families::VICTUS, board) {
        p.mode_eco = 0x03;
        p.mode_balanced = 0x00;
        p.mode_performance = 0x01;
        p.mode_cool = 0x03;
        p.notes = "Victus family (hp-wmi victus_thermal_profile_boards)".to_string();
    } else if families::is_in(families::VICTUS_S, board) {
        p.mode_eco = 0x00;
        p.mode_balanced = 0x00;
        p.mode_performance = 0x01;
        p.mode_cool = 0x00;
        p.notes = "Victus S family".to_string();
    }
    // A Victus the kernel has not listed still speaks Victus. 0x03 is HP_VICTUS_THERMAL_PROFILE_QUIET in hp-wmi.c, and
    // OGH sends 255,3,0,0 on a Victus 15 (8DCD) that is in no kernel table. Without this a generic v0 Victus gets Eco
    // 0x00, the same byte as Balanced, so its quiet mode does nothing at all.
    else if policy == 0 && read_model().to_lowercase().contains("victus") {
        p.mode_eco = 0x03;
        p.mode_balanced = 0x00;
        p.mode_performance = 0x01;
        p.mode_cool = 0x03;
        p.notes = "thermal policy v0, Victus quiet byte".to_string();
    } else if policy == 0 {
        p.mode_eco = 0x00;
        p.mode_balanced = 0x00;
        p.mode_performance = 0x01;
        p.mode_cool = 0x02;
        p.notes = "thermal policy v0".to_string();
    } else if policy == 1 {
        // 0x50 (Cool) is documented only for the boards the kernel lists. Anywhere else, leave the quieter-Eco switch
        // writing the ordinary Eco byte rather than one we cannot source.
        let listed = families::is_in(families::OMEN, board);
        if !listed {
            p.mode_cool = p.mode_eco;
        }
        p.notes = format!("thermal policy v1{}", if listed { ", listed in hp-wmi" } else { ", not in hp-wmi: no Cool profile" });
    } else {
        return None;
    }
    if !have_info {
        p.notes.push_str(", from a contributed readback (0x28 unavailable)");
    }
    // Everything below is read from the machine. Without the system-data reply there is nothing to read, so the features
    // it would have described are not offered rather than guessed at.
    p.tdp_base = if have_info { info.map_or(0, |i| i.default_concurrent_tdp) } else { 0 };
    p.has_power_gain = p.tdp_base > 0;
    p.has_gpu_power = false; // the engine probes 0x21 and turns this on when the firmware answers
    equip(Some(p), board)
}

/// The two facts that are about the driver rather than about the firmware, applied to every profile however it was
/// built. (They used to be set only on generic profiles, so a board promoted to Known lost its EC map and its nudge: on
/// 878A, the one board the EC route exists for, being verified would have taken its fan control away.)
fn equip(p: Option<PlatformProfile>, board: &str) -> Option<PlatformProfile> {
    let mut p = p?;
    if p.ec.is_none() && families::ec_candidate(board) {
        p.ec = Some(EcMap::legacy());
    }
    if p.driver_for == DriverFor::NONE {
        if let Some(need) = driver_needs(board) {
            p.driver_for = need;
        }
    }
    if p.cpu_pl1.is_none() {
        if let Some(spec) = cpu_limits(board) {
            p.cpu_pl1 = Some(spec.pl1.to_vec());
            p.cpu_pl2 = spec.pl2;
            p.cpu_limit_via = spec.via;
            if spec.no_concurrent {
                p.has_power_gain = false;
            }
        }
    }
    Some(p)
}

struct CpuLimitSpec {
    via: CpuLimitRoute,
    pl1: [i32; 3],
    pl2: i32,
    no_concurrent: bool,
}

/// Per-mode CPU limits, each from OGH's own log on that board. Never copied to a neighbour.
fn cpu_limits(board: &str) -> Option<CpuLimitSpec> {
    // OMEN 16-xd0 (Ryzen 7 7840HS). OGH: IsTppSupport = False, so it never sends the concurrent byte, and sends
    // 0x29 {PL, PL, FF, FF} with PL 55 in Eco and L2, 60 in L7; three owners' logs agree (#21, #30, #39).
    if board.eq_ignore_ascii_case("8BCD") {
        return Some(CpuLimitSpec { via: CpuLimitRoute::Mailbox, pl1: [55, 55, 60], pl2: 0, no_concurrent: true });
    }
    // OMEN Transcend 14 (2025) is a candidate: OGH sets PL1 45 in L2 and 65 in L7/L8 (PL2 77) by MSR, and unmanaged
    // 0x610 reads 65 / 77, so Balanced runs about 20 W over OGH's. Not enabled: lowering every owner's Balanced is a
    // product decision, and Eco has a single source (PR #62's log).
    None
}

/// Boards whose mailbox is known to refuse a control the EC can do. Each entry is a field report.
fn driver_needs(board: &str) -> Option<DriverFor> {
    if board.eq_ignore_ascii_case("878A") {
        return Some(DriverFor::FAN_LEVELS); // OMEN 15 (2020): 0x2E answers rc 46 on every write, once a minute, forever; mode and max fan work
    }
    if board.eq_ignore_ascii_case("8786") {
        return Some(DriverFor::FAN_LEVELS); // OMEN 15-en0 (2020): the same rc 46 on 0x2E, reported on Discord
    }
    None
}
