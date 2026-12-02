// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Engine.Diagnostics (Engine.cs 2380-2405). NOT a module of its own: lib.rs `include!`s this file (and support_report.rs)
// into the `support` module after support.rs, so it shares that file's imports and private helpers (ln, tf, stamp_seconds,
// clock_ago, trim1, route_text). Item 10 may merge the three files.
//
// PORT-NOTE: C# `Fmt(double)` (a private Engine helper, not re-read here) is taken to print "--" for NaN and the value to one
// decimal otherwise. Item 10: compare with Engine.cs `Fmt`.
// PORT-NOTE: the "last key event" time is not kept by the Rust engine, so it prints id/data only.

fn fmt_t(v: f64) -> String {
    if v.is_nan() { "--".to_string() } else { trim1(v) }
}

/// C# `Engine.Diagnostics()`: the running state, one line per fact. No engine lock is held while the firmware is asked.
pub fn diagnostics(e: &Engine) -> String {
    let mut sb = String::new();
    let demo = e.hw.is_demo();
    ln(&mut sb, &format!("{} diagnostics {}", meta::APP_NAME, stamp_seconds()));
    ln(&mut sb, &format!("hardware: {}", if demo { "DEMO (simulated)" } else { "BIOS via root\\wmi hpqBIntM" }));
    {
        let st = e.lock();
        let what = if st.supported {
            format!(
                "{}{}",
                st.p.name,
                if st.generic {
                    if platforms::reported(&st.board) { " [generic, verified by its owner]" } else { " [generic, unverified]" }
                } else {
                    ""
                }
            )
        } else {
            "UNSUPPORTED (read-only)".to_string()
        };
        ln(&mut sb, &format!("platform: {} board {} -> {}", st.model, st.board, what));
        ln(&mut sb, &format!("bios ok: {}{}", tf(st.bios_ok), if st.last_error.is_empty() { String::new() } else { format!("  last error: {}", st.last_error) }));
        ln(
            &mut sb,
            &format!(
                "fans: {}   system data: {}   policy v{}  swFan={}  PL4={}W  baseTdp={}W",
                st.fan_count,
                st.info.hex(),
                st.info.thermal_policy,
                tf(st.info.sw_fan_control),
                st.info.default_pl4,
                st.info.default_concurrent_tdp
            ),
        );
    }
    match e.hw.get_fan_levels() {
        Ok(f) => ln(&mut sb, &format!("fan levels: {} / {}  (x100 RPM)", f[0], f[1])),
        Err(ex) => ln(&mut sb, &format!("fan levels: {ex}")),
    }
    match e.hw.get_temperature() {
        Ok(t) => ln(&mut sb, &format!("bios temp sensor: {t} C")),
        Err(ex) => ln(&mut sb, &format!("temp: {ex}")),
    }
    match e.hw.get_max_fan() {
        Ok(m) => ln(&mut sb, &format!("max fan: {}", tf(m))),
        Err(ex) => ln(&mut sb, &format!("max fan: {ex}")),
    }
    match e.hw.get_gpu_power() {
        Ok(g) => ln(&mut sb, &format!("gpu power: {g}")),
        Err(ex) => ln(&mut sb, &format!("gpu power: {ex}")),
    }
    let win_control = lighting::WinLighting::has_control(); // registry; read before any lock is taken
    let live = e.lv().clone();
    let (fan, f1, f2, gpu_auto, key, eco_cool, light_mode, light_level, light_colors, ceil_seen, max_ignored, key_id_s, key_data_s) = {
        let s = e.sg();
        (s.cur().fan, s.cur().fan1, s.cur().fan2, s.cur().gpu_auto, s.key, s.eco_cool, s.light, s.light_level, s.light_colors.clone(), s.fan_ceiling_seen, s.max_ignored, s.key_id, s.key_data)
    };
    let on_battery = e.on_battery.load(Ordering::Relaxed);
    let st = e.lock();
    // learned key id wins, else the profile's (Engine.KeyId / KeyData)
    let (kid, kdata) = if key_id_s != 0 { (key_id_s, key_data_s) } else { (st.p.key_event_id, st.p.key_event_data) };
    let mode_byte = e.mode_byte(&st);
    ln(
        &mut sb,
        &format!(
            "settings: mode={} (BIOS 0x{:02X}{}) fan={:?} {}/{} tdp={}W gpu={:?}{} key={}/{}\u{2192}{:?} ecoCool={}",
            crate::engine::MODE_NAMES[e.mode_index() as usize],
            mode_byte,
            if on_battery { ", DC" } else { ", AC" },
            fan,
            f1,
            f2,
            e.current_tdp_st(&st),
            e.effective_gpu(),
            if gpu_auto { "(auto)" } else { "" },
            kid,
            kdata,
            key,
            tf(eco_cool)
        ),
    );
    ln(
        &mut sb,
        &format!(
            "graphics: {} (offered mask 0x{:02X}){}",
            if st.gpu_mode >= 0 && st.gpu_mode < 4 { GPU_MODE_NAMES[st.gpu_mode as usize] } else { "unknown" },
            st.info.gpu_modes,
            if st.gpu_mode_pending >= 0 && st.gpu_mode_pending < 4 { format!(" -> {} after restart", GPU_MODE_NAMES[st.gpu_mode_pending as usize]) } else { String::new() }
        ),
    );
    let light_text = match &st.light {
        None => match &st.light_hidden {
            Some(h) => format!("hidden in Settings ({h})"),
            None => "none".to_string(),
        },
        Some(l) => format!("{} mode={} level={} colours={} windowsControl={}", l.describe(), light_mode, light_level, light_colors, tf(win_control)),
    };
    ln(&mut sb, &format!("lighting: {light_text}"));
    // Which top the fan page divides by and where it came from. Two identical boards showing different ceilings cannot be told
    // apart without this: the profile/table value, then what was measured here.
    ln(
        &mut sb,
        &format!(
            "fan ceiling: {}  (profile/table {}, learned {}, max flag {}, fastest seen {})",
            st.p.curve.ceiling,
            st.pristine_ceiling,
            if ceil_seen > 0 { ceil_seen.to_string() } else { "none".to_string() },
            if max_ignored { "ignored" } else if st.max_proven { "proven" } else { "not tested this run" },
            st.ceiling_high_water
        ),
    );
    ln(
        &mut sb,
        &format!(
            "fan drive: written {}/{}  cpu {} (last single reading {})  gpu {}  ir {}  guard={}  writeFailures={} refusals={}{}  route={}{}{}",
            st.cur_level1,
            st.cur_level2,
            fmt_t(live.cpu_temp),
            fmt_t(live.cpu_temp_now),
            fmt_t(live.gpu_temp),
            fmt_t(live.ir_temp),
            tf(e.guard_active.load(Ordering::SeqCst)),
            st.fan_write_failures,
            st.fan_refusals,
            if st.refused_before { " (refused in an earlier session)" } else { "" },
            route_text(st.route),
            if e.screen_off.load(Ordering::Relaxed) { "  screen off: firmware curve" } else { "" },
            if st.firmware_holding { "  HELD BY FIRMWARE" } else { "" }
        ),
    );
    let ready = st.cpu.is_some() || (st.ec.is_some() && st.ec_verified);
    let driver_text = if ready {
        let ver = if demo { "simulated".to_string() } else { pawnio::installed_version().map(crate::engine::driver::version_text).unwrap_or_default() };
        let cpu = match &st.cpu {
            Some(c) => c.describe(),
            None => "none".to_string(),
        };
        let ec = match &st.ec {
            None => "none".to_string(),
            Some(x) => format!("{}{} \u{b7} {}", if st.ec_verified { x.map_name() } else { "map rejected".to_string() }, if x.resting() { " (resting)" } else { "" }, st.ec_proof),
        };
        format!("PawnIO {ver} \u{b7} cpu {cpu} \u{b7} ec {ec}")
    } else {
        format!("none ({})", st.driver_why)
    };
    ln(&mut sb, &format!("driver: {driver_text}"));
    let hb = match st.last_heartbeat {
        None => "never".to_string(),
        Some(t) => clock_ago(t.elapsed().as_secs()),
    };
    let (ki, kd) = (e.last_event_id.load(Ordering::Relaxed), e.last_event_data.load(Ordering::Relaxed));
    ln(&mut sb, &format!("last heartbeat: {hb}   last key event: {}", if ki == 0 && kd == 0 { "none".to_string() } else { format!("{ki}/{kd}") }));
    sb
}
