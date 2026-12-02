// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs part 1 (lines 1-30 FrameRow, the PresentMonCsv reader, FrameStats): the frame rows and the numbers made from them.
//
// The metric definitions are CapFrameX's defaults, so a run can be checked against CapFrameX on the same frames: average FPS is
// frames over time, the lows are R-8 percentiles of the frame times (CapFrameX "P1" and "P0.1", not its "1% low average"), stutter
// is its moving-average rule. Frame time is MsBetweenPresents, dropped frames included, which is CapFrameX's default.

/// The PresentMode column's values, in PresentMon's own order; anything else is "Other" (index 7).
pub const MODES: [&str; 8] = [
    "Hardware: Legacy Flip",
    "Hardware: Legacy Copy to front buffer",
    "Hardware: Independent Flip",
    "Composed: Flip",
    "Composed: Copy with GPU GDI",
    "Composed: Copy with CPU GDI",
    "Hardware Composed: Independent Flip",
    "Other",
];

/// One CSV row of PresentMon output: one present of the process being captured.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameRow {
    pub pid: i32,
    /// When the present started, QPC ticks: the clock `Instant`/QueryPerformanceCounter read.
    pub qpc: i64,
    /// MsBetweenPresents, the frame time every metric uses.
    pub ms: f64,
    /// MsBetweenDisplayChange was a number: the frame reached the screen.
    pub displayed: bool,
    /// MsBetweenDisplayChange; 0 when not displayed.
    pub display_ms: f64,
    /// SwapChainAddress; a run keeps only the swap chain with the most frames.
    pub swap: u64,
    /// Index into `MODES`.
    pub mode: u8,
}

/// PresentMon's CSV, read by column name: the column set changes with the flags, and the header is the only thing that says which is
/// which. Without --v1/--v2 and with --qpc_time the columns used are ProcessID, SwapChainAddress, PresentMode, MsBetweenPresents,
/// MsBetweenDisplayChange ("NA" when not displayed) and TimeInQPC.
pub struct PresentMonCsv {
    i_pid: Option<usize>,
    i_swap: Option<usize>,
    i_mode: Option<usize>,
    i_ms: Option<usize>,
    i_disp: Option<usize>,
    i_qpc: Option<usize>,
    cols: usize,
}

fn finite(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

impl PresentMonCsv {
    /// The column map, or None when the line is not a header with what we need in it.
    pub fn header(line: &str) -> Option<PresentMonCsv> {
        if line.is_empty() {
            return None;
        }
        let mut c = PresentMonCsv { i_pid: None, i_swap: None, i_mode: None, i_ms: None, i_disp: None, i_qpc: None, cols: 0 };
        let h: Vec<&str> = line.split(',').collect();
        for (i, n) in h.iter().enumerate() {
            match n.trim() {
                "ProcessID" => c.i_pid = Some(i),
                "SwapChainAddress" => c.i_swap = Some(i),
                "PresentMode" => c.i_mode = Some(i),
                "MsBetweenPresents" => c.i_ms = Some(i),
                "MsBetweenDisplayChange" => c.i_disp = Some(i),
                "TimeInQPC" => c.i_qpc = Some(i),
                "CPUStartQPC" if c.i_qpc.is_none() => c.i_qpc = Some(i),
                _ => {}
            }
        }
        if c.i_pid.is_none() || c.i_ms.is_none() || c.i_qpc.is_none() {
            return None;
        }
        c.cols = h.len();
        Some(c)
    }

    pub fn row(&self, line: &str) -> Option<FrameRow> {
        if line.is_empty() {
            return None;
        }
        let f: Vec<&str> = line.split(',').collect();
        // The first column is the process name and nothing stops it holding a comma; everything after it is a number or a fixed
        // string, so any extra fields belong to the name.
        if f.len() < self.cols {
            return None;
        }
        let extra = f.len() - self.cols;
        let at = |i: usize| f.get(i + extra).copied();
        let mut r = FrameRow::default();
        r.pid = at(self.i_pid?)?.trim().parse::<i32>().ok()?;
        r.ms = finite(at(self.i_ms?)?).filter(|v| *v > 0.0)?;
        r.qpc = at(self.i_qpc?)?.trim().parse::<i64>().ok().filter(|v| *v > 0)?;
        let d = self.i_disp.and_then(at).and_then(finite).filter(|v| *v > 0.0);
        r.displayed = d.is_some();
        r.display_ms = d.unwrap_or(0.0);
        if let Some(sw) = self.i_swap.and_then(at) {
            let sw = sw.trim();
            let sw = sw.strip_prefix("0x").or_else(|| sw.strip_prefix("0X")).unwrap_or(sw);
            if let Ok(u) = u64::from_str_radix(sw, 16) {
                r.swap = u;
            }
        }
        r.mode = 7;
        if let Some(m) = self.i_mode.and_then(at) {
            if let Some(p) = MODES.iter().position(|x| *x == m) {
                r.mode = p as u8;
            }
        }
        Some(r)
    }
}

// ================================================================== the numbers ===============================
#[derive(Clone, Debug)]
pub struct FrameStats {
    pub n: usize,
    pub sum: f64,
    pub avg_fps: f64,
    pub low1: f64,
    pub low01: f64,
    pub p50: f64,
    pub p99: f64,
    pub stutter_pct: f64,
}

pub const MIN_FOR_1: usize = 1000;
pub const MIN_FOR_01: usize = 10000;

impl FrameStats {
    /// The numbers for one run's frame times (ms, in order). Lows only with enough frames behind them: a 1% low from fewer than
    /// 1000 frames rests on fewer than ten, and CapFrameX and MangoHud both quietly report the slowest frame instead.
    pub fn of(ft: &[f64]) -> FrameStats {
        let mut s = FrameStats { n: ft.len(), sum: 0.0, avg_fps: 0.0, low1: f64::NAN, low01: f64::NAN, p50: 0.0, p99: 0.0, stutter_pct: 0.0 };
        if ft.is_empty() {
            return s;
        }
        s.sum = ft.iter().sum();
        s.avg_fps = 1000.0 * s.n as f64 / s.sum; // time-weighted, never the mean of per-frame fps
        let mut x = ft.to_vec();
        x.sort_by(|a, b| a.total_cmp(b));
        s.p50 = quantile(&x, 0.50);
        s.p99 = quantile(&x, 0.99);
        if s.n >= MIN_FOR_1 {
            s.low1 = 1000.0 / s.p99;
        }
        if s.n >= MIN_FOR_01 {
            s.low01 = 1000.0 / quantile(&x, 0.999);
        }
        s.stutter_pct = stutter(ft, s.sum);
        s
    }
}

/// R-8, MathNet's default and so CapFrameX's: h = (N + 1/3) p + 1/3 on the sorted values.
pub fn quantile(x: &[f64], p: f64) -> f64 {
    let n = x.len();
    if n == 0 {
        return f64::NAN;
    }
    let h = (n as f64 + 1.0 / 3.0) * p + 1.0 / 3.0;
    let k = h.floor() as i64;
    if k <= 0 {
        return x[0];
    }
    if k as usize >= n {
        return x[n - 1];
    }
    let k = k as usize;
    x[k - 1] + (h - k as f64) * (x[k] - x[k - 1])
}

/// CapFrameX's stutter time: the share of time spent in frames slower than 2.5 times the moving average of the frames before them.
/// The window is sqrt(mean frame time) * 10 frames, and inside the average a frame more than three times its predecessor counts as
/// its predecessor, so one hitch does not hide the next.
pub fn stutter(ft: &[f64], sum: f64) -> f64 {
    let n = ft.len();
    if n == 0 || sum <= 0.0 {
        return 0.0;
    }
    // C# Convert.ToInt32 rounds half to even
    let w = ((sum / n as f64).sqrt() * 10.0).round_ties_even().max(1.0) as usize;
    let mut run = 0.0;
    let mut slow = 0.0;
    let mut used = vec![0.0f64; n];
    for i in 0..n {
        used[i] = if i > 0 && ft[i] > 3.0 * ft[i - 1] { ft[i - 1] } else { ft[i] };
        run += used[i];
        if i >= w {
            run -= used[i - w];
        }
        let ma = run / ((i + 1).min(w)) as f64;
        if ft[i] > 2.5 * ma {
            slow += ft[i];
        }
    }
    100.0 * slow / sum
}
