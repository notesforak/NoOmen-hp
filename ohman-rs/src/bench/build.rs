// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs `Bench.Build`, `Safe`, `Alternates`, `PerSample`, `Cap` and `Summarise`: what a run's rows and samples are made into.
// Pure functions of their input: no locks, no hardware, so they can be tested with made-up frames.
//
// PORT-NOTE: C# kept the swap chains in a Dictionary and took the first one with the most frames; here they sit in a Vec in first-seen
// order, so a tie is decided the same way every time.

use super::games::MachineInfo;
use super::model::{FrameRow, FrameStats, MODES, quantile};
use super::store::{BenchRun, BenchSample, Civil};
use crate::log;

/// Everything `build` needs, copied out of the bench state under its lock.
pub struct BuildInput {
    pub frames: Vec<FrameRow>,
    /// Measured spans, QPC [start, end).
    pub spans: Vec<[i64; 2]>,
    pub samples: Vec<BenchSample>,
    pub exe: String,
    pub game: String,
    /// Unix seconds, UTC.
    pub started: i64,
    pub warm_sec: f64,
    pub measured_sec: f64,
    pub measure_target: i32,
    pub guard_fired: bool,
    pub mode_index: i32,
    pub mode_name: String,
    pub on_ac: bool,
    pub res_w: i32,
    pub res_h: i32,
    pub hz: i32,
    pub ended: String,
    pub board: String,
    pub model: String,
    pub rpm_per_level: i32,
    pub fan_ceiling: i32,
    pub machine: MachineInfo,
    /// The settings line typed for this game, if any.
    pub game_line: Option<String>,
    pub sim: bool,
}

/// File-name safe form of an exe name: letters, digits, '-' and '_' stay, the rest becomes '_'; "game" when nothing is left.
pub fn safe(s: &str) -> String {
    let o: String = s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if o.is_empty() { "game".to_string() } else { o }
}

/// None when too few frames fell inside the measured time.
pub fn build(i: BuildInput) -> Option<BenchRun> {
    let mut sp = i.spans.clone();
    sp.retain(|s| s[1] > s[0]);
    // only the measured spans, only the swap chain with the most frames (an overlay or a second API's swap chain would otherwise
    // interleave its own frame times), in time order
    let mut in_span: Vec<FrameRow> = Vec::new();
    for r in &i.frames {
        if sp.iter().any(|s| r.qpc >= s[0] && r.qpc < s[1]) {
            in_span.push(*r);
        }
    }
    let mut by_swap: Vec<(u64, i32)> = Vec::new();
    for r in &in_span {
        match by_swap.iter_mut().find(|e| e.0 == r.swap) {
            Some(e) => e.1 += 1,
            None => by_swap.push((r.swap, 1)),
        }
    }
    let (mut main, mut best) = (0u64, -1i32);
    for (k, v) in &by_swap {
        if *v > best {
            best = *v;
            main = *k;
        }
    }
    in_span.sort_by_key(|r| r.qpc);
    let mut kept: Vec<FrameRow> = Vec::new();
    let mut modes = [0i32; 8];
    for r in &in_span {
        if r.swap == main {
            kept.push(*r);
            modes[(r.mode as usize).min(MODES.len() - 1)] += 1;
        }
    }
    if kept.len() < 30 {
        log::write(&format!("benchmark: only {} frames in the measured time; nothing kept", kept.len()));
        return None;
    }
    // Frame generation: the generated frame and the real one are presented back to back and spaced out on the display, so the
    // present-to-present times alternate short and long while the screen sees an even cadence. Lows and stutter from the presents
    // would be artefacts of that, so those runs are measured on when frames reached the screen instead, and say so.
    let mut ft: Vec<f64> = kept.iter().map(|r| r.ms).collect();
    let mut fg = alternates(&ft);
    if fg {
        let disp: Vec<f64> = kept.iter().filter(|r| r.display_ms > 0.0).map(|r| r.display_ms).collect();
        if disp.len() >= 30 && !alternates(&disp) {
            ft = disp;
            log::write("benchmark: present times alternate (frame generation); measured on display times");
        } else {
            fg = false;
        }
    }
    let st = FrameStats::of(&ft);
    let mut run = BenchRun::new();
    run.exe = i.exe.clone();
    run.game = i.game.clone();
    run.started = i.started;
    run.app = crate::meta::VERSION.to_string();
    run.board = i.board.clone();
    run.model = i.model.clone();
    run.cpu = i.machine.cpu.clone();
    run.gpu = i.machine.gpu.clone();
    run.gpu_driver = i.machine.gpu_driver.clone();
    run.mode = i.mode_name.clone();
    run.mode_index = i.mode_index;
    run.on_ac = i.on_ac;
    run.warm_sec = i.warm_sec;
    run.measure_sec = i.measure_target as f64;
    run.measured_sec = i.measured_sec;
    run.ended = i.ended.clone();
    run.frame_gen = fg;
    run.frames = st.n as i32;
    run.ft_sum = st.sum;
    run.avg_fps = st.avg_fps;
    run.low1 = st.low1;
    run.low01 = st.low01;
    run.ft_p50 = st.p50;
    run.ft_p99 = st.p99;
    run.stutter_pct = st.stutter_pct;
    run.guard_fired = i.guard_fired;
    run.samples = i.samples;
    run.has_samples = true;
    run.rpm_per_level = i.rpm_per_level;
    run.fan_ceiling = i.fan_ceiling;
    run.res_w = i.res_w;
    run.res_h = i.res_h;
    run.hz = i.hz;
    let c = Civil::utc(run.started);
    run.id = format!("{:04}{:02}{:02}-{:02}{:02}{:02}-{}", c.year, c.month, c.day, c.hour, c.minute, c.second, safe(&i.exe));
    let mut mi = 0usize;
    for k in 1..modes.len() {
        if modes[k] > modes[mi] {
            mi = k;
        }
    }
    run.present_mode = MODES[mi].to_string();
    if i.sim {
        run.res_w = 2560;
        run.res_h = 1600;
        run.hz = 165;
    }
    if let Some(set) = i.game_line {
        run.settings = set;
    }
    // histogram, 0.1 ms bins
    let mut hist = vec![0i32; 1001];
    for v in &ft {
        hist[((*v * 10.0) as usize).min(1000)] += 1;
    }
    let mut last = 1000usize;
    while last > 0 && hist[last] == 0 {
        last -= 1;
    }
    run.hist = hist[..=last].to_vec();
    run.cap_fps = cap(&kept, run.hz);
    per_sample(&mut run, &kept);
    summarise(&mut run);
    Some(run)
}

/// Short and long frames taking turns: a third or more of neighbouring pairs more than 2.5x apart.
pub fn alternates(ft: &[f64]) -> bool {
    if ft.len() < 200 {
        return false;
    }
    let mut odd = 0usize;
    for k in 1..ft.len() {
        let (a, b) = (ft[k - 1], ft[k]);
        if a.max(b) > 2.5 * a.min(b) {
            odd += 1;
        }
    }
    odd > (ft.len() - 1) / 3
}

/// Each sample's FPS and slowest frame, counted from the kept frames drawn inside its own window, so the chart lines up with the
/// temperatures and watts taken at the same moment, and with the stored average. `kept` is in time order.
fn per_sample(run: &mut BenchRun, kept: &[FrameRow]) {
    let f = super::capture::qpc_freq() as f64;
    for b in run.samples.iter_mut() {
        if b.q1 <= b.q0 {
            b.fps = f64::NAN;
            b.ft_max = f64::NAN;
            continue;
        }
        let lo = kept.partition_point(|r| r.qpc < b.q0);
        let (mut n, mut m) = (0usize, 0.0f64);
        for r in &kept[lo..] {
            if r.qpc >= b.q1 {
                break;
            }
            n += 1;
            if r.ms > m {
                m = r.ms;
            }
        }
        b.fps = n as f64 / ((b.q1 - b.q0) as f64 / f);
        b.ft_max = if n > 0 { m } else { f64::NAN };
    }
}

/// A frame cap or vsync, judged on when frames reached the screen (a vsynced game's presents jitter; its display intervals do not):
/// the median sits on a usual limit, the middle half is tight around it, and almost nothing is faster.
pub fn cap(kept: &[FrameRow], hz: i32) -> i32 {
    let mut d: Vec<f64> = kept.iter().filter(|r| r.display_ms > 0.0).map(|r| r.display_ms).collect();
    if d.len() < 200 {
        d = kept.iter().map(|r| r.ms).collect();
    }
    d.sort_by(|a, b| a.total_cmp(b));
    let med = quantile(&d, 0.5);
    let q1 = quantile(&d, 0.25);
    let q3 = quantile(&d, 0.75);
    if !(med > 0.0) {
        return 0;
    }
    let fps = 1000.0 / med;
    let mut targets: Vec<i32> = vec![30, 40, 45, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 180, 200, 240, 360];
    if hz > 0 && !targets.contains(&hz) {
        targets.push(hz);
    }
    // Under a refresh rate: 3 below it (the usual G-Sync advice, 141 on 144 Hz) and the cap NVIDIA Reflex sets with V-Sync and
    // G-Sync on, hz - hz*hz/3600 (157 on 165 Hz).
    for b0 in [hz, 60, 120, 144, 165, 240] {
        if b0 <= 30 {
            continue;
        }
        let reflex = (b0 as f64 - (b0 * b0) as f64 / 3600.0).round_ties_even() as i32;
        for t in [b0 - 3, reflex] {
            if !targets.contains(&t) {
                targets.push(t);
            }
        }
    }
    let (mut best, mut gap) = (0i32, f64::MAX);
    for t in &targets {
        let g = (fps - *t as f64).abs();
        if g < gap {
            gap = g;
            best = *t;
        }
    }
    if gap > best as f64 * 0.005 {
        return 0;
    }
    if (q3 - q1) > med * 0.03 {
        return 0;
    }
    let faster = 1000.0 / (best as f64 * 1.02);
    let over = d.iter().filter(|v| **v < faster).count();
    if (over as f64) < d.len() as f64 * 0.01 { best } else { 0 }
}

fn avg(r: &BenchRun, g: impl Fn(&BenchSample) -> f64) -> f64 {
    let (mut s, mut n) = (0.0f64, 0usize);
    for b in &r.samples {
        let v = g(b);
        if !v.is_nan() {
            s += v;
            n += 1;
        }
    }
    if n == 0 { f64::NAN } else { s / n as f64 }
}

fn max(r: &BenchRun, g: impl Fn(&BenchSample) -> f64) -> f64 {
    let mut m = f64::NAN;
    for b in &r.samples {
        let v = g(b);
        if !v.is_nan() && (m.is_nan() || v > m) {
            m = v;
        }
    }
    m
}

fn end(r: &BenchRun, g: impl Fn(&BenchSample) -> f64) -> f64 {
    for b in r.samples.iter().rev() {
        let v = g(b);
        if !v.is_nan() {
            return v;
        }
    }
    f64::NAN
}

pub fn summarise(r: &mut BenchRun) {
    let fan = |v: i32| if v < 0 { f64::NAN } else { v as f64 };
    r.cpu_t_avg = avg(r, |b| b.cpu_t);
    r.cpu_t_max = max(r, |b| b.cpu_t);
    r.cpu_t_end = end(r, |b| b.cpu_t);
    r.gpu_t_avg = avg(r, |b| b.gpu_t);
    r.gpu_t_max = max(r, |b| b.gpu_t);
    r.gpu_t_end = end(r, |b| b.gpu_t);
    r.cpu_w_avg = avg(r, |b| b.cpu_w);
    r.cpu_w_max = max(r, |b| b.cpu_w);
    r.gpu_w_avg = avg(r, |b| b.gpu_w);
    r.gpu_w_max = max(r, |b| b.gpu_w);
    r.cpu_mhz_avg = avg(r, |b| b.cpu_mhz);
    r.cpu_mhz_max = max(r, |b| b.cpu_mhz);
    r.gpu_load_avg = avg(r, |b| b.gpu_load);
    r.gpu_mhz_avg = avg(r, |b| b.gpu_mhz);
    r.fan1_avg = avg(r, |b| fan(b.fan1));
    r.fan2_avg = avg(r, |b| fan(b.fan2));
    r.fan_max = max(r, |b| fan(b.fan1.max(b.fan2)));
    // only samples where the driver said what limits the clock count: unknown is not "never limited"
    let (mut lim, mut known) = (0usize, 0usize);
    for b in &r.samples {
        if b.limits_known {
            known += 1;
            if b.power_limited {
                lim += 1;
            }
        }
    }
    r.power_limited_pct = if known > 0 { 100.0 * lim as f64 / known as f64 } else { f64::NAN };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_names() {
        assert_eq!(safe("Cyberpunk2077"), "Cyberpunk2077");
        assert_eq!(safe("a b.c"), "a_b_c");
        assert_eq!(safe(""), "game");
    }

    #[test]
    fn steady_game_is_not_frame_gen() {
        let ft: Vec<f64> = (0..300).map(|i| 11.5 + (i % 3) as f64 * 0.1).collect();
        assert!(!alternates(&ft));
        let fg: Vec<f64> = (0..300).map(|i| if i % 2 == 0 { 3.0 } else { 14.0 }).collect();
        assert!(alternates(&fg));
    }

    #[test]
    fn vsync_cap_is_found() {
        // 300 frames exactly 16.667 ms apart on screen: a 60 fps cap
        let kept: Vec<FrameRow> = (0..300).map(|i| FrameRow { pid: 1, qpc: 1000 + i, ms: 16.667, displayed: true, display_ms: 16.667, swap: 1, mode: 2 }).collect();
        assert_eq!(cap(&kept, 60), 60);
    }
}
