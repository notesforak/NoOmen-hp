// SPDX-License-Identifier: GPL-3.0-or-later
// What the Benchmark page shows, as plain data (item 8b): BenchUi.cs RunGraph.Of, BenchPage.RunBoard / LiveBoard (the graph on show), Tiles,
// Hero / Earlier / Previous (the run beside the runs before it). No egui here, so it builds with the CLI and has tests; ui/bench_page.rs
// draws it.
//
// PORT-NOTE: the C# wrote these straight into TextBlock runs; here each function returns a small struct and the page paints it. Number
// formats come from ui/bench_ink.rs (.NET "0" / "0.0" rounding).

use crate::bench::{BenchPhase, BenchRun, BenchSample, BenchView, FrameStats, RunStore};
use crate::engine::MODE_NAMES;
use crate::lighting::Rgb;
use crate::sensors::SensorSnapshot;
use crate::ui::bench_ink as ink;
use crate::ui::theme;

pub const GRAPH_NAMES: [&str; 8] = ["FPS", "CPU temperature", "GPU temperature", "CPU power", "GPU power", "CPU clock", "GPU load", "Fans"];

fn nz(v: f64) -> f64 {
    if v.is_nan() { -1.0 } else { v }
}
fn dash_or(v: f64) -> String {
    if v.is_nan() { "\u{2014}".to_string() } else { ink::f0(v) }
}
fn series(s: &[BenchSample], f: impl Fn(&BenchSample) -> f64) -> Vec<f64> {
    s.iter().map(f).collect()
}
fn last_of(a: &[f64]) -> f64 {
    a.iter().rev().cloned().find(|x| !x.is_nan()).unwrap_or(f64::NAN)
}
fn peak_of(a: &[f64]) -> f64 {
    a.iter().cloned().filter(|x| !x.is_nan()).fold(f64::NAN, |m, x| if m.is_nan() || x > m { x } else { m })
}
/// A fan level in the unit the page shows: rpm, or percent of the ceiling.
pub fn rpm_of(lv: i32, rpl: i32, ceil: i32) -> f64 {
    if lv < 0 {
        f64::NAN
    } else if rpl > 0 {
        (lv * rpl) as f64
    } else {
        100.0 * lv as f64 / ceil.max(1) as f64
    }
}

// ---------------------------------------------------------------- RunGraph (the cards' eight graphs)
#[derive(Clone, Debug)]
pub struct RunGraph {
    pub name: &'static str,
    pub big: String,
    pub unit: String,
    pub peak: String,
    pub values: Vec<f64>,
    pub color: Rgb,
    pub ref_line: f64,
    pub min_span: f64,
}

/// One of a stored run's eight graphs, as the cards draw it (C# `RunGraph.Of`).
pub fn run_graph(r: &BenchRun, g: usize) -> RunGraph {
    let s = &r.samples;
    let rpl = r.rpm_per_level;
    let mode = theme::mode_color(r.mode_index);
    let mut x = RunGraph { name: GRAPH_NAMES[g.min(7)], big: String::new(), unit: String::new(), peak: String::new(), values: Vec::new(), color: ink::CPU, ref_line: f64::NAN, min_span: 6.0 };
    match g {
        0 => {
            x.values = series(s, |b| b.fps);
            x.color = mode;
            x.big = ink::f0(r.avg_fps);
            x.unit = " fps".into();
            x.peak = if r.low1.is_nan() { String::new() } else { format!("{} 1% low", ink::f0(r.low1)) };
            x.ref_line = r.low1;
            x.min_span = 10.0;
        }
        1 | 2 => {
            let (cpu, avg, max) = if g == 1 { (true, r.cpu_t_avg, r.cpu_t_max) } else { (false, r.gpu_t_avg, r.gpu_t_max) };
            x.values = if cpu { series(s, |b| b.cpu_t) } else { series(s, |b| b.gpu_t) };
            x.color = if cpu { ink::CPU } else { ink::GPU };
            x.big = ink::f0(avg);
            x.unit = "\u{b0}".into();
            x.peak = format!("peak {}\u{b0}", ink::f0(max));
            x.ref_line = max;
        }
        3 | 4 => {
            let (cpu, avg, max) = if g == 3 { (true, r.cpu_w_avg, r.cpu_w_max) } else { (false, r.gpu_w_avg, r.gpu_w_max) };
            x.values = if cpu { series(s, |b| b.cpu_w) } else { series(s, |b| b.gpu_w) };
            x.color = if cpu { ink::CPU } else { ink::GPU };
            x.big = ink::f0(avg);
            x.unit = " W".into();
            x.peak = format!("peak {} W", ink::f0(max));
            x.min_span = 8.0;
        }
        5 => {
            x.values = series(s, |b| b.cpu_mhz / 1000.0);
            x.color = ink::CPU;
            x.big = ink::f1(r.cpu_mhz_avg / 1000.0);
            x.unit = " GHz".into();
            x.peak = format!("peak {} GHz", ink::f1(r.cpu_mhz_max / 1000.0));
            x.min_span = 0.4;
        }
        6 => {
            x.values = series(s, |b| b.gpu_load);
            x.color = ink::GPU;
            x.big = ink::f0(r.gpu_load_avg);
            x.unit = "%".into();
            x.peak = format!("{} GHz", ink::f1(r.gpu_mhz_avg / 1000.0));
            x.min_span = 10.0;
        }
        _ => {
            x.values = series(s, |b| rpm_of(b.fan1.max(b.fan2), rpl, r.fan_ceiling));
            x.color = ink::FAN;
            x.min_span = if rpl > 0 { 400.0 } else { 8.0 };
            let top = nz(r.fan1_avg).max(nz(r.fan2_avg));
            x.big = if top < 0.0 { "--".into() } else if rpl > 0 { ink::f0(top * rpl as f64) } else { ink::f0(100.0 * top / r.fan_ceiling.max(1) as f64) };
            x.unit = if rpl > 0 { " rpm".into() } else { "%".into() };
            x.peak = if rpl > 0 && r.fan_ceiling > 0 { format!("of {} rpm", r.fan_ceiling * rpl) } else { String::new() };
        }
    }
    x
}

// ---------------------------------------------------------------- the graph on the page
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SubTone {
    Text,
    Mode,
    Accent,
}

/// Everything the chart tile shows: the series, the headline and the line of words under it.
#[derive(Clone, Debug)]
pub struct GraphView {
    pub values: Vec<f64>,
    pub color: Rgb,
    pub min_span: f64,
    pub slots: usize,
    pub ref_line: f64,
    pub big: String,
    pub unit: String,
    pub sub_av: String,
    pub sub_at: String,
    pub note: String,
    pub sub_tone: SubTone,
    /// "live" / "settling" before the line under the graph.
    pub tag: String,
    /// FPS only: the frame-time line (a, b); empty when there is none.
    pub ft_a: String,
    pub ft_b: String,
}

impl GraphView {
    fn new(values: Vec<f64>, color: Rgb, min_span: f64, big: String, unit: &str, sa: String, sat: &str, s2: String) -> GraphView {
        GraphView {
            values,
            color,
            min_span,
            slots: 100,
            ref_line: f64::NAN,
            big,
            unit: unit.to_string(),
            sub_av: sa,
            sub_at: sat.to_string(),
            note: s2.trim().to_string(),
            sub_tone: SubTone::Text,
            tag: String::new(),
            ft_a: String::new(),
            ft_b: String::new(),
        }
    }
}

/// BenchPage.RunBoard: graph `g0` of a stored run (with samples).
pub fn run_board_graph(r: &BenchRun, g0: usize) -> GraphView {
    let s = &r.samples;
    let n = s.len();
    let rpl = r.rpm_per_level;
    let col = |f: &dyn Fn(&BenchSample) -> f64| -> Vec<f64> { s.iter().map(|b| f(b)).collect() };
    let mode = theme::mode_color(r.mode_index);
    let mut g = match g0 {
        0 => {
            let mut g = GraphView::new(col(&|b| b.fps), mode, 10.0, ink::f0(r.avg_fps), "", dash_or(r.low1), "1% low", if r.low01.is_nan() { "0.1% low \u{2014}".into() } else { format!("{} 0.1% low", ink::f0(r.low01)) });
            g.ref_line = r.low1;
            g.sub_tone = SubTone::Mode;
            g
        }
        1 => {
            let mut g = GraphView::new(col(&|b| b.cpu_t), ink::CPU, 6.0, ink::f0(r.cpu_t_avg), "\u{b0}C", ink::f0(r.cpu_t_max), "peak", format!("{} at the end", ink::f0(r.cpu_t_end)));
            g.ref_line = r.cpu_t_max;
            g
        }
        2 => {
            let mut g = GraphView::new(col(&|b| b.gpu_t), ink::GPU, 6.0, ink::f0(r.gpu_t_avg), "\u{b0}C", ink::f0(r.gpu_t_max), "peak", format!("{} at the end", ink::f0(r.gpu_t_end)));
            g.ref_line = r.gpu_t_max;
            g
        }
        3 => GraphView::new(col(&|b| b.cpu_w), ink::CPU, 8.0, ink::f0(r.cpu_w_avg), " W", ink::f0(r.cpu_w_max), "peak", String::new()),
        4 => GraphView::new(
            col(&|b| b.gpu_w),
            ink::GPU,
            8.0,
            ink::f0(r.gpu_w_avg),
            " W",
            ink::f0(r.gpu_w_max),
            "peak",
            if r.power_limited_pct.is_nan() { String::new() } else { format!("power limit {}%", ink::f0(r.power_limited_pct)) },
        ),
        5 => GraphView::new(col(&|b| b.cpu_mhz / 1000.0), ink::CPU, 0.4, ink::f1(r.cpu_mhz_avg / 1000.0), " GHz", ink::f1(r.cpu_mhz_max / 1000.0), "peak", String::new()),
        6 => GraphView::new(col(&|b| b.gpu_load), ink::GPU, 10.0, ink::f0(r.gpu_load_avg), "%", ink::f1(r.gpu_mhz_avg / 1000.0), "GHz", String::new()),
        _ => {
            let fx = run_graph(r, 7);
            let fv = |lv: f64| -> String {
                let x = RunStore::fan_value(r, lv);
                if rpl > 0 { ink::k(x) } else { ink::f0(x) }
            };
            let big = if rpl > 0 { ink::k(RunStore::fan_value(r, nz(r.fan1_avg).max(nz(r.fan2_avg)))) } else { fx.big.clone() };
            GraphView::new(fx.values.clone(), ink::FAN, fx.min_span, big, if rpl > 0 { "" } else { "%" }, fv(r.fan1_avg), "CPU fan", format!("{} GPU fan", fv(r.fan2_avg)))
        }
    };
    g.slots = n.max(2);
    if g0 == 0 {
        g.ft_a = format!("{} ms", ink::f1(r.ft_p50));
        g.ft_b = format!(" \u{b7} p99 {} \u{b7} stutter {}%", ink::f1(r.ft_p99), ink::f1(r.stutter_pct));
    }
    g
}

/// What the live board reads from outside the bench state.
pub struct LiveCtx<'a> {
    pub latest: Option<&'a SensorSnapshot>,
    pub ring: &'a [SensorSnapshot],
    pub fan_ring: &'a [[i32; 2]],
    pub fans: Option<[i32; 2]>,
    pub rpl: i32,
    pub ceil: i32,
    pub so_far: Option<&'a FrameStats>,
    pub accent: Rgb,
}

fn sign1(sl: f64) -> String {
    if sl >= 0.0 { format!("+{}", ink::f1(sl)) } else { format!("\u{2212}{}", ink::f1(sl.abs())) }
}

/// BenchPage.LiveBoard: graph `g0` while idle, warming up or measuring.
pub fn live_board_graph(v: &BenchView, g0: usize, c: &LiveCtx) -> GraphView {
    let measuring = matches!(v.phase, BenchPhase::Measuring | BenchPhase::Finishing);
    let warming = matches!(v.phase, BenchPhase::Warming | BenchPhase::Countdown);
    let tag = if v.phase == BenchPhase::Warming && g0 == 1 {
        "settling"
    } else if matches!(v.phase, BenchPhase::Idle | BenchPhase::Fetching | BenchPhase::Waiting) {
        "live"
    } else {
        ""
    };
    let live = &v.live;
    let s = c.latest;
    let liveof = |f: &dyn Fn(&BenchSample) -> f64| -> Vec<f64> { live.iter().map(|b| f(b)).collect() };
    let ringof = |f: &dyn Fn(&SensorSnapshot) -> f64| -> Vec<f64> { c.ring.iter().map(|x| f(x)).collect() };
    let rpm = |lv: i32| rpm_of(lv, c.rpl, c.ceil);
    let mut g = match g0 {
        0 => {
            let vals = if measuring { liveof(&|b| b.fps) } else { Vec::new() };
            let mut g;
            if measuring {
                let so = c.so_far;
                let no_low = so.map_or(true, |x| x.low1.is_nan());
                g = GraphView::new(
                    vals,
                    c.accent,
                    10.0,
                    so.map_or(ink::f0(v.live_fps), |x| ink::f0(x.avg_fps)),
                    "",
                    if no_low { String::new() } else { ink::f0(so.unwrap().low1) },
                    if no_low { "average so far" } else { "1% low" },
                    if no_low { String::new() } else { "so far".into() },
                );
                if let Some(x) = so {
                    g.ref_line = x.low1;
                }
            } else {
                g = GraphView::new(vals, c.accent, 10.0, if warming { ink::f0(v.live_fps) } else { "--".into() }, "", String::new(), if warming { "now, not counted" } else { "needs a game" }, String::new());
            }
            g.sub_tone = SubTone::Accent;
            g
        }
        1 => {
            if warming {
                let vals = v.warm_temps.clone();
                let sl = v.warm_slope;
                let mut g = GraphView::new(
                    vals.clone(),
                    ink::CPU,
                    6.0,
                    ink::f0(last_of(&vals)),
                    "\u{b0}C",
                    if sl.is_nan() { String::new() } else { format!("{}\u{b0}", sign1(sl)) },
                    if sl.is_nan() { "settling" } else { "a minute" },
                    if sl.is_nan() {
                        String::new()
                    } else if sl.abs() < 1.0 {
                        "settled".into()
                    } else if sl.abs() < 2.5 {
                        "nearly settled".into()
                    } else if sl > 0.0 {
                        "still rising".into()
                    } else {
                        "still falling".into()
                    },
                );
                g.slots = vals.len().max(100);
                g
            } else {
                let vals = if measuring { liveof(&|b| b.cpu_t) } else { ringof(&|x| x.cpu_temp) };
                let note = match s {
                    Some(x) if !x.cpu_watts.is_nan() => format!("{} W now", ink::f0(x.cpu_watts)),
                    _ => String::new(),
                };
                GraphView::new(vals.clone(), ink::CPU, 6.0, ink::f0(last_of(&vals)), "\u{b0}C", ink::f0(peak_of(&vals)), "peak", note)
            }
        }
        2 => {
            let vals = if measuring { liveof(&|b| b.gpu_t) } else { ringof(&|x| x.gpu_temp) };
            GraphView::new(vals.clone(), ink::GPU, 6.0, ink::f0(last_of(&vals)), "\u{b0}C", ink::f0(peak_of(&vals)), "peak", String::new())
        }
        3 => {
            let vals = if measuring { liveof(&|b| b.cpu_w) } else { ringof(&|x| x.cpu_watts) };
            let note = match s {
                Some(x) if !x.pl1.is_nan() => format!("limit {} W", ink::f0(x.pl1)),
                _ => String::new(),
            };
            GraphView::new(vals.clone(), ink::CPU, 8.0, ink::f0(last_of(&vals)), " W", ink::f0(peak_of(&vals)), "peak", note)
        }
        4 => {
            let vals = if measuring { liveof(&|b| b.gpu_w) } else { ringof(&|x| x.gpu_watts) };
            GraphView::new(vals.clone(), ink::GPU, 8.0, ink::f0(last_of(&vals)), " W", ink::f0(peak_of(&vals)), "peak", String::new())
        }
        5 => {
            let vals = if measuring { liveof(&|b| b.cpu_mhz / 1000.0) } else { ringof(&|x| x.cpu_mhz / 1000.0) };
            GraphView::new(vals.clone(), ink::CPU, 0.4, ink::f1(last_of(&vals)), " GHz", ink::f1(peak_of(&vals)), "peak", String::new())
        }
        6 => {
            let vals = if measuring { liveof(&|b| b.gpu_load) } else { ringof(&|x| x.gpu_load) };
            GraphView::new(vals.clone(), ink::GPU, 10.0, ink::f0(last_of(&vals)), "%", s.map_or("--".into(), |x| ink::f1(x.gpu_mhz / 1000.0)), "GHz", String::new())
        }
        _ => {
            let vals: Vec<f64> = if measuring { liveof(&|b| rpm(b.fan1.max(b.fan2))) } else { c.fan_ring.iter().map(|f| rpm(f[0].max(f[1]))).collect() };
            let fa = c.fans.map_or(f64::NAN, |f| rpm(f[0]));
            let f2 = c.fans.map_or(f64::NAN, |f| rpm(f[1]));
            let fk = |x: f64| if c.rpl > 0 { ink::k(x) } else { ink::f0(x) };
            GraphView::new(vals.clone(), ink::FAN, if c.rpl > 0 { 400.0 } else { 8.0 }, fk(last_of(&vals)), if c.rpl > 0 { "" } else { "%" }, fk(fa), "CPU fan", format!("{} GPU fan", fk(f2)))
        }
    };
    g.tag = tag.to_string();
    if measuring {
        g.slots = (v.measure_target.max(2)) as usize;
    }
    if g0 != 0 {
        g.sub_tone = SubTone::Text;
    }
    if g0 == 0 && measuring {
        if let Some(so) = c.so_far {
            g.ft_a = format!("{} ms", ink::f1(so.p50));
            g.ft_b = format!(" \u{b7} p99 {} \u{b7} stutter {}%", ink::f1(so.p99), ink::f1(so.stutter_pct));
        }
    }
    g
}

// ---------------------------------------------------------------- the four tiles
#[derive(Clone, Debug)]
pub struct TileVals {
    pub value: String,
    pub unit: String,
    pub f1: f64,
    pub k1: Rgb,
    pub f2: f64,
    pub k2: Rgb,
    pub caption: String,
}

pub struct TileIn {
    pub ct: f64,
    pub cmax: f64,
    pub cw: f64,
    pub cmhz: f64,
    pub gt: f64,
    pub gmax: f64,
    pub gw: f64,
    pub gmhz: f64,
    pub fpw: f64,
    pub fan1: f64,
    pub fan2: f64,
    /// A run (peak and watts) rather than live (watts and clock).
    pub run: bool,
    pub rpl: i32,
    pub ceil: i32,
}

fn join(parts: &[String]) -> String {
    parts.iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" \u{b7} ")
}

/// BenchPage.Tiles: CPU, GPU, POWER, FANS.
pub fn tiles(t: &TileIn) -> [TileVals; 4] {
    let ghz = |m: f64| if m.is_nan() || m <= 0.0 { String::new() } else { format!("{} GHz", ink::f1(m / 1000.0)) };
    let watts = |w: f64| if w.is_nan() { String::new() } else { format!("{} W", ink::f0(w)) };
    let peak = |m: f64| if m.is_nan() { String::new() } else { format!("peak {}", ink::f0(m)) };
    let cpu_cap = if t.run { join(&["CPU".into(), peak(t.cmax), watts(t.cw)]) } else { join(&["CPU".into(), watts(t.cw), ghz(t.cmhz)]) };
    let cpu = TileVals { value: ink::f0(t.ct), unit: "\u{b0}C".into(), f1: t.ct / 100.0, k1: ink::CPU, f2: 0.0, k2: ink::CPU, caption: cpu_cap };
    let g = if t.run { join(&["GPU".into(), peak(t.gmax), watts(t.gw)]) } else { join(&["GPU".into(), watts(t.gw), ghz(t.gmhz)]) };
    let gpu = TileVals { value: ink::f0(t.gt), unit: "\u{b0}C".into(), f1: t.gt / 100.0, k1: ink::GPU, f2: 0.0, k2: ink::GPU, caption: if g == "GPU" { "GPU \u{b7} not read".into() } else { g } };
    let total = if t.cw.is_nan() {
        t.gw
    } else if t.gw.is_nan() {
        t.cw
    } else {
        t.cw + t.gw
    };
    let scale = 150f64.max(if total.is_nan() { 0.0 } else { total * 1.15 });
    let pow = TileVals {
        value: ink::f0(total),
        unit: " W".into(),
        f1: (if t.cw.is_nan() { 0.0 } else { t.cw }) / scale,
        k1: ink::CPU,
        f2: (if t.gw.is_nan() { 0.0 } else { t.gw }) / scale,
        k2: ink::GPU,
        caption: if t.run && !t.fpw.is_nan() { format!("CPU + GPU \u{b7} {} fps/W", ink::f2(t.fpw)) } else { format!("CPU {} + GPU {}", ink::f0(t.cw), ink::f0(t.gw)) },
    };
    let top = t.fan1.max(t.fan2);
    let ceil = t.ceil.max(1) as f64;
    let fan = if t.rpl > 0 {
        TileVals {
            value: if top < 0.0 { "--".into() } else { format!("{}", (top * t.rpl as f64).round() as i64) },
            unit: " rpm".into(),
            f1: if top < 0.0 { 0.0 } else { top / ceil },
            k1: ink::FAN,
            f2: 0.0,
            k2: ink::FAN,
            caption: format!("Fans \u{b7} of {} rpm", t.ceil * t.rpl),
        }
    } else {
        TileVals { value: if top < 0.0 { "--".into() } else { ink::f0(100.0 * top / ceil) }, unit: "%".into(), f1: if top < 0.0 { 0.0 } else { top / ceil }, k1: ink::FAN, f2: 0.0, k2: ink::FAN, caption: "Fans \u{b7} of top speed".into() }
    };
    [cpu, gpu, pow, fan]
}

/// Tiles for a stored run (Nz on the fan averages).
pub fn run_tiles(r: &BenchRun) -> [TileVals; 4] {
    tiles(&TileIn {
        ct: r.cpu_t_avg,
        cmax: r.cpu_t_max,
        cw: r.cpu_w_avg,
        cmhz: r.cpu_mhz_avg,
        gt: r.gpu_t_avg,
        gmax: r.gpu_t_max,
        gw: r.gpu_w_avg,
        gmhz: r.gpu_mhz_avg,
        fpw: r.fps_per_watt(),
        fan1: nz(r.fan1_avg),
        fan2: nz(r.fan2_avg),
        run: true,
        rpl: r.rpm_per_level,
        ceil: r.fan_ceiling,
    })
}

// ---------------------------------------------------------------- the hero: this run beside the ones before it
/// Runs worth comparing to `key`, oldest first (C# `Earlier`); `all` is newest first.
pub fn earlier(key: Option<&BenchRun>, all: &[BenchRun]) -> Vec<f64> {
    let mut out = Vec::new();
    if let Some(k) = key {
        for o in all.iter().rev() {
            if o.id != k.id && o.started < k.started && k.same_setup(o) {
                out.push(o.avg_fps);
            }
        }
    }
    out
}

/// The latest comparable run before `r` (C# `Previous`); `all` is newest first.
pub fn previous<'a>(r: &BenchRun, all: &'a [BenchRun]) -> Option<&'a BenchRun> {
    all.iter().find(|o| o.id != r.id && o.started < r.started && r.same_setup(o))
}

/// The running benchmark as a run that has not been saved yet: enough for `same_setup`, started "now".
pub fn live_setup(v: &BenchView) -> Option<BenchRun> {
    if v.exe.is_empty() {
        return None;
    }
    let mut r = BenchRun::new();
    r.id = "live".into();
    r.exe = v.exe.clone();
    r.mode_index = v.mode;
    r.res_w = v.res_w;
    r.res_h = v.res_h;
    r.on_ac = v.on_ac;
    r.started = i64::MAX;
    Some(r)
}

#[derive(Clone, Debug)]
pub struct HeroVals {
    pub fps: String,
    pub low1: String,
    pub low01: String,
    /// The earlier runs' averages, oldest first, with this one last when `last_is_now`.
    pub bars: Vec<f64>,
    pub last_is_now: bool,
    pub bars_mode: Rgb,
    pub delta_text: String,
    pub delta_rest: String,
    pub delta_color: Rgb,
    /// The change line is the run's own (coloured) rather than a grey note.
    pub delta_own: bool,
}

/// BenchPage.Hero. `r`: the run on show; live, `setup` is the running one (None before it has a game); `note` says what the live
/// number is.
pub fn hero(fps: String, low1: String, low01: String, r: Option<&BenchRun>, setup: Option<&BenchRun>, live_fps: f64, mode: Rgb, note: &str, all: &[BenchRun]) -> HeroVals {
    let key = r.or(setup);
    let mut bars = earlier(key, all);
    let prev = r.and_then(|x| previous(x, all));
    if let Some(x) = r {
        bars.push(x.avg_fps);
    } else if live_fps > 0.0 {
        bars.push(live_fps);
    }
    let bars_mode = r.map_or(mode, |x| theme::mode_color(x.mode_index));
    let text: String;
    let (mut rest, mut c, mut own) = (String::new(), ink::REF, false);
    match (r, prev) {
        (None, _) => text = note.to_string(),
        (Some(x), Some(p)) => {
            let d = x.avg_fps - p.avg_fps;
            text = format!("{} fps", ink::delta(d));
            rest = format!(" vs {}", p.day());
            c = ink::delta_color(d);
            own = true;
        }
        (Some(x), None) => {
            let mode_before = all.iter().any(|o| o.id != x.id && o.exe.eq_ignore_ascii_case(&x.exe) && o.mode_index == x.mode_index && o.started < x.started);
            text = if mode_before { "first in this setup".to_string() } else { format!("first {} run", MODE_NAMES[x.mode_index.clamp(0, 2) as usize]) };
            c = Rgb { r: 0xED, g: 0xEA, b: 0xE8 };
            own = true;
        }
    }
    HeroVals { fps, low1, low01, last_is_now: r.is_some() || live_fps > 0.0, bars, bars_mode, delta_text: text, delta_rest: rest, delta_color: c, delta_own: own }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpm_units() {
        assert!(rpm_of(-1, 50, 56).is_nan());
        assert_eq!(rpm_of(20, 100, 56), 2000.0);
        assert!((rpm_of(28, 0, 56) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn tiles_without_data_do_not_panic() {
        let t = tiles(&TileIn { ct: f64::NAN, cmax: f64::NAN, cw: f64::NAN, cmhz: f64::NAN, gt: f64::NAN, gmax: f64::NAN, gw: f64::NAN, gmhz: f64::NAN, fpw: f64::NAN, fan1: -1.0, fan2: -1.0, run: false, rpl: 100, ceil: 56 });
        assert_eq!(t[0].value, "--");
        assert_eq!(t[3].value, "--");
        assert_eq!(t[2].caption, "CPU -- + GPU --");
    }

    #[test]
    fn slope_text() {
        assert_eq!(sign1(0.6), "+0.6");
        assert_eq!(sign1(-1.25), "\u{2212}1.3");
    }

    #[test]
    fn hero_first_run() {
        let mut r = BenchRun::new();
        r.id = "a".into();
        r.exe = "game".into();
        r.avg_fps = 90.0;
        let h = hero("90".into(), "--".into(), "--".into(), Some(&r), None, f64::NAN, ink::GOOD, "", &[r.clone()]);
        assert!(h.delta_text.starts_with("first"));
        assert_eq!(h.bars, vec![90.0]);
    }
}
