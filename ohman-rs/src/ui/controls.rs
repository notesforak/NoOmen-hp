// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Controls.cs (item 7b): the small controls the pages are built from. This file is what each control KNOWS (its choices, which
// are enabled, what a click or a drag means, how the on-screen flash fades). It has no egui in it, so it builds with the CLI and is
// covered by tests; drawing and pointer events are ui/controls_paint.rs, added with the egui dependency.
//
// PORT-NOTE: `Tracked` (letter-spaced label) and `NavBtn` (icon button) have no state worth a model: the painter draws them from a
// string / an icon path and the page keeps the selected index. `ValueLink`'s popup is an egui popup in the painter; the model holds
// the items, the index and the editable flag.

use crate::lighting::Rgb;
use crate::ui::theme;

// ---------------------------------------------------------------- StripPicker
/// A strip of colour cells: the hue row, or the shades of one hue. Click or drag to pick.
#[derive(Clone, Debug)]
pub struct StripPicker {
    pub cells: usize,
    pub shade: bool,
    pub hue: f64,
    pub current: Option<Rgb>,
}

impl StripPicker {
    pub const HEIGHT: f64 = 26.0;
    pub const DEFAULT_WIDTH: f64 = 200.0;

    pub fn new(cells: usize, shade: bool) -> StripPicker {
        StripPicker { cells: cells.max(1), shade, hue: 210.0, current: None }
    }

    pub fn color_at(&self, i: usize) -> Rgb {
        if !self.shade {
            return theme::hsl(i as f64 * 360.0 / self.cells as f64, 0.85, 0.55);
        }
        let t = if self.cells <= 1 { 0.0 } else { i as f64 / (self.cells - 1) as f64 };
        theme::hsl(self.hue, 0.28 + t * 0.6, 0.95 - t * 0.76)
    }

    /// The cell that really is the current colour (squared distance <= 1200), for the white ring; None when no cell is close.
    pub fn nearest(&self) -> Option<usize> {
        let cur = self.current?;
        let mut best: Option<usize> = None;
        let mut bd = i64::MAX;
        for i in 0..self.cells {
            let c = self.color_at(i);
            let (dr, dg, db) = (c.r as i64 - cur.r as i64, c.g as i64 - cur.g as i64, c.b as i64 - cur.b as i64);
            let d = dr * dr + dg * dg + db * db;
            if d < bd {
                bd = d;
                best = Some(i);
            }
        }
        if bd <= 1200 { best } else { None }
    }

    /// The cell under x (control-local) in a control `width` wide; clamped to the strip.
    pub fn index_at(&self, x: f64, width: f64) -> usize {
        if width <= 0.0 {
            return 0;
        }
        let i = (x / (width / self.cells as f64)) as i64; // C# (int) cast truncates toward zero
        i.clamp(0, self.cells as i64 - 1) as usize
    }

    /// A click or a drag at x: the colour to hand to `Picked`.
    pub fn pick(&self, x: f64, width: f64) -> Rgb {
        self.color_at(self.index_at(x, width))
    }
}

// ---------------------------------------------------------------- ValueLink
/// A value inside a sentence: the words are the caption and the value is a coloured word that opens a list on click.
#[derive(Clone, Debug)]
pub struct ValueLink {
    pub items: Vec<String>,
    index: usize,
    /// Grey and inert until the row's pencil says otherwise; then the accent, a hand, and a list on click.
    pub editable: bool,
    /// The list is open (the painter's popup).
    pub open: bool,
}

impl ValueLink {
    /// The list's tallest height before it scrolls.
    pub const LIST_MAX_H: f64 = 200.0;

    pub fn new(items: &[&str]) -> ValueLink {
        ValueLink { items: items.iter().map(|s| s.to_string()).collect(), index: 0, editable: false, open: false }
    }
    pub fn index(&self) -> usize {
        self.index
    }
    /// Set from outside (no event). Clamped to the list.
    pub fn set_index(&mut self, i: usize) {
        self.index = i.min(self.items.len().saturating_sub(1));
    }
    pub fn text(&self) -> &str {
        self.items.get(self.index).map(|s| s.as_str()).unwrap_or("")
    }
    /// The word is clicked: the list opens only when editable.
    pub fn click(&mut self) {
        if self.editable {
            self.open = true;
        }
    }
    /// An item of the list is chosen: closes the list; Some(index) when the value changed (raise `Changed`).
    pub fn choose(&mut self, i: usize) -> Option<usize> {
        self.open = false;
        let was = self.index;
        self.set_index(i);
        if self.index != was { Some(self.index) } else { None }
    }
}

// ---------------------------------------------------------------- Seg
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegKind {
    Page,
    Compact,
    Row,
}

/// Sizes of one segment kind, in points (Seg's constructor).
#[derive(Clone, Copy, Debug)]
pub struct SegMetrics {
    pub pad: f64,
    pub radius: f64,
    pub inner: f64,
    pub font: f64,
    pub pad_y: f64,
    pub pad_x: f64,
}

impl SegKind {
    pub fn metrics(self) -> SegMetrics {
        let pad = if self == SegKind::Page { 4.0 } else { 3.0 };
        let radius = match self {
            SegKind::Page => 10.0,
            SegKind::Compact => 9.0,
            SegKind::Row => 8.0,
        };
        let inner = if self == SegKind::Row { 6.0 } else { 7.0 };
        let font = if self == SegKind::Page { 13.5 } else { 12.0 };
        let pad_y = match self {
            SegKind::Page => 9.0,
            SegKind::Compact => 7.0,
            SegKind::Row => 6.0,
        };
        let pad_x = if self == SegKind::Row { 12.0 } else { 6.0 };
        SegMetrics { pad, radius, inner, font, pad_y, pad_x }
    }
    /// Row cells size to their text; the others share the width equally (UniformGrid).
    pub fn uniform(self) -> bool {
        self != SegKind::Row
    }
}

/// A filled segment: labels in a sunken box, the accent pill slides to the selected one.
#[derive(Clone, Debug)]
pub struct Seg {
    pub kind: SegKind,
    pub names: Vec<String>,
    pub tips: Vec<Option<String>>,
    enabled: Vec<bool>,
    why: Vec<Option<String>>,
    sel: Option<usize>,
    /// The pill's animated left edge and width, and the spring velocities (see `theme::spring_step`).
    pub pill_x: f64,
    pub pill_w: f64,
    pub vx: f64,
    pub vw: f64,
    pub pill_visible: bool,
    pub mono: Option<f64>,
}

impl Seg {
    /// Duration of the pill's slide (Glide, 320 ms, spring).
    pub const SLIDE_SECS: f64 = 0.32;

    pub fn new(names: &[&str], tips: &[Option<&str>], kind: SegKind) -> Seg {
        let n = names.len();
        Seg {
            kind,
            names: names.iter().map(|s| s.to_string()).collect(),
            tips: (0..n).map(|i| tips.get(i).copied().flatten().map(|s| s.to_string())).collect(),
            enabled: vec![true; n],
            why: vec![None; n],
            sel: None,
            pill_x: 0.0,
            pill_w: 0.0,
            vx: 0.0,
            vw: 0.0,
            pill_visible: false,
            mono: None,
        }
    }
    pub fn count(&self) -> usize {
        self.names.len()
    }
    pub fn selected(&self) -> Option<usize> {
        self.sel
    }
    pub fn is_enabled(&self, i: usize) -> bool {
        self.enabled.get(i).copied().unwrap_or(false)
    }
    /// The tooltip of a cell: the reason when it is disabled, else its own tip.
    pub fn tip(&self, i: usize) -> Option<&str> {
        if !self.is_enabled(i) { self.why.get(i).and_then(|w| w.as_deref()) } else { self.tips.get(i).and_then(|t| t.as_deref()) }
    }
    /// A choice this hardware cannot make: dimmed (opacity 0.3), not clickable, with the reason on hover.
    pub fn set_enabled(&mut self, i: usize, on: bool, why: &str) {
        if i < self.enabled.len() {
            self.enabled[i] = on;
            self.why[i] = if on { None } else { Some(why.to_string()) };
        }
    }
    pub fn opacity(&self, i: usize) -> f64 {
        if self.is_enabled(i) { 1.0 } else { 0.3 }
    }
    /// Select from outside (no event). `animate` false puts the pill there at once.
    pub fn select(&mut self, i: usize, animate: bool) {
        self.sel = Some(i);
        if !animate {
            self.pill_visible = false; // the painter snaps it to the cell on its next layout
        }
    }
    /// A user click on cell i: Some(i) when it selects and `Picked` fires (not the selected cell, not a disabled one).
    pub fn click(&mut self, i: usize) -> Option<usize> {
        if self.sel == Some(i) || !self.is_enabled(i) || i >= self.count() {
            return None;
        }
        self.select(i, true);
        Some(i)
    }
    /// Cell label colour: white when selected, the hover text when hovered and enabled, else the segment grey.
    pub fn label_color(&self, i: usize, hovered: bool) -> Rgb {
        if self.sel == Some(i) {
            Rgb { r: 255, g: 255, b: 255 }
        } else if hovered && self.is_enabled(i) {
            theme::TEXT
        } else {
            theme::SEG_TEXT
        }
    }
    /// Move the pill one frame towards the selected cell's x/width (control-local, rounded like the C#). The first placement, and
    /// any without animation, snaps.
    pub fn place(&mut self, x: f64, w: f64, dt: f64, animate: bool) {
        let (x, w) = (x.round_ties_even(), w.round_ties_even());
        if !self.pill_visible || !animate {
            self.pill_x = x;
            self.pill_w = w;
            self.vx = 0.0;
            self.vw = 0.0;
            self.pill_visible = true;
            return;
        }
        let w0 = 2.0 * std::f64::consts::PI / Self::SLIDE_SECS;
        theme::spring_step(&mut self.pill_x, &mut self.vx, x, dt, w0, 0.8);
        theme::spring_step(&mut self.pill_w, &mut self.vw, w, dt, w0, 0.8);
    }
}

// ---------------------------------------------------------------- LinkSeg
/// A row of text links; the accent underline slides to the selected one.
#[derive(Clone, Debug)]
pub struct LinkSeg {
    pub names: Vec<String>,
    pub tips: Vec<Option<String>>,
    pub gap: f64,
    pub size: f64,
    pub under: f64,
    off: Vec<bool>,
    why: Vec<Option<String>>,
    sel: Option<usize>,
    pub line_x: f64,
    pub line_w: f64,
    pub vx: f64,
    pub vw: f64,
    pub line_visible: bool,
}

impl LinkSeg {
    pub fn new(names: &[&str], gap: f64, size: f64, under: f64, tips: &[Option<&str>]) -> LinkSeg {
        let n = names.len();
        LinkSeg {
            names: names.iter().map(|s| s.to_string()).collect(),
            tips: (0..n).map(|i| tips.get(i).copied().flatten().map(|s| s.to_string())).collect(),
            gap,
            size,
            under,
            off: vec![false; n],
            why: vec![None; n],
            sel: None,
            line_x: 0.0,
            line_w: 0.0,
            vx: 0.0,
            vw: 0.0,
            line_visible: false,
        }
    }
    pub fn selected(&self) -> Option<usize> {
        self.sel
    }
    pub fn set_text(&mut self, i: usize, t: &str) {
        if let Some(n) = self.names.get_mut(i) {
            if n != t {
                *n = t.to_string();
            }
        }
    }
    /// Grey out a choice this machine cannot do (opacity 0.35), with the reason on the tooltip.
    pub fn set_enabled(&mut self, i: usize, on: bool, why: &str) {
        if i < self.off.len() {
            self.off[i] = !on;
            self.why[i] = if on { None } else { Some(why.to_string()) };
        }
    }
    pub fn is_enabled(&self, i: usize) -> bool {
        !self.off.get(i).copied().unwrap_or(true)
    }
    pub fn opacity(&self, i: usize) -> f64 {
        if self.is_enabled(i) { 1.0 } else { 0.35 }
    }
    pub fn tip(&self, i: usize) -> Option<&str> {
        if self.is_enabled(i) { self.tips.get(i).and_then(|t| t.as_deref()) } else { self.why.get(i).and_then(|w| w.as_deref()) }
    }
    pub fn select(&mut self, i: usize, animate: bool) {
        self.sel = Some(i);
        if !animate {
            self.line_visible = false;
        }
    }
    pub fn click(&mut self, i: usize) -> Option<usize> {
        if i >= self.names.len() || !self.is_enabled(i) {
            return None;
        }
        self.select(i, true);
        Some(i)
    }
    /// Text colour: selected = TEXT_HI, hovered = TEXT, else DESC.
    pub fn label_color(&self, i: usize, hovered: bool) -> Rgb {
        if self.sel == Some(i) {
            theme::TEXT_HI
        } else if hovered && self.is_enabled(i) {
            theme::TEXT
        } else {
            theme::DESC
        }
    }
    pub fn place(&mut self, x: f64, w: f64, dt: f64, animate: bool) {
        let (x, w) = (x.round_ties_even(), w.round_ties_even());
        if !self.line_visible || !animate {
            self.line_x = x;
            self.line_w = w;
            self.vx = 0.0;
            self.vw = 0.0;
            self.line_visible = true;
            return;
        }
        let w0 = 2.0 * std::f64::consts::PI / Seg::SLIDE_SECS;
        theme::spring_step(&mut self.line_x, &mut self.vx, x, dt, w0, 0.8);
        theme::spring_step(&mut self.line_w, &mut self.vw, w, dt, w0, 0.8);
    }
}

// ---------------------------------------------------------------- Osd
/// The small on-screen flash (bottom centre) shown when the OMEN key or a hotkey changes something while the panel is hidden.
/// The window is created by the platform code (never focused, click-through, not in Alt-Tab: WS_EX_NOACTIVATE | TOOLWINDOW |
/// TRANSPARENT); this is its content and its timing.
#[derive(Clone, Debug, Default)]
pub struct Osd {
    pub title: String,
    pub detail: String,
    pub color: Rgb,
    /// SVG path data of the icon (24-unit box).
    pub icon: String,
    /// Opacity when the last flash started, and when (seconds on any monotonic clock the caller uses).
    start_opacity: f64,
    flashed_at: Option<f64>,
}

impl Osd {
    pub const FADE_IN: f64 = 0.12;
    pub const HOLD: f64 = 1.4;
    pub const FADE_OUT: f64 = 0.26;
    /// Distance from the bottom of the work area.
    pub const BOTTOM_GAP: f64 = 72.0;

    /// Show a flash now. A flash during a fade starts from the opacity it had.
    pub fn flash(&mut self, now: f64, title: &str, detail: &str, color: Rgb, icon: &str) {
        self.start_opacity = self.opacity(now);
        self.title = title.to_string();
        self.detail = detail.to_string();
        self.color = color;
        self.icon = icon.to_string();
        self.flashed_at = Some(now);
    }
    pub fn has_detail(&self) -> bool {
        !self.detail.is_empty()
    }
    /// 0 when hidden. Fades in over 120 ms, holds until 1.4 s after the flash, fades out over 260 ms.
    pub fn opacity(&self, now: f64) -> f64 {
        let Some(t0) = self.flashed_at else { return 0.0 };
        let e = now - t0;
        if e < 0.0 {
            self.start_opacity
        } else if e < Self::FADE_IN {
            self.start_opacity + (1.0 - self.start_opacity) * (e / Self::FADE_IN)
        } else if e < Self::HOLD {
            1.0
        } else if e < Self::HOLD + Self::FADE_OUT {
            1.0 - (e - Self::HOLD) / Self::FADE_OUT
        } else {
            0.0
        }
    }
    /// The window is to be shown: the C# hides it once it has faded below 0.05.
    pub fn visible(&self, now: f64) -> bool {
        self.opacity(now) >= 0.05
    }
    /// Top-left of the flash in a work area (left, top, width, height) for a flash `w` x `h`.
    pub fn position(work: (f64, f64, f64, f64), w: f64, h: f64) -> (f64, f64) {
        (work.0 + (work.2 - w) / 2.0, work.1 + work.3 - h - Self::BOTTOM_GAP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_hue_and_nearest() {
        let mut s = StripPicker::new(36, false);
        let c = s.color_at(12);
        s.current = Some(c);
        assert_eq!(s.nearest(), Some(12));
        s.current = Some(Rgb::new(1, 1, 1));
        assert_eq!(s.nearest(), None);
        assert_eq!(s.index_at(-5.0, 360.0), 0);
        assert_eq!(s.index_at(9999.0, 360.0), 35);
        assert_eq!(s.index_at(55.0, 360.0), 5);
    }

    #[test]
    fn value_link_only_edits_when_editable() {
        let mut v = ValueLink::new(&["a", "b", "c"]);
        v.click();
        assert!(!v.open);
        v.editable = true;
        v.click();
        assert!(v.open);
        assert_eq!(v.choose(2), Some(2));
        assert!(!v.open);
        assert_eq!(v.choose(2), None);
        assert_eq!(v.text(), "c");
        v.set_index(99);
        assert_eq!(v.index(), 2);
    }

    #[test]
    fn seg_click_rules() {
        let mut s = Seg::new(&["Auto", "Max", "Curve"], &[None, Some("tip")], SegKind::Page);
        s.select(0, false);
        assert_eq!(s.click(0), None);
        s.set_enabled(2, false, "no curve here");
        assert_eq!(s.click(2), None);
        assert_eq!(s.tip(2), Some("no curve here"));
        assert_eq!(s.opacity(2), 0.3);
        assert_eq!(s.click(1), Some(1));
        assert_eq!(s.selected(), Some(1));
        assert_eq!(s.tip(1), Some("tip"));
    }

    #[test]
    fn pill_snaps_first_then_springs() {
        let mut s = Seg::new(&["a", "b"], &[], SegKind::Compact);
        s.place(50.4, 100.0, 0.016, true);
        assert_eq!(s.pill_x, 50.0);
        s.place(150.0, 100.0, 0.016, true);
        assert!(s.pill_x > 50.0 && s.pill_x < 150.0);
        for _ in 0..200 {
            s.place(150.0, 100.0, 0.016, true);
        }
        assert!((s.pill_x - 150.0).abs() < 0.01);
    }

    #[test]
    fn link_seg_disabled() {
        let mut l = LinkSeg::new(&["x", "y"], 10.0, 12.0, 2.0, &[]);
        l.set_enabled(1, false, "why");
        assert_eq!(l.click(1), None);
        assert_eq!(l.tip(1), Some("why"));
        assert_eq!(l.click(0), Some(0));
        assert_eq!(l.label_color(0, false), theme::TEXT_HI);
    }

    #[test]
    fn osd_timing() {
        let mut o = Osd::default();
        assert!(!o.visible(0.0));
        o.flash(10.0, "Performance", "", theme::PERF, "M0 0");
        assert!(!o.has_detail());
        assert!((o.opacity(10.06) - 0.5).abs() < 1e-9);
        assert_eq!(o.opacity(10.5), 1.0);
        assert!(o.visible(11.5));
        assert!(!o.visible(11.7));
        assert_eq!(Osd::position((0.0, 0.0, 1920.0, 1040.0), 200.0, 60.0), (860.0, 908.0));
    }
}
