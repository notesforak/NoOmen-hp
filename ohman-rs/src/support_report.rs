// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Support.Report (Support.cs 346-end). NOT a module of its own: lib.rs `include!`s this file after support.rs, so it shares
// that file's imports and private helpers (ln, tf, probe, cimv2, snap, scrub, trim1, hex_bytes, read_shared, strip, ogh_log_dir,
// ogh_logs, mi_of, date_of, driver_section). Item 10 may merge the files.
//
// PORT-NOTE: ACPI thermal zones come from the WMI formatted-performance class (same query as sensors.rs), so the zone is read once,
// not primed twice like PerformanceCounter.
// PORT-NOTE: C# sorted the payload counts with an unstable List.Sort; ties are ordered by text here so the report is repeatable.

use std::os::windows::process::CommandExt;

#[link(name = "advapi32")]
unsafe extern "system" {
    #[link_name = "RegOpenKeyExW"]
    fn RegOpenKeyExSup(key: isize, sub: *const u16, options: u32, sam: u32, out: *mut isize) -> i32;
    #[link_name = "RegQueryValueExW"]
    fn RegQueryValueExSup(key: isize, name: *const u16, reserved: *mut u32, kind: *mut u32, data: *mut u8, len: *mut u32) -> i32;
    #[link_name = "RegCloseKey"]
    fn RegCloseKeySup(key: isize) -> i32;
}

fn wide_sup(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Err = no such key, Ok(None) = key but no such value, Ok(Some((type, bytes))).
fn hkcu_raw(subkey: &str, name: &str) -> Result<Option<(u32, Vec<u8>)>, ()> {
    let k = wide_sup(subkey);
    let n = wide_sup(name);
    let mut hk: isize = 0;
    unsafe {
        if RegOpenKeyExSup(0x8000_0001u32 as i32 as isize, k.as_ptr(), 0, 0x20019, &mut hk) != 0 {
            return Err(());
        }
        let mut kind = 0u32;
        let mut len = 0u32;
        let mut out = None;
        if RegQueryValueExSup(hk, n.as_ptr(), std::ptr::null_mut(), &mut kind, std::ptr::null_mut(), &mut len) == 0 {
            let mut buf = vec![0u8; len as usize + 2];
            let mut cap = buf.len() as u32;
            if RegQueryValueExSup(hk, n.as_ptr(), std::ptr::null_mut(), &mut kind, buf.as_mut_ptr(), &mut cap) == 0 {
                buf.truncate(cap as usize);
                out = Some((kind, buf));
            }
        }
        RegCloseKeySup(hk);
        Ok(out)
    }
}

fn reg_text(kind: u32, b: &[u8]) -> String {
    match kind {
        1 | 2 => {
            let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let end = u.iter().position(|c| *c == 0).unwrap_or(u.len());
            String::from_utf16_lossy(&u[..end])
        }
        4 if b.len() >= 4 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]).to_string(),
        _ => hex_bytes(b, 32),
    }
}

const LOG_NEEDLES: &[&str] = &[
    "platform:", "generic profile", "BIOS ok", "self-test", "read-only", "no fan table", "system data", "thermal zone", "keyboard lighting",
    "FAIL ", "driver:", "fan route", "EC ", "EC:", "giving up", "lighting:", "lamparray", "max fan:", "fan ceiling", "refresh rate",
    // why a per-key board ended up with nothing to drive, a shortcut another program owns, which number stands in for the CPU
    "mcu keyboard", "per-key board", "hotkey ", "cpu temperature:",
    // the guard's release next to its engage, the firmware hold, the GPU power probe, the exit hand-off, each start
    "fans held by the firmware", "fans back with the curve", "GPU power query", "no GPU power control", "parked fans", "fans handed", "---- ", "works again after",
];

fn log_keeps(line: &str) -> bool {
    // "thermal guard" was matched ignoring case in C#, hence the lower-cased check below
    for n in LOG_NEEDLES.iter() {
        if line.contains(n) {
            return true;
        }
    }
    line.to_ascii_lowercase().contains("thermal guard")
}

/// C# `Support.Report(Engine)`: everything needed to add or fix a laptop, in one paste.
pub fn report(e: &Engine) -> String {
    let mut sb = String::new();
    let demo = e.hw.is_demo();
    ln(&mut sb, &format!("NoOmen support report  {}", stamp()));
    ln(&mut sb, &format!("NoOmen {}{}", meta::VERSION, if demo { "  (SIMULATED HARDWARE - not a real reading)" } else { "" }));
    ln(&mut sb, "----------------------------------------");
    let s = snap(e);

    // ---- the machine
    match cimv2("SELECT Model, SystemSKUNumber, SystemFamily FROM Win32_ComputerSystem") {
        Ok(rows) => {
            let (mut model, mut sku, mut family) = (String::new(), String::new(), String::new());
            for o in rows {
                model = o.string("Model").unwrap_or_default();
                sku = o.string("SystemSKUNumber").unwrap_or_default();
                family = o.string("SystemFamily").unwrap_or_default();
            }
            ln(&mut sb, &format!("Model:     {model}   (family {family}, SKU {sku})"));
        }
        Err(x) => ln(&mut sb, &format!("Model:     unavailable ({})", scrub(&x))),
    }
    ln(&mut sb, &format!("Board:     {}", s.board));
    if let Ok(rows) = cimv2("SELECT SMBIOSBIOSVersion, ReleaseDate FROM Win32_BIOS") {
        for o in rows {
            let rd = o.string("ReleaseDate").unwrap_or_default();
            ln(&mut sb, &format!("BIOS:      {}  {}", o.string("SMBIOSBIOSVersion").unwrap_or_default(), rd.get(..8).unwrap_or(&rd)));
        }
    }
    if let Ok(rows) = cimv2("SELECT Name FROM Win32_Processor") {
        for o in rows {
            ln(&mut sb, &format!("CPU:       {}", o.string("Name").unwrap_or_default()));
        }
        if let Ok(g) = cimv2("SELECT Name FROM Win32_VideoController") {
            let names: Vec<String> = g.iter().map(|o| o.string("Name").unwrap_or_default()).collect();
            ln(&mut sb, &format!("GPU:       {}", names.join(" / ")));
        }
        if let Ok(w) = cimv2("SELECT Caption, Version FROM Win32_OperatingSystem") {
            for o in w {
                ln(&mut sb, &format!("Windows:   {} {}", o.string("Caption").unwrap_or_default(), o.string("Version").unwrap_or_default()));
            }
        }
    }
    ln(&mut sb, &format!("Elevated:  {}", tf(!demo)));
    ln(&mut sb, "");

    // ---- what Ohman decided, and why
    ln(&mut sb, "NoOmen's decision");
    let what = if s.supported { format!("{}{}", s.pname, if s.generic { "  [generic, built from the firmware]" } else { "  [verified entry]" }) } else { "UNSUPPORTED - read-only, nothing is written".to_string() };
    ln(&mut sb, &format!("  profile:  {what}"));
    ln(&mut sb, &format!("  notes:    {}", s.notes));
    ln(&mut sb, &format!("  bios ok:  {}{}", tf(s.bios_ok), if s.last_error.is_empty() { String::new() } else { format!("   last error: {}", scrub(&s.last_error)) }));
    if s.supported {
        ln(
            &mut sb,
            &format!(
                "  modes:    eco 0x{:02X} balanced 0x{:02X} performance 0x{:02X} cool 0x{:02X}   (v{}){}",
                s.mode_eco,
                s.mode_balanced,
                s.mode_performance,
                s.mode_cool,
                s.thermal_policy,
                if s.mode_eco == s.mode_balanced { "   <- eco and balanced are the same byte on this firmware" } else { "" }
            ),
        );
    }
    let light_text = match &s.light {
        None => match &s.light_hidden {
            Some(h) => format!("hidden in Settings by the owner ({h})"),
            None => "none detected".to_string(),
        },
        Some(l) => format!("{}{}", l.describe(), if l.inert() { "  (firmware answers but drives nothing; per-key board)" } else { "" }),
    };
    ln(&mut sb, &format!("  lighting: {light_text}"));
    ln(&mut sb, &format!("  fans:     {}   graphics: {}", s.fan_count, s.gpu_mode));
    ln(&mut sb, "");

    // ---- the firmware, asked directly
    ln(&mut sb, "BIOS queries (read-only; NO means the firmware refused, which is itself useful)");
    let mut sys: Option<Vec<u8>> = None;
    let mut fan_table: Option<Vec<u8>> = None;
    if !demo {
        let z4 = [0u8; 4];
        let d = crate::bios::CMD_DEFAULT;
        sys = probe(&mut sb, e, "0x28 system data", d, 0x28, &z4, 128, 24);
        probe(&mut sb, e, "0x2D fan levels", d, 0x2D, &z4, 128, 24);
        fan_table = probe(&mut sb, e, "0x2F fan table", d, 0x2F, &z4, 128, 24);
        probe(&mut sb, e, "0x2C fan types", d, 0x2C, &z4, 128, 24);
        // 0x23 takes a sensor index: 0 IR, 1 Ambient, 2 PCH, 3 VR. Ohman drives the curve from 1; on a board whose ACPI zone reports
        // a constant that is the only moving number we have, so collect all four and find out which do move.
        probe(&mut sb, e, "0x23 temp 0 (IR)", d, 0x23, &[0, 0, 0, 0], 4, 24);
        probe(&mut sb, e, "0x23 temp 1 (ambient)", d, 0x23, &[1, 0, 0, 0], 4, 24);
        probe(&mut sb, e, "0x23 temp 2 (PCH)", d, 0x23, &[2, 0, 0, 0], 4, 24);
        probe(&mut sb, e, "0x23 temp 3 (VR)", d, 0x23, &[3, 0, 0, 0], 4, 24);
        probe(&mut sb, e, "0x21 gpu power", d, 0x21, &z4, 4, 24);
        probe(&mut sb, e, "0x26 max fan", d, 0x26, &z4, 4, 24);
        probe(&mut sb, e, "0x2B keyboard type", d, 0x2B, &z4, 4, 24);
        // The legacy mailbox, not the default one: graphics mode is command 1 (read) with type 0x52, the way Bios.GetGpuMode asks.
        probe(&mut sb, e, "0x52 graphics mode", crate::bios::CMD_BIOS_READ, 0x52, &z4, 4, 24);
        // 0x10 is deliberately not here: that query is the firmware's user-defined-fan trigger, not a read.
        probe(&mut sb, e, "0x20009/01 support", lighting::CMD, 0x01, &z4, 128, 24);
        probe(&mut sb, e, "0x20009/02 colours", lighting::CMD, 0x02, &[0], 128, 40); // the zone colours start at byte 25
        probe(&mut sb, e, "0x20009/04 backlight", lighting::CMD, 0x04, &[0], 128, 24);
    } else {
        ln(&mut sb, "  (simulated hardware: nothing was asked)");
    }
    ln(&mut sb, "");

    // ---- the same bytes, read out loud
    ln(&mut sb, "Decoded");
    match &sys {
        Some(d) if d.len() >= 9 && d.iter().all(|b| *b == 0) => {
            ln(&mut sb, "  all zeros: not an answer, so the thermal-policy version is unknown (not v0)");
        }
        Some(d) if d.len() >= 9 => {
            ln(&mut sb, &format!("  thermal policy:   v{}   <- picks the mode bytes (v0 = 00/01/02, v1 = 30/31/50)", d[3]));
            ln(&mut sb, &format!("  software fan:     {}", if d[4] & 1 != 0 { "yes" } else { "no" }));
            ln(&mut sb, &format!("  PL4 default:      {} W", d[5]));
            ln(&mut sb, &format!("  base concurrent:  {} W   <- where the power gain slider starts", d[8]));
            let mut gm: Vec<&str> = Vec::new();
            if d[7] & 1 != 0 {
                gm.push("iGPU only");
            }
            if d[7] & 2 != 0 {
                gm.push("Hybrid");
            }
            if d[7] & 4 != 0 {
                gm.push("Discrete");
            }
            if d[7] & 8 != 0 {
                gm.push("Advanced Optimus");
            }
            ln(&mut sb, &format!("  graphics modes:   0x{:02X}  {}", d[7], if gm.is_empty() { "none offered".to_string() } else { gm.join(", ") }));
            if let Some(ft) = &fan_table {
                if ft.len() >= 2 {
                    let rows = (ft[1] as usize).min(40);
                    let mut top = 0u8;
                    for i in 0..rows {
                        let o = 2 + 3 * i;
                        if o + 1 < ft.len() {
                            top = top.max(ft[o].max(ft[o + 1]));
                        }
                    }
                    ln(&mut sb, &format!("  fan table:        {} fans, {} curve rows, top level {} (about {} rpm)", ft[0], ft[1], top, top as i32 * 100));
                }
            }
        }
        _ if !demo => {
            ln(&mut sb, "  system data was refused. The thermal-policy version is what decides the mode bytes, so");
            ln(&mut sb, "  without it this board cannot be driven from the firmware alone and needs a contributed");
            ln(&mut sb, "  readback. An OMEN Gaming Hub log is the best source; see docs/laptops.md.");
        }
        _ => {}
    }
    ln(&mut sb, "");

    // ---- which sensor the temperature comes from
    ln(&mut sb, "ACPI thermal zones (NoOmen uses the hottest valid one)");
    match cimv2("SELECT Name, Temperature FROM Win32_PerfFormattedData_Counters_ThermalZoneInformation") {
        Ok(rows) => {
            let mut zones: Vec<(String, Option<f64>)> =
                rows.iter().map(|o| (o.string("Name").unwrap_or_default(), o.string("Temperature").and_then(|v| v.trim().parse::<f64>().ok()))).collect();
            zones.sort_by(|a, b| a.0.cmp(&b.0));
            if zones.is_empty() {
                ln(&mut sb, "  (none exposed by this machine)");
            }
            for (n, k) in zones {
                match k {
                    Some(k) => {
                        let usable = (283.0..=398.0).contains(&k);
                        ln(&mut sb, &format!("  {:<30}{:>7} C{}", scrub(&n), trim1(k - 273.15), if usable { "" } else { "   (outside 10-125 C, ignored)" }));
                    }
                    None => ln(&mut sb, &format!("  {:<30} unreadable", scrub(&n))),
                }
            }
            ln(&mut sb, "  If this never moves while the machine is busy, it is not the CPU. Say so in the report.");
        }
        Err(x) => ln(&mut sb, &format!("  unavailable ({})", scrub(&x))),
    }
    ln(&mut sb, "");

    // ---- the driver, if there is one, and what it reads
    driver_section(&mut sb, e);
    ln(&mut sb, "");

    // ---- what HP's own app concluded about this machine
    ln(&mut sb, "OMEN Gaming Hub's own answers (from its log, if it has ever run)");
    match ogh_log_dir() {
        None => ln(&mut sb, "  (OMEN Gaming Hub has never run here)"),
        Some(dir) => {
            let keys = [
                "IsCtgpModeSupport", "IsIccMaxSupport", "IsSurfaceTempSupport", "ChangeTppToDynamicBoost", "GetUnleashedModePowerLimit4", "GetUnleashedModeTppOffset",
                "IsEnableTgpPpab", "SetPL1DefaultValue", "TppMinValue", "TppMaxValue", "IsExtremeModeSupport", "IsUnleashedModeSupport",
            ];
            // PL1 differs per mode, and the first line alone said nothing about which: collect each distinct value.
            let mut pl1: Vec<String> = Vec::new();
            let mut found: HashMap<&str, String> = HashMap::new();
            for (n, (path, when)) in ogh_logs(&dir).into_iter().enumerate() {
                if n + 1 > 4 {
                    break;
                }
                for line in read_shared(&path) {
                    for k in keys.iter() {
                        if line.contains(k) {
                            if *k == "SetPL1DefaultValue" {
                                let v = scrub(&strip(&line));
                                if pl1.len() < 8 && !pl1.contains(&v) {
                                    pl1.push(v);
                                }
                            }
                            if !found.contains_key(k) {
                                found.insert(*k, format!("{:<64}  ({})", scrub(&strip(&line)), date_of(when)));
                            }
                        }
                    }
                }
            }
            if found.is_empty() {
                ln(&mut sb, "  (no capability lines in the most recent logs)");
            } else {
                ln(&mut sb, "  (the date is the log each line came from - OGH may not have run recently)");
            }
            for k in keys.iter() {
                if *k != "SetPL1DefaultValue" {
                    if let Some(v) = found.get(k) {
                        ln(&mut sb, &format!("  {v}"));
                    }
                }
            }
            for v in &pl1 {
                ln(&mut sb, &format!("  {v}"));
            }
        }
    }
    ln(&mut sb, "");

    // ---- OGH's cached copy of system data. This is the one that matters when the firmware refuses 0x28: HP's own app stores the same
    //      bytes, and byte 3 is the thermal-policy version, the single thing standing between an undrivable board and a working one.
    ln(&mut sb, "OMEN Gaming Hub's cached system data (works even when 0x28 is refused)");
    let ogh_key = r"Software\HP\OMEN Ally\Settings";
    match hkcu_raw(ogh_key, "SystemDesignData") {
        Err(()) => ln(&mut sb, "  (no OGH settings key)"),
        Ok(None) => ln(&mut sb, "  (key present, no SystemDesignData)"),
        Ok(Some((_, raw))) => {
            ln(&mut sb, &format!("  SystemDesignData = {}", hex_bytes(&raw, 12)));
            if raw.len() > 8 {
                ln(&mut sb, &format!("  -> thermal policy v{}, PL4 {} W, base concurrent {} W", raw[3], raw[5], raw[8]));
            }
            for n in ["LoadedJsonSku", "LastLoadedJsonSku"] {
                if let Ok(Some((kind, b))) = hkcu_raw(ogh_key, n) {
                    ln(&mut sb, &format!("  {n} = {}", scrub(&reg_text(kind, &b))));
                }
            }
        }
    }
    ln(&mut sb, "");

    // ---- the payloads OGH itself sends, which is ground truth for any byte we are unsure of
    ln(&mut sb, "Payloads OMEN Gaming Hub sent (its own writes; ground truth for a byte we guessed)");
    match ogh_log_dir() {
        None => ln(&mut sb, "  (OMEN Gaming Hub has never run here)"),
        Some(dir) => {
            let mut counts: HashMap<String, i32> = HashMap::new();
            let files = ogh_logs(&dir);
            for (n, (path, _)) in files.iter().enumerate() {
                if n + 1 > 4 {
                    break;
                }
                for line in read_shared(path) {
                    let Some(at) = line.find("inputData=") else { continue };
                    let v = line[at + 10..].trim().trim_end_matches(',').to_string();
                    if v.is_empty() || v.len() > 40 || !v.contains(',') || v == "0,0,0,0" || v == "is null" {
                        continue; // single values are not payloads
                    }
                    *counts.entry(v).or_insert(0) += 1;
                }
            }
            if counts.is_empty() {
                ln(&mut sb, "  (none in the most recent logs)");
            } else if let Some((_, newest)) = files.first() {
                let days = SystemTime::now().duration_since(*newest).map(|d| d.as_secs() / 86400).unwrap_or(0);
                ln(&mut sb, &format!("  from logs last written {}{}", date_of(*newest), if days >= 14 { format!("  -- {days} days ago, so these are stale") } else { String::new() }));
            }
            let mut ordered: Vec<(&String, &i32)> = counts.iter().collect();
            ordered.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            for (key, n) in ordered.into_iter().take(12) {
                ln(&mut sb, &format!("  {key:<24} x{n}"));
            }
        }
    }
    ln(&mut sb, "");

    // ---- the GPU's own limits, for any report about wattage
    ln(&mut sb, "NVIDIA power limits (name, limit, default, min, max, enforced now, drawing now, pstate)");
    // power.limit is [N/A] on every laptop so far; enforced.power.limit is the cap the GPU is held to right now, the number a
    // "less wattage than Hub" report turns on (#91)
    let smi = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=name,power.limit,power.default_limit,power.min_limit,power.max_limit,enforced.power.limit,power.draw,pstate", "--format=csv,noheader"])
        .creation_flags(0x0800_0000)
        .output();
    match smi {
        Err(_) => ln(&mut sb, "  (nvidia-smi not present; AMD or iGPU only)"),
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            if text.trim().is_empty() {
                ln(&mut sb, "  (no output; AMD or iGPU only)");
            }
            for line in text.split('\n') {
                if !line.trim().is_empty() {
                    ln(&mut sb, &format!("  {}", scrub(line.trim())));
                }
            }
        }
    }
    ln(&mut sb, "");

    // ---- the panel's refresh rates, for a report that a rate will not stick (#81)
    ln(&mut sb, "Display");
    let join = |v: Vec<i32>| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ");
    ln(&mut sb, &format!("  now:      {} Hz   offered: {}   buttons: {}", display::current_hz(), join(display::rates()), join(display::choices())));
    {
        let (rhz, low) = {
            let g = e.sg();
            (g.refresh_hz, g.low_hz_on_battery)
        };
        ln(&mut sb, &format!("  settings: RefreshHz={rhz}  LowHzOnBattery={}  on battery: {}", tf(low), tf(e.on_battery.load(Ordering::Relaxed))));
    }
    ln(&mut sb, "");

    // ---- and what Ohman itself logged getting here
    ln(&mut sb, "NoOmen log (the decisions, not the whole file)");
    match std::fs::read(log::path()) {
        Err(x) => ln(&mut sb, &format!("  unavailable ({})", scrub(&x.to_string()))),
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).to_string();
            let keep: Vec<&str> = text.lines().filter(|l| log_keeps(l)).collect();
            let from = keep.len().saturating_sub(60); // a start writes about ten of these; keep several sessions
            for l in &keep[from..] {
                ln(&mut sb, &format!("  {}", scrub(l)));
            }
            if keep.is_empty() {
                ln(&mut sb, "  (nothing notable yet)");
            }
        }
    }
    ln(&mut sb, "");

    // ---- the keyboard's own HID interface, which is what matters on a per-key board
    ln(&mut sb, "HID lighting interface");
    let arrays = hid::LampArray::all();
    if arrays.is_empty() {
        ln(&mut sb, "  no HID Lighting And Illumination collection (usage page 0x59) on this machine");
    }
    for a in arrays {
        let mi = mi_of(&a.path).map(|m| format!("&MI_{m}")).unwrap_or_default();
        ln(&mut sb, &format!("  VID_{:04X}&PID_{:04X}{}{}{}", a.vendor_id, a.product_id, mi, if a.is_internal() { "  internal  " } else { "  external  " }, scrub(&a.describe())));
    }
    // A per-key keyboard with no LampArray is reached through a vendor collection (usage page FFxx) on the keyboard maker's own USB
    // id; Primax 0461:4E9A/4E9B mi_02 is the one Ohman speaks. List those so a board like that shows which chip it has without a
    // second script. Read from the device list only, nothing sent.
    let mut vendor = 0;
    for h in hid::enumerate() {
        if h.usage_page < 0xFF00 || !matches!(h.vendor_id, 0x0461 | 0x0D62 | 0x04F2 | 0x048D) {
            continue;
        }
        let mi = mi_of(&h.path).map(|m| format!("  MI_{m}")).unwrap_or_default();
        ln(&mut sb, &format!("  vendor {h}{mi}"));
        vendor += 1;
    }
    if vendor == 0 {
        ln(&mut sb, "  no vendor collection from a known keyboard maker (Primax, Darfon, Chicony, ITE)");
    }
    ln(&mut sb, "");

    // ---- and the running state, which is what Diagnostics already said well
    ln(&mut sb, "Current state");
    for line in diagnostics(e).split('\n') {
        let l = line.trim_end();
        if !l.is_empty() {
            ln(&mut sb, &format!("  {}", scrub(l)));
        }
    }
    sb
}
