//! Read-only "Insights" card: charge band bar, four summary tiles and three
//! graphs (Power, Voltage vs charge, Charge level).
//!
//! Graphs are drawn with plain rectangles (no chart library, no images, no
//! animation, no timers). History is one small sample per minute, kept for at
//! most 24 hours, and saved in a tiny text file so graphs are not empty when
//! the dashboard is reopened.

use super::Dashboard;
use gpui_kit::component::{
    ActiveTheme, Sizable, StyledExt,
    button::{Button, ButtonVariants},
    progress::ProgressCircle,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Set while the tray is saving the readings (see `desktop::recorder`).
static DEFERRED: AtomicBool = AtomicBool::new(false);
static LAST_RELOAD: AtomicU64 = AtomicU64::new(0);

const SAMPLE_EVERY: u64 = 60;
const WINDOW_SECS: u64 = 24 * 3600;
const MAX_SAMPLES: usize = 24 * 60;
/// Height in px of the plotting area of every graph.
const PLOT_H: f32 = 180.0;
/// Live readings kept in memory (one every ~5 s, about 2.5 hours).
const LIVE_MAX: usize = 1800;
/// Bars drawn in the Power and Charge graphs (kept small to stay light).
const BARS: usize = 60;
/// Columns of the continuous Charge level graph.
const AREA: usize = 120;
/// Width in px of the left column with the value labels.
const AXIS_W: f32 = 48.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Flow {
    Charging,
    Holding,
    Battery,
}

/// Works out what the battery is doing. The status text catches the case where a
/// heavy load (for example a game) drains the battery while the charger is plugged in.
pub fn flow_of(on_ac: bool, status: &str, watts: Option<f64>) -> Flow {
    if !on_ac || status.to_ascii_lowercase().contains("discharg") {
        Flow::Battery
    } else if watts.is_some_and(|w| w >= 0.5) {
        Flow::Charging
    } else {
        Flow::Holding
    }
}

/// Readings gathered since the last saved sample (about one every 5 seconds).
#[derive(Clone, Copy, Default)]
pub struct Accum {
    sum: f32,
    n: u32,
    peak: f32,
}

#[derive(Clone, Copy)]
pub struct Sample {
    /// Unix time in seconds.
    t: u64,
    watts: f32,
    /// Highest reading during that minute.
    peak: f32,
    pct: u8,
    flow: Flow,
}

/// One reading for the smooth graphs. `watts` is signed: above 0 while charging,
/// below 0 while the battery is being used.
#[derive(Clone, Copy)]
pub struct Pt {
    t: u64,
    watts: f32,
    pct: f32,
    flow: Flow,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn signed(sample: &Sample) -> f32 {
    match sample.flow {
        Flow::Charging => sample.watts,
        Flow::Holding => 0.0,
        Flow::Battery => -sample.watts,
    }
}

// ---------------------------------------------------------------- history file

fn data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("hp-charge-limit-desktop"))
}

fn history_path() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("history.csv"))
}

fn days_path() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("daily.csv"))
}

fn format_line(sample: &Sample) -> String {
    let flow = match sample.flow {
        Flow::Charging => 'c',
        Flow::Holding => 'h',
        Flow::Battery => 'b',
    };
    format!(
        "{},{:.1},{},{},{:.1}",
        sample.t, sample.watts, sample.pct, flow, sample.peak
    )
}

fn parse_line(line: &str) -> Option<Sample> {
    let mut parts = line.trim().split(',');
    let t = parts.next()?.parse().ok()?;
    let watts = parts.next()?.parse().ok()?;
    let pct: u8 = parts.next()?.parse().ok()?;
    let flow = match parts.next()? {
        "c" => Flow::Charging,
        "h" => Flow::Holding,
        "b" => Flow::Battery,
        _ => return None,
    };
    let peak = parts
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(watts);
    (pct <= 100).then_some(Sample {
        t,
        watts,
        peak,
        pct,
        flow,
    })
}

/// Loads saved readings (last 24 hours) and rewrites the file without old ones.
/// Any problem with the file just means an empty history.
pub fn load_history() -> Vec<Sample> {
    read_history(true)
}

/// Same as `load_history`; `rewrite` also trims the file. The dashboard passes
/// false while the tray is recording, so the two never write at once.
fn read_history(rewrite: bool) -> Vec<Sample> {
    let Some(path) = history_path() else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let now = now_secs();
    let cutoff = now.saturating_sub(WINDOW_SECS);
    let mut samples: Vec<Sample> = text
        .lines()
        .filter_map(parse_line)
        .filter(|s| s.t >= cutoff && s.t <= now + 120)
        .collect();
    samples.sort_by_key(|s| s.t);
    if samples.len() > MAX_SAMPLES {
        let extra = samples.len() - MAX_SAMPLES;
        samples.drain(..extra);
    }
    if rewrite {
        let body: String = samples.iter().map(|s| format_line(s) + "\n").collect();
        let _ = fs::write(&path, body);
    }
    samples
}

fn append_sample(sample: &Sample) {
    let Some(path) = history_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{}", format_line(sample));
    }
}

// ---------------------------------------------------------------- daily totals

/// Totals for one local calendar day. Filled in by the tray when all-day
/// recording is on, otherwise only while the dashboard is open.
#[derive(Clone, Copy, Default)]
pub struct Day {
    day: u32,
    health: f32,
    charge_min: u32,
    hold_min: u32,
    batt_min: u32,
    wh_in: f32,
    wh_out: f32,
    sessions: u32,
    /// Minutes spent above 90 % (hard on the cells).
    high_min: u32,
    /// Minutes spent at or below 20 %.
    deep_min: u32,
}

const MAX_DAYS: usize = 400;

/// Offset of local time from UTC in seconds, found once at start-up.
/// Falls back to UTC if it cannot be found.
fn local_offset_secs() -> i64 {
    hp_charge_limit_desktop::recorder::local_offset_secs()
}

fn local_day(t: u64) -> u32 {
    ((t as i64 + local_offset_secs()) / 86_400).max(0) as u32
}

fn weekday(day: u32) -> &'static str {
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][((day + 4) % 7) as usize]
}

fn format_day(d: &Day) -> String {
    format!(
        "{},{:.1},{},{},{},{:.1},{:.1},{},{},{}",
        d.day,
        d.health,
        d.charge_min,
        d.hold_min,
        d.batt_min,
        d.wh_in,
        d.wh_out,
        d.sessions,
        d.high_min,
        d.deep_min
    )
}

fn parse_day(line: &str) -> Option<Day> {
    let mut p = line.trim().split(',');
    Some(Day {
        day: p.next()?.parse().ok()?,
        health: p.next()?.parse().ok()?,
        charge_min: p.next()?.parse().ok()?,
        hold_min: p.next()?.parse().ok()?,
        batt_min: p.next()?.parse().ok()?,
        wh_in: p.next()?.parse().ok()?,
        wh_out: p.next()?.parse().ok()?,
        sessions: p.next()?.parse().ok()?,
        high_min: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        deep_min: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
    })
}

/// Loads the saved daily totals (at most about a year of tiny lines).
pub fn load_days() -> Vec<Day> {
    let _ = local_offset_secs();
    let Some(path) = days_path() else {
        return Vec::new();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut days: Vec<Day> = text.lines().filter_map(parse_day).collect();
    days.sort_by_key(|d| d.day);
    if days.len() > MAX_DAYS {
        let extra = days.len() - MAX_DAYS;
        days.drain(..extra);
    }
    days
}

fn save_days(days: &[Day]) {
    let Some(path) = days_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let body: String = days.iter().map(|d| format_day(d) + "\n").collect();
    let _ = fs::write(path, body);
}

fn fmt_minutes(minutes: u32) -> String {
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{}h {:02}m", minutes / 60, minutes % 60)
    }
}

/// Wellbeing score of one day, 0 to 100. Time above 90 % and at or below 20 %
/// lowers it, and so do many separate charge sessions. None until about five
/// minutes have been recorded.
fn day_score(d: &Day) -> Option<u32> {
    let total = d.charge_min + d.hold_min + d.batt_min;
    if total < 5 {
        return None;
    }
    let t = total as f32;
    let penalty = 70.0 * (d.high_min as f32 / t).min(1.0)
        + 50.0 * (d.deep_min as f32 / t).min(1.0)
        + 3.0 * d.sessions.saturating_sub(3) as f32;
    Some((100.0 - penalty).clamp(0.0, 100.0).round() as u32)
}

fn score_look(score: u32) -> (&'static str, Hsla) {
    match score {
        85.. => ("Great", super::theme::calm()),
        65..=84 => ("Good", super::theme::text()),
        40..=64 => ("Fair", super::theme::caution()),
        _ => ("Needs care", super::theme::hot()),
    }
}

// ---------------------------------------------------------------- colours

// Colours follow the chosen theme (theme.rs). Names are kept so no other file changes:
// blue() = accent (main colour), green() = calm (ok / holding), amber() = caution (warning).
pub fn blue() -> Hsla {
    super::theme::accent()
}

pub fn green() -> Hsla {
    super::theme::calm()
}

pub fn amber() -> Hsla {
    super::theme::caution()
}

pub fn alpha(color: Hsla, a: f32) -> Hsla {
    Hsla { a, ..color }
}

// ---------------------------------------------------------------- maths

/// Typical lithium-ion cell voltage against charge (not measured on this laptop).
const VC: [(u8, f32); 12] = [
    (0, 3.00),
    (5, 3.45),
    (10, 3.55),
    (20, 3.65),
    (30, 3.72),
    (40, 3.78),
    (50, 3.84),
    (60, 3.90),
    (70, 3.97),
    (80, 4.06),
    (90, 4.14),
    (100, 4.20),
];

fn cell_voltage(pct: f32) -> f32 {
    let mut prev = VC[0];
    for &(p, v) in &VC {
        if pct <= f32::from(p) {
            let (pp, pv) = prev;
            if p == pp {
                return v;
            }
            return pv + (v - pv) * (pct - f32::from(pp)) / f32::from(p - pp);
        }
        prev = (p, v);
    }
    4.2
}

fn fmt_hours(hours: f64) -> String {
    if !hours.is_finite() || !(0.0..=48.0).contains(&hours) {
        return "—".into();
    }
    let minutes = (hours * 60.0).round() as u32;
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{}h {:02}m", minutes / 60, minutes % 60)
    }
}

// ---------------------------------------------------------------- drawing pieces

/// One column of an area graph: a bright 2 px cap and a translucent fill.
fn area_column(height: f32, color: Hsla, fill_alpha: f32, grow_up: bool) -> impl IntoElement {
    let cap = div().w_full().h(px(2.)).bg(color);
    let fill = div()
        .w_full()
        .h(px((height - 2.0).max(0.0)))
        .bg(alpha(color, fill_alpha));
    if grow_up {
        div().v_flex().w_full().child(cap).child(fill)
    } else {
        div().v_flex().w_full().child(fill).child(cap)
    }
}

pub fn chip(label: String, color: Hsla, cx: &App) -> impl IntoElement {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_xs()
        .child(div().size_2().rounded_full().bg(color))
        .child(label)
}

fn caption(text: String, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(text)
}

/// A horizontal guide line drawn over the columns: height in px from the top,
/// colour and an optional label shown at the right end.
type Overlay = (f32, Hsla, Option<String>);

/// Graph frame with value labels placed at exact heights.
/// `ticks`: (height in px from the top, label, strong line).
/// `bands`: (top px, bottom px, colour) shaded strips behind the columns.
fn framed_ticks<I, E>(
    ticks: Vec<(f32, String, bool)>,
    bands: Vec<(f32, f32, Hsla)>,
    columns: I,
    overlays: Vec<Overlay>,
    x_labels: Vec<String>,
    cx: &App,
) -> impl IntoElement
where
    I: IntoIterator<Item = E>,
    E: IntoElement,
{
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let line = alpha(theme.border, 0.9);
    let mut area = div().relative().flex_1().min_w_0().h(px(PLOT_H));
    for (top, bottom, color) in bands {
        area = area.child(
            div()
                .absolute()
                .top(px(top))
                .left_0()
                .right_0()
                .h(px((bottom - top).max(1.0)))
                .bg(color),
        );
    }
    let mut axis = div().relative().w(px(AXIS_W)).h(px(PLOT_H));
    for (y, label, strong) in ticks {
        let y = y.clamp(0.0, PLOT_H - 1.0);
        area = area.child(
            div()
                .absolute()
                .top(px(y))
                .left_0()
                .right_0()
                .h(px(if strong { 2.0 } else { 1.0 }))
                .bg(if strong { alpha(theme.foreground, 0.35) } else { line }),
        );
        axis = axis.child(
            div()
                .absolute()
                .top(px((y - 8.0).clamp(0.0, PLOT_H - 16.0)))
                .right_0()
                .pr_2()
                .text_xs()
                .text_color(muted)
                .child(label),
        );
    }
    area = area.child(div().h_flex().w_full().h(px(PLOT_H)).children(columns));
    for (y, color, label) in overlays {
        let y = y.clamp(0.0, PLOT_H - 2.0);
        area = area.child(
            div()
                .absolute()
                .top(px(y))
                .left_0()
                .right_0()
                .h(px(1.))
                .bg(alpha(color, 0.7)),
        );
        if let Some(text) = label {
            area = area.child(
                div()
                    .absolute()
                    .top(px((y - 17.0).max(0.0)))
                    .right(px(6.))
                    .text_xs()
                    .text_color(color)
                    .child(text),
            );
        }
    }
    div()
        .v_flex()
        .gap_1()
        .child(div().h_flex().child(axis).child(area))
        .child(
            div()
                .h_flex()
                .child(div().w(px(AXIS_W)))
                .child(
                    div()
                        .h_flex()
                        .flex_1()
                        .justify_between()
                        .text_xs()
                        .text_color(muted)
                        .children(x_labels),
                ),
        )
}

/// Graph frame with evenly spaced value labels (first label at the top).
/// `limit` draws a green line at that height (px from the top).
fn framed<I, E>(
    y_labels: Vec<String>,
    columns: I,
    x_labels: Vec<String>,
    limit: Option<f32>,
    cx: &App,
) -> impl IntoElement
where
    I: IntoIterator<Item = E>,
    E: IntoElement,
{
    let divisions = y_labels.len().saturating_sub(1).max(1);
    let ticks = y_labels
        .into_iter()
        .enumerate()
        .map(|(i, label)| ((PLOT_H - 1.0) * i as f32 / divisions as f32, label, false))
        .collect();
    let overlays = limit.map(|y| vec![(y, green(), None)]).unwrap_or_default();
    framed_ticks(ticks, Vec::new(), columns, overlays, x_labels, cx)
}

fn bar_a(height: f32, color: Hsla, opacity: f32) -> impl IntoElement {
    div()
        .w_full()
        .h(px(height))
        .rounded_sm()
        .bg(alpha(color, opacity))
}

fn flow_color(flow: Flow) -> Hsla {
    match flow {
        Flow::Charging => blue(),
        Flow::Holding => green(),
        Flow::Battery => amber(),
    }
}

/// Reading at time `t`, joined between neighbouring points that are at most
/// `max_gap` seconds apart. Longer gaps stay empty (dashboard was closed).
fn value_at(pts: &[Pt], t: u64, max_gap: u64, pick: impl Fn(&Pt) -> f32) -> Option<f32> {
    let i = pts.partition_point(|p| p.t <= t);
    let before = i.checked_sub(1).map(|j| &pts[j]);
    let after = pts.get(i);
    match (before, after) {
        (Some(a), Some(b)) if b.t.saturating_sub(a.t) <= max_gap => {
            let span = b.t.saturating_sub(a.t).max(1) as f32;
            let k = (t - a.t) as f32 / span;
            Some(pick(a) + (pick(b) - pick(a)) * k)
        }
        (Some(a), None) if t - a.t <= max_gap => Some(pick(a)),
        (Some(a), Some(_)) if t - a.t <= 15 => Some(pick(a)),
        _ => None,
    }
}

fn flow_at(pts: &[Pt], t: u64) -> Flow {
    let i = pts.partition_point(|p| p.t <= t);
    i.checked_sub(1)
        .map(|j| pts[j].flow)
        .or_else(|| pts.first().map(|p| p.flow))
        .unwrap_or(Flow::Holding)
}

fn fmt_ago(secs: u64) -> String {
    let minutes = (secs as f64 / 60.0).round() as u64;
    if minutes < 90 {
        format!("{minutes} min ago")
    } else {
        let (h, m) = (minutes / 60, minutes % 60);
        if m < 5 {
            format!("{h} h ago")
        } else {
            format!("{h} h {m} min ago")
        }
    }
}

fn nice_watts(v: f32) -> f32 {
    if v < 0.5 {
        0.0
    } else {
        ((v * 1.15 / 5.0).ceil() * 5.0).max(5.0)
    }
}

fn labels(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

// ---------------------------------------------------------------- the card

impl Dashboard {
    /// Called after every snapshot update; keeps at most one sample a minute.
    pub(super) fn record_sample(&mut self) {
        let Some(pct) = self.snapshot.capacity else {
            return;
        };
        // Skip readings with no usable power number, and 0 W while on battery
        // (usually a not-yet-reported value), so they aren't drawn as "holding".
        let Some(watts) = self.snapshot.watts_val else {
            return;
        };
        if !self.snapshot.on_ac && watts < 0.5 {
            return;
        }
        let flow = flow_of(
            self.snapshot.on_ac,
            &self.snapshot.status,
            self.snapshot.watts_val,
        );
        // Every reading (about one per 5 s) goes into the live buffer that
        // feeds the smooth graphs, so they fill up within seconds of opening.
        let stamp = now_secs();
        if self.live.last().is_none_or(|last| stamp > last.t) {
            let signed_watts = match flow {
                Flow::Charging => watts as f32,
                Flow::Holding => 0.0,
                Flow::Battery => -(watts as f32),
            };
            self.live.push(Pt {
                t: stamp,
                watts: signed_watts,
                pct: f32::from(pct),
                flow,
            });
            if self.live.len() > LIVE_MAX {
                let extra = self.live.len() - LIVE_MAX;
                self.live.drain(..extra);
            }
        }
        // With all-day recording on and the tray running, the tray saves the
        // minute samples. The dashboard only re-reads the files now and then.
        if hp_charge_limit_desktop::recorder::tray_is_recording() {
            DEFERRED.store(true, Ordering::Relaxed);
            self.acc = Accum::default();
            if stamp >= LAST_RELOAD.load(Ordering::Relaxed) + 20 {
                LAST_RELOAD.store(stamp, Ordering::Relaxed);
                self.history = read_history(false);
                self.days = load_days();
            }
            return;
        }
        if DEFERRED.swap(false, Ordering::Relaxed) {
            // The tray stopped recording: pick up what it saved, then carry on.
            self.history = read_history(false);
            self.days = load_days();
        }
        // Average every reading of the minute so short spikes (gaming) count.
        let watts = watts as f32;
        self.acc.sum += watts;
        self.acc.n += 1;
        self.acc.peak = self.acc.peak.max(watts);
        let now = now_secs();
        if self
            .history
            .last()
            .is_some_and(|last| now < last.t + SAMPLE_EVERY)
        {
            return;
        }
        let sample = Sample {
            t: now,
            watts: self.acc.sum / self.acc.n as f32,
            peak: self.acc.peak,
            pct,
            flow,
        };
        self.acc = Accum::default();
        let previous = self.history.last().map(|last| last.flow);
        let previous_t = self.history.last().map(|last| last.t);
        self.history.push(sample);
        append_sample(&sample);
        if self.history.len() > MAX_SAMPLES {
            let extra = self.history.len() - MAX_SAMPLES;
            self.history.drain(..extra);
        }
        self.update_day(&sample, previous, previous_t);
    }

    /// Adds the time since the last reading (1 to 3 minutes) to today's totals
    /// and saves them.
    fn update_day(&mut self, sample: &Sample, previous: Option<Flow>, previous_t: Option<u64>) {
        let minutes = hp_charge_limit_desktop::recorder::minutes_since(previous_t, sample.t);
        let hours = minutes as f32 / 60.0;
        let day = local_day(sample.t);
        if self.days.last().is_none_or(|d| d.day != day) {
            self.days.push(Day {
                day,
                ..Day::default()
            });
            if self.days.len() > MAX_DAYS {
                let extra = self.days.len() - MAX_DAYS;
                self.days.drain(..extra);
            }
        }
        let Some(today) = self.days.last_mut() else {
            return;
        };
        match sample.flow {
            Flow::Charging => {
                today.charge_min += minutes;
                today.wh_in += sample.watts * hours;
                if previous != Some(Flow::Charging) {
                    today.sessions += 1;
                }
            }
            Flow::Holding => today.hold_min += minutes,
            Flow::Battery => {
                today.batt_min += minutes;
                today.wh_out += sample.watts * hours;
            }
        }
        if sample.pct > 90 {
            today.high_min += minutes;
        }
        if sample.pct <= 20 {
            today.deep_min += minutes;
        }
        if let Some(health) = self.snapshot.health_val {
            today.health = health as f32;
        }
        save_days(&self.days);
    }

    /// Minute history plus the live readings from `since` on, oldest first.
    fn series_since(&self, since: u64) -> Vec<Pt> {
        let first_live = self.live.first().map_or(u64::MAX, |p| p.t);
        let mut out: Vec<Pt> = self
            .history
            .iter()
            .filter(|s| s.t < first_live && s.t >= since)
            .map(|s| Pt {
                t: s.t,
                watts: signed(s),
                pct: f32::from(s.pct),
                flow: s.flow,
            })
            .collect();
        out.extend(self.live.iter().filter(|p| p.t >= since).copied());
        out
    }

    pub(super) fn band(&self) -> (u8, u8) {
        self.current_settings()
            .map_or((75, 80), |c| (c.start, c.stop))
    }

    /// Full-charge capacity in Wh, worked out from the live energy reading.
    fn full_wh(&self) -> Option<f64> {
        match (self.snapshot.energy_wh, self.snapshot.capacity) {
            (Some(wh), Some(p)) if p >= 20 => Some(wh / (f64::from(p) / 100.0)),
            _ => None,
        }
    }

    /// Label and value for the cycle tile. A real count from the battery is
    /// shown when the laptop reports one. HP firmware often reports 0, so
    /// otherwise the app counts for itself: total energy taken out of the
    /// battery while the dashboard was open, divided by the full capacity.
    pub(super) fn cycle_count_display(&self) -> (&'static str, String) {
        if let Ok(cycles) = self.snapshot.cycles.trim().parse::<u32>() {
            if cycles > 0 {
                return ("Cycle count", cycles.to_string());
            }
        }
        match self.full_wh() {
            Some(full) if full > 1.0 => {
                let out: f32 = self.days.iter().map(|d| d.wh_out).sum();
                let cycles = f64::from(out) / full;
                let text = if cycles < 10.0 {
                    format!("{cycles:.2}")
                } else {
                    format!("{cycles:.1}")
                };
                ("Cycles used (app)", text)
            }
            _ => ("Cycle count", "Not reported".into()),
        }
    }

    fn eta(&self) -> (&'static str, String) {
        let s = &self.snapshot;
        let target = if s.bypass {
            100.0
        } else {
            f64::from(self.band().1)
        };
        let (Some(pct), Some(watts), Some(wh)) = (s.capacity, s.watts_val, s.energy_wh) else {
            return ("Time to limit", "—".into());
        };
        let pct = f64::from(pct);
        match flow_of(s.on_ac, &s.status, s.watts_val) {
            Flow::Battery if watts > 0.5 => ("Time left", fmt_hours(wh / watts)),
            Flow::Battery => ("Time left", "—".into()),
            Flow::Holding => ("Time to limit", "Holding".into()),
            Flow::Charging if pct >= target => ("Time to limit", "Reached".into()),
            Flow::Charging if pct > 0.0 => {
                let full = wh / (pct / 100.0);
                (
                    "Time to limit",
                    fmt_hours((target - pct) / 100.0 * full / watts),
                )
            }
            Flow::Charging => ("Time to limit", "—".into()),
        }
    }

    fn tile_row(items: &[(&'static str, String)], cx: &App) -> impl IntoElement {
        div().h_flex().gap_3().children(
            items
                .iter()
                .map(|(label, value)| Self::metric(*label, value.clone(), cx)),
        )
    }

    /// Four tiles in one row, or two rows of two in a narrow window.
    fn tiles(items: [(&'static str, String); 4], compact: bool, cx: &App) -> impl IntoElement {
        div()
            .v_flex()
            .gap_3()
            .when(!compact, |this| this.child(Self::tile_row(&items, cx)))
            .when(compact, |this| {
                this.child(Self::tile_row(&items[..2], cx))
                    .child(Self::tile_row(&items[2..], cx))
            })
    }

    fn tab_button(
        &self,
        id: &'static str,
        label: &'static str,
        index: u8,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // A flat tab drawn in the theme's colours: the open one has an accent underline, accent text and a faint accent tint.
        let on = self.insight_tab == index;
        let accent = blue();
        let muted = cx.theme().muted_foreground;
        let hover_bg = alpha(cx.theme().muted, 0.6);
        div()
            .id(id)
            .px_3()
            .py_2()
            .border_b_2()
            .border_color(if on { accent } else { hsla(0.0, 0.0, 0.0, 0.0) })
            .cursor_pointer()
            .whitespace_nowrap()
            .text_color(if on { accent } else { muted })
            .when(on, |this| this.bg(alpha(accent, 0.12)))
            .when(!on, |this| this.hover(move |style| style.bg(hover_bg)))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.insight_tab = index;
                cx.notify();
            }))
            .child(label)
    }

    /// Bar of 100 slices: filled up to the current charge, with the resume and
    /// stop markers taller and the holding band tinted green.
    fn band_bar(&self, cx: &App) -> impl IntoElement {
        let (start, stop) = self.band();
        let filled = self.snapshot.capacity.unwrap_or(0);
        let theme = cx.theme();
        let (primary, muted, foreground, muted_text) = (
            blue(),
            theme.muted,
            theme.foreground,
            theme.muted_foreground,
        );
        let slices = (0..100_u8).map(move |i| {
            let marker = i == start || i == stop;
            let color = if marker {
                foreground
            } else if i < filled {
                primary
            } else if i > start && i < stop {
                alpha(green(), 0.5)
            } else {
                muted
            };
            div()
                .flex_1()
                .h(px(if marker { 16.0 } else { 8.0 }))
                .bg(color)
        });
        div()
            .v_flex()
            .gap_2()
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted_text)
                    .child("Charge band")
                    .child(format!("Holds between {start}% and {stop}%")),
            )
            .child(div().h_flex().items_center().w_full().children(slices))
            .child(caption(format!("Resume at {start}%  ·  Stop at {stop}%"), cx))
    }

    pub(super) fn insights_card(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.snapshot;
        let (eta_label, eta_value) = self.eta();
        let stress = match s.capacity {
            None => "—",
            Some(p) if p <= 80 => "Low",
            Some(p) if p <= 90 => "Medium",
            Some(_) => "High",
        };
        let tiles = [
            ("Power now", s.watts.clone()),
            ("Voltage", s.voltage.clone()),
            ("Battery stress", stress.to_string()),
            (eta_label, eta_value),
        ];
        let border = cx.theme().border;
        let card_bg = alpha(cx.theme().muted, 0.3);
        div()
            .v_flex()
            .gap_3()
            .p_5()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(card_bg)
            .when(compact, |this| this.p_4())
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("INSIGHTS"))
            .child(self.band_bar(cx))
            .child(Self::tiles(tiles, compact, cx))
            .child(
                div()
                    .h_flex()
                    .gap_1()
                    .flex_wrap()
                    .p_1()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(alpha(cx.theme().muted, 0.5))
                    .child(self.tab_button("tab-power", "Power", 0, cx))
                    .child(self.tab_button("tab-charge", "Charge level", 2, cx))
                    .child(self.tab_button("tab-voltage", "Voltage vs charge", 1, cx))
                    .child(self.tab_button("tab-health", "Health", 3, cx)),
            )
            .child(match self.insight_tab {
                0 => self.power_chart(cx).into_any_element(),
                1 => self.voltage_chart(cx).into_any_element(),
                2 => self.charge_chart(cx).into_any_element(),
                _ => self.health_tab(compact, cx).into_any_element(),
            })
    }

    /// Smooth power graph. The time axis grows from 10 minutes up to 2 hours as
    /// readings arrive, so it is never an empty box.
    fn power_chart(&self, cx: &App) -> impl IntoElement {
        let now = now_secs();
        let pts = self.series_since(now.saturating_sub(2 * 3600 + 600));
        let first = pts.first().map_or(now, |p| p.t);
        let span = now.saturating_sub(first).clamp(10 * 60, 2 * 3600);
        let start = now - span;
        let values: Vec<Option<f32>> = (0..BARS)
            .map(|k| {
                let t = start + span * (2 * k as u64 + 1) / (2 * BARS as u64);
                value_at(&pts, t, 180, |p| p.watts)
            })
            .collect();
        let visible: Vec<&Pt> = pts.iter().filter(|p| p.t >= start).collect();
        let peak_in = visible.iter().fold(0.0_f32, |m, p| m.max(p.watts));
        let peak_out = visible.iter().fold(0.0_f32, |m, p| m.max(-p.watts));
        let avg_out = {
            let used: Vec<f32> = visible.iter().filter(|p| p.watts < -0.5).map(|p| -p.watts).collect();
            (!used.is_empty()).then(|| used.iter().sum::<f32>() / used.len() as f32)
        };
        let net_wh: f32 = visible
            .windows(2)
            .map(|w| {
                let dt = (w[1].t.saturating_sub(w[0].t)).min(180) as f32 / 3600.0;
                w[0].watts * dt
            })
            .sum();

        // Height split: above the zero line for charging, below it for use.
        let mut top = nice_watts(peak_in);
        let mut bottom = nice_watts(peak_out);
        let (zero_y, per_watt) = if top == 0.0 && bottom == 0.0 {
            top = 10.0;
            bottom = 10.0;
            (PLOT_H / 2.0, PLOT_H / 20.0)
        } else if top == 0.0 {
            (PLOT_H * 0.14, PLOT_H * 0.86 / bottom)
        } else if bottom == 0.0 {
            (PLOT_H * 0.86, PLOT_H * 0.86 / top)
        } else {
            let per = PLOT_H / (top + bottom);
            (top * per, per)
        };
        let up_h = zero_y;
        let down_h = PLOT_H - zero_y;
        let gap_color = cx.theme().muted_foreground;
        let columns = values.into_iter().map(move |v| {
            let (up, down) = match v {
                Some(w) if w > 0.5 => (Some(bar_a((w * per_watt).clamp(3.0, up_h), blue(), 0.88)), None),
                Some(w) if w < -0.5 => (None, Some(bar_a((-w * per_watt).clamp(3.0, down_h), amber(), 0.88))),
                Some(_) => (Some(bar_a(2.0, green(), 0.88)), None),
                None => (Some(bar_a(2.0, gap_color, 0.45)), None),
            };
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .px_0p5()
                .child(
                    div()
                        .h(px(up_h))
                        .w_full()
                        .v_flex()
                        .justify_end()
                        .when_some(up, |this, b| this.child(b)),
                )
                .child(
                    div()
                        .h(px(down_h))
                        .w_full()
                        .v_flex()
                        .when_some(down, |this, b| this.child(b)),
                )
        });

        let mut ticks: Vec<(f32, String, bool)> = Vec::new();
        if top > 0.0 {
            ticks.push((zero_y - top * per_watt, format!("+{} W", top as i32), false));
            if top >= 20.0 {
                ticks.push((zero_y - top * per_watt / 2.0, format!("+{} W", (top / 2.0) as i32), false));
            }
        }
        ticks.push((zero_y, "0 W".to_string(), true));
        if bottom > 0.0 {
            if bottom >= 20.0 {
                ticks.push((zero_y + bottom * per_watt / 2.0, format!("−{} W", (bottom / 2.0) as i32), false));
            }
            ticks.push((zero_y + bottom * per_watt, format!("−{} W", bottom as i32), false));
        }
        let bands = vec![
            (0.0, zero_y, alpha(blue(), 0.05)),
            (zero_y, PLOT_H, alpha(amber(), 0.05)),
        ];

        let current_flow = flow_of(
            self.snapshot.on_ac,
            &self.snapshot.status,
            self.snapshot.watts_val,
        );
        let headline = match current_flow {
            Flow::Charging => format!("Charging at {}", self.snapshot.watts),
            Flow::Holding => "Holding at the limit · 0 W".to_string(),
            Flow::Battery => format!("Using {} from the battery", self.snapshot.watts),
        };
        let note = if visible.len() < 6 {
            "Just started. The graph fills in as readings arrive (one every 5 seconds)."
        } else {
            "Blue above the line = battery is charging. Orange below the line = laptop is running on the battery. Taller means more watts. Grey dots on the line = no readings were taken then."
        };
        div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip(headline, flow_color(current_flow), cx))
                    .when_some(avg_out, |this, avg| {
                        this.child(chip(format!("Average use: {avg:.1} W"), amber(), cx))
                    })
                    .when(peak_out > 0.5, |this| {
                        this.child(chip(format!("Peak use: {peak_out:.1} W"), cx.theme().muted_foreground, cx))
                    })
                    .when(peak_in > 0.5, |this| {
                        this.child(chip(format!("Peak charge: {peak_in:.1} W"), blue(), cx))
                    })
                    .when(!visible.is_empty(), |this| {
                        this.child(chip(
                            format!("Net energy: {net_wh:+.1} Wh"),
                            cx.theme().muted_foreground,
                            cx,
                        ))
                    }),
            )
            .child(framed_ticks(
                ticks,
                bands,
                columns,
                Vec::new(),
                vec![fmt_ago(span), fmt_ago(span / 2), "Now".to_string()],
                cx,
            ))
            .child(caption(note.into(), cx))
    }

    fn voltage_chart(&self, cx: &App) -> impl IntoElement {
        let (start, stop) = self.band();
        let current = self.snapshot.capacity;
        // Number of cells in the pack, estimated from the live voltage.
        let cells = match (self.snapshot.volts_val, current) {
            (Some(v), Some(p)) => (v / f64::from(cell_voltage(f32::from(p))))
                .round()
                .clamp(1.0, 6.0) as f32,
            _ => 3.0,
        };
        let usable = PLOT_H - 10.0;
        let foreground = cx.theme().foreground;
        let columns = (0..=100_u8).map(move |pct| {
            let volts = cell_voltage(f32::from(pct));
            let height = ((volts - 3.0) / 1.2 * usable).clamp(3.0, usable);
            let here = current == Some(pct);
            let (color, fill) = if here {
                (foreground, 0.6)
            } else if pct > stop {
                (amber(), 0.4)
            } else if pct >= start {
                (green(), 0.55)
            } else {
                (blue(), 0.35)
            };
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .h(px(PLOT_H))
                .justify_end()
                .when(here, |this| {
                    this.child(
                        div()
                            .h_flex()
                            .justify_center()
                            .child(div().size_2().rounded_full().bg(foreground)),
                    )
                })
                .child(area_column(height, color, fill, true))
        });
        let y = vec![
            format!("{:.1} V", 4.2 * cells),
            format!("{:.1} V", 3.6 * cells),
            format!("{:.1} V", 3.0 * cells),
        ];
        let here = match current {
            Some(p) => format!("You are here: {p}% · {}", self.snapshot.voltage),
            None => "Charge level unavailable".to_string(),
        };
        div()
            .v_flex()
            .gap_3()
            .child(framed(
                y,
                columns,
                labels(&["0%", "25%", "50%", "75%", "100%"]),
                None,
                cx,
            ))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip(here, foreground, cx))
                    .child(chip(format!("Your {start}–{stop}% band"), green(), cx))
                    .child(chip("Above the limit: more wear".into(), amber(), cx)),
            )
            .child(caption(
                "Typical curve, not measured on your battery. Higher voltage means more wear on the cells, so stopping near 80% helps."
                    .into(),
                cx,
            ))
    }

    /// Smooth charge-level graph. The height range zooms to where the charge
    /// has actually been (plus your stop limit), so changes are easy to see.
    fn charge_chart(&self, cx: &App) -> impl IntoElement {
        let (start_pct, stop_pct) = self.band();
        let now = now_secs();
        let pts = self.series_since(now.saturating_sub(24 * 3600 + 900));
        let first = pts.first().map_or(now, |p| p.t);
        let span = now.saturating_sub(first).clamp(30 * 60, 24 * 3600);
        let begin = now - span;
        let times: Vec<u64> = (0..AREA)
            .map(|k| begin + span * (2 * k as u64 + 1) / (2 * AREA as u64))
            .collect();
        // Bars with a real reading are solid. Stretches when the dashboard was
        // closed are bridged with faded bars so the graph is still readable.
        let values: Vec<Option<(f32, bool)>> = times
            .iter()
            .map(|t| {
                value_at(&pts, *t, 900, |p| p.pct)
                    .map(|v| (v, true))
                    .or_else(|| value_at(&pts, *t, 24 * 3600, |p| p.pct).map(|v| (v, false)))
            })
            .collect();
        let has_gap = values.iter().flatten().any(|(_, real)| !*real);
        let seen: Vec<f32> = values.iter().flatten().map(|(v, _)| *v).collect();
        let lo_seen = seen.iter().copied().fold(100.0_f32, f32::min);
        let hi_seen = seen.iter().copied().fold(0.0_f32, f32::max);
        let (lo_seen, hi_seen) = if seen.is_empty() {
            let c = self.snapshot.capacity.map_or(50.0, f32::from);
            (c, c)
        } else {
            (lo_seen, hi_seen)
        };
        let stop = f32::from(stop_pct);
        let start = f32::from(start_pct);
        let mut lo = (((lo_seen.min(start) - 5.0) / 5.0).floor() * 5.0).clamp(0.0, 95.0);
        let mut hi = (((hi_seen.max(stop) + 5.0) / 5.0).ceil() * 5.0).clamp(5.0, 100.0);
        if hi - lo < 25.0 {
            hi = (lo + 25.0).min(100.0);
            lo = (hi - 25.0).max(0.0);
        }
        let range = hi - lo;
        let y_of = move |pct: f32| PLOT_H * (1.0 - (pct - lo) / range);

        let flows: Vec<Flow> = times.iter().map(|t| flow_at(&pts, *t)).collect();
        // How long the battery spent charging, holding and on battery in this view (only stretches with a real reading).
        let mut secs = [0u64; 3];
        for (v, f) in values.iter().zip(flows.iter()) {
            if matches!(v, Some((_, true))) {
                let k = match f {
                    Flow::Charging => 0,
                    Flow::Holding => 1,
                    Flow::Battery => 2,
                };
                secs[k] += span / AREA as u64;
            }
        }
        let accent = blue();
        let last = values.len().saturating_sub(1);
        // One calm line in the theme colour: bright where the level was measured, dim where it was estimated (app closed).
        // A dot marks "now" at the right end.
        let columns = values.into_iter().enumerate().map(move |(i, value)| {
            let col = value.map(|(p, real)| {
                let h = ((p - lo) / range * PLOT_H).clamp(3.0, PLOT_H);
                if real {
                    area_column(h, accent, 0.18, true).into_any_element()
                } else {
                    area_column(h, alpha(accent, 0.35), 0.06, true).into_any_element()
                }
            });
            let dot = (i == last && value.is_some())
                .then(|| div().h_flex().justify_center().child(div().size_2().rounded_full().bg(accent)));
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .h(px(PLOT_H))
                .justify_end()
                .when_some(dot, |this, d| this.child(d))
                .when_some(col, |this, c| this.child(c))
        });

        let step = if range <= 60.0 { 10.0 } else { 20.0 };
        let mut ticks = Vec::new();
        let mut v = (lo / step).ceil() * step;
        while v <= hi + 0.01 {
            ticks.push((y_of(v), format!("{}%", v as i32), false));
            v += step;
        }
        let bands = vec![(y_of(stop), y_of(start), alpha(green(), 0.10))];
        let overlays = vec![(y_of(stop), green(), Some(format!("{stop_pct}% limit")))];

        let current = self.snapshot.capacity;
        let current_text = current.map_or_else(
            || "Charge level unavailable".to_string(),
            |p| format!("Now: {p}%"),
        );
        let note = if seen.len() < 6 {
            "Just started. The graph fills in as readings arrive."
        } else if has_gap {
            "Your battery level over time. The shaded zone is your limit band: charging stops at the top and starts again at the bottom. Dimmer parts were estimated while the app was closed."
        } else {
            "Your battery level over time. The shaded zone is your limit band: charging stops at the top and starts again at the bottom."
        };
        let spent = |s: u64| fmt_hours(s as f64 / 3600.0);
        div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip(current_text, cx.theme().foreground, cx))
                    .child(chip(format!("Limit band {start_pct}–{stop_pct}%"), green(), cx)),
            )
            .child(framed_ticks(
                ticks,
                bands,
                columns,
                overlays,
                vec![fmt_ago(span), fmt_ago(span / 2), "Now".to_string()],
                cx,
            ))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .when(secs[0] > 0, |this| this.child(chip(format!("Charging {}", spent(secs[0])), blue(), cx)))
                    .when(secs[1] > 0, |this| this.child(chip(format!("Holding {}", spent(secs[1])), green(), cx)))
                    .when(secs[2] > 0, |this| this.child(chip(format!("On battery {}", spent(secs[2])), amber(), cx))),
            )
            .child(caption(note.into(), cx))
    }

    /// One Health tab: today's score and how the day was spent, then energy,
    /// wear and the two history graphs.
    fn health_tab(&self, compact: bool, cx: &App) -> impl IntoElement {
        div()
            .v_flex()
            .gap_3()
            .child(self.wellbeing_tab(compact, cx))
            .child(self.usage_tab(compact, cx))
    }

    /// Score for today and how the day was spent.
    fn wellbeing_tab(&self, compact: bool, cx: &App) -> impl IntoElement {
        let today_index = local_day(now_secs());
        let find = |day: u32| self.days.iter().rev().find(|d| d.day == day).copied();
        let today = find(today_index).unwrap_or_default();
        let score = day_score(&today);
        let (label, color) = score.map_or(("Collecting…", self.snapshot_color(cx)), score_look);
        let tracked = today.charge_min + today.hold_min + today.batt_min;

        let tip = match score {
            None => "Keep the dashboard open for a few minutes and today's score appears here.".to_string(),
            Some(_) if today.high_min >= 30 => format!(
                "{} above 90% today. Keep the charge limit on, or unplug a little earlier.",
                fmt_minutes(today.high_min)
            ),
            Some(_) if today.deep_min >= 10 => format!(
                "{} at or below 20% today. Plugging in a bit sooner is gentler on the battery.",
                fmt_minutes(today.deep_min)
            ),
            Some(_) if today.sessions > 5 => {
                "Many short charge sessions today. Fewer, longer ones are easier on the battery.".to_string()
            }
            Some(_) => "Nice day. The battery stayed in its comfortable range.".to_string(),
        };

        // Streak of days in the comfort zone (score 80 or more).
        let mut streak = 0_u32;
        let mut day = if score.is_some() { today_index } else { today_index.saturating_sub(1) };
        while let Some(sc) = find(day).as_ref().and_then(day_score) {
            if sc < 80 {
                break;
            }
            streak += 1;
            if day == 0 {
                break;
            }
            day -= 1;
        }

        let ring = ProgressCircle::new("wellbeing-score")
            .value(score.unwrap_or(0) as f32)
            .with_size(px(120.))
            .color(color)
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(score.map_or_else(|| "—".to_string(), |v| v.to_string())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("out of 100"),
                    ),
            );
        let summary = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Today's battery wellbeing · 100 = as gentle as it gets"),
            )
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(label),
            )
            .child(caption(tip, cx))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip(
                        format!("Comfort streak: {streak} day{}", if streak == 1 { "" } else { "s" }),
                        green(),
                        cx,
                    )),
            );

        // How the day was spent: one bar split in three.
        let share = |minutes: u32| -> f32 {
            if tracked == 0 { 0.0 } else { minutes as f32 / tracked as f32 }
        };
        let segment = |minutes: u32, c: Hsla| {
            (minutes > 0).then(|| div().h(px(14.)).w(relative(share(minutes))).bg(alpha(c, 0.9)))
        };
        let spent = div()
            .h_flex()
            .w_full()
            .h(px(14.))
            .rounded_full()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .when_some(segment(today.batt_min, amber()), |this, e| this.child(e))
            .when_some(segment(today.charge_min, blue()), |this, e| this.child(e))
            .when_some(segment(today.hold_min, green()), |this, e| this.child(e));

        let tiles = [
            ("On battery", fmt_minutes(today.batt_min)),
            ("Charging", fmt_minutes(today.charge_min)),
            ("Holding at limit", fmt_minutes(today.hold_min)),
            ("Charge sessions", today.sessions.to_string()),
        ];

        let heading = |text: &'static str| {
            div().font_weight(FontWeight::SEMIBOLD).text_sm().child(text)
        };

        div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .gap_5()
                    .items_center()
                    .when(compact, |this| this.flex_col().items_stretch())
                    .child(div().flex_shrink_0().child(ring))
                    .child(summary),
            )
            .child(heading("How today was spent"))
            .child(spent)
            .child(Self::tiles(tiles, compact, cx))
    }

    fn snapshot_color(&self, cx: &App) -> Hsla {
        cx.theme().muted_foreground
    }

    /// Today's totals, battery health numbers, a 14-day usage graph and a
    /// 60-day health trend.
    fn usage_tab(&self, compact: bool, cx: &App) -> impl IntoElement {
        const DAYS_SHOWN: usize = 14;
        const HEALTH_DAYS: usize = 60;
        let s = &self.snapshot;
        let today_index = local_day(now_secs());
        let today = self
            .days
            .iter()
            .rev()
            .find(|d| d.day == today_index)
            .copied()
            .unwrap_or_default();

        // Capacity numbers are estimates from the live energy reading and health.
        let full = match (s.energy_wh, s.capacity) {
            (Some(wh), Some(p)) if p >= 20 => Some(wh / (f64::from(p) / 100.0)),
            _ => None,
        };
        let design = match (full, s.health_val) {
            (Some(f), Some(h)) if h > 1.0 => Some(f / (h / 100.0)),
            _ => None,
        };
        let wh_text = |v: Option<f64>| v.map_or_else(|| "—".to_string(), |v| format!("{v:.1} Wh"));
        let energy = [
            ("Energy in", format!("{:.1} Wh", today.wh_in)),
            ("Energy out", format!("{:.1} Wh", today.wh_out)),
            ("Full charge ≈", wh_text(full)),
            ("Design ≈", wh_text(design)),
        ];
        let wear = s
            .health_val
            .map_or_else(|| "—".to_string(), |h| format!("{:.1}%", 100.0 - h));
        let (cycle_label, cycle_value) = self.cycle_count_display();

        // Last 14 days, stacked: charging, holding at the limit, on battery.
        let rows: Vec<Option<Day>> = (0..DAYS_SHOWN)
            .map(|i| {
                let day = today_index.saturating_sub((DAYS_SHOWN - 1 - i) as u32);
                self.days.iter().find(|d| d.day == day).copied()
            })
            .collect();
        let max_minutes = rows
            .iter()
            .flatten()
            .map(|d| d.charge_min + d.hold_min + d.batt_min)
            .max()
            .unwrap_or(0);
        let max_hours = (max_minutes as f32 / 60.0).ceil().max(4.0);
        let per_minute = PLOT_H / (max_hours * 60.0);
        let usage_columns = rows.into_iter().map(move |day| {
            let segment = |minutes: u32, color: Hsla| {
                (minutes > 0).then(|| {
                    div()
                        .w_full()
                        .h(px((minutes as f32 * per_minute).max(1.0)))
                        .bg(alpha(color, 0.85))
                })
            };
            let (charge, hold, battery) =
                day.map_or((0, 0, 0), |d| (d.charge_min, d.hold_min, d.batt_min));
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .h(px(PLOT_H))
                .justify_end()
                .px_1()
                .when_some(segment(battery, amber()), |this, e| this.child(e))
                .when_some(segment(hold, green()), |this, e| this.child(e))
                .when_some(segment(charge, blue()), |this, e| this.child(e))
        });
        let usage_y = vec![
            format!("{} h", max_hours as i32),
            format!("{:.0} h", max_hours / 2.0),
            "0 h".to_string(),
        ];
        let usage_x = vec![
            weekday(today_index.saturating_sub((DAYS_SHOWN - 1) as u32)).to_string(),
            weekday(today_index.saturating_sub((DAYS_SHOWN / 2) as u32)).to_string(),
            "Today".to_string(),
        ];

        // Health trend: one value per day, last 60 days.
        let health: Vec<Option<f32>> = (0..HEALTH_DAYS)
            .map(|i| {
                let day = today_index.saturating_sub((HEALTH_DAYS - 1 - i) as u32);
                self.days
                    .iter()
                    .find(|d| d.day == day)
                    .map(|d| d.health)
                    .filter(|h| *h > 0.0)
            })
            .collect();
        let lowest = health.iter().flatten().fold(100.0_f32, |m, v| m.min(*v));
        let low = (((lowest - 3.0) / 10.0).floor() * 10.0).clamp(0.0, 90.0);
        let span = 100.0 - low;
        let health_columns = health.into_iter().map(move |value| {
            let column = value.map(|h| {
                area_column(((h - low) / span * PLOT_H).clamp(3.0, PLOT_H), green(), 0.4, true)
            });
            div()
                .v_flex()
                .flex_1()
                .min_w_0()
                .h(px(PLOT_H))
                .justify_end()
                .when_some(column, |this, e| this.child(e))
        });
        let health_y = vec![
            "100%".to_string(),
            format!("{:.0}%", low + span / 2.0),
            format!("{low:.0}%"),
        ];
        let heading = |text: &'static str| {
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_sm()
                .child(text)
        };

        div()
            .v_flex()
            .gap_3()
            .child(heading("Energy and wear"))
            .child(Self::tiles(energy, compact, cx))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip(format!("Health {}", s.health), green(), cx))
                    .child(chip(format!("Wear {wear}"), amber(), cx))
                    .child(chip(
                        format!("{cycle_label} {cycle_value}"),
                        blue(),
                        cx,
                    )),
            )
            .child(heading("Last 14 days"))
            .child(framed(usage_y, usage_columns, usage_x, None, cx))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(chip("Charging".into(), blue(), cx))
                    .child(chip("Holding at limit".into(), green(), cx))
                    .child(chip("On battery".into(), amber(), cx)),
            )
            .child(heading("Battery health, last 60 days"))
            .child(framed(
                health_y,
                health_columns,
                labels(&["60 d ago", "30 d", "Today"]),
                None,
                cx,
            ))
            .child(caption(
                "Usage totals count only while this dashboard is open; the service does not keep a log. If the laptop reports no cycle count, “Cycles used (app)” is worked out from the energy this app has seen leave the battery, so it only grows while the dashboard is open. Days follow your local time. Capacities are estimates from live readings."
                    .into(),
                cx,
            ))
    }
}
