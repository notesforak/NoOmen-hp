// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Curve.cs (item 7b): the fan curve graph. This file is the part that is not drawing: the point layout, the plot geometry,
// hit testing and what a drag does to the levels. It has no egui in it, so it builds with the CLI and is covered by tests.
// The painting and the pointer events (egui) are `paint` in ui/curve_paint.rs, added with the egui dependency.
//
// Seven points on a temperature axis, dragged vertically. The y axis is percent of the fan's top speed. What the chip reads right
// now is a dot on the curve with a label above it. Read-only it shows a curve without handles (Auto and Max).

pub const PLOT_H: f64 = 196.0;
pub const PILL_H: f64 = 20.0;
pub const LABEL_W: f64 = 22.0;
pub const LABEL_GAP: f64 = 8.0;
pub const AXIS_GAP: f64 = 10.0;
pub const AXIS_H: f64 = 14.0;
/// Space left of the plot edge on the right.
pub const RIGHT_PAD: f64 = 7.0;
/// Total height of the control: pill row + plot + axis labels.
pub const TOTAL_H: f64 = PILL_H + PLOT_H + AXIS_GAP + AXIS_H;
/// Hit box of a handle: 13 px either side, 40 px up and down.
pub const HIT_X: f64 = 13.0;
pub const HIT_Y: f64 = 40.0;

#[derive(Clone, Debug)]
pub struct CurveModel {
    pub temps: [i32; 7],
    pub levels: [i32; 7],
    pub floor: i32,
    pub ceiling: i32,
    /// > floor: the lowest level the curve may drive (drawn as a line).
    pub user_floor: i32,
    pub read_only: bool,
    pub live_temp: f64,
    pub live_level: i32,
    /// Index of the point being dragged, if any.
    pub drag: Option<usize>,
    pub hover: Option<usize>,
    /// The width the control is laid out in (ActualWidth).
    pub width: f64,
}

impl Default for CurveModel {
    fn default() -> Self {
        CurveModel {
            temps: [30, 40, 50, 60, 70, 80, 90],
            levels: [18, 20, 24, 30, 38, 48, 57],
            floor: 18,
            ceiling: 57,
            user_floor: 0,
            read_only: false,
            live_temp: f64::NAN,
            live_level: -1,
            drag: None,
            hover: None,
            width: 400.0,
        }
    }
}

impl CurveModel {
    /// A point is being dragged: the levels on screen are ahead of anything saved.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn x0(&self) -> f64 {
        LABEL_W + LABEL_GAP
    }
    pub fn x1(&self) -> f64 {
        self.width - RIGHT_PAD
    }
    pub fn x(&self, t: f64) -> f64 {
        let lo = self.temps[0] as f64;
        let hi = self.temps[self.temps.len() - 1] as f64;
        self.x0() + (t - lo) / (hi - lo) * (self.x1() - self.x0())
    }
    /// The axis is 0..100 % of top speed (0..ceiling in levels).
    pub fn y(&self, lvl: f64) -> f64 {
        PILL_H + PLOT_H * (1.0 - lvl / self.ceiling as f64)
    }
    pub fn level_at(&self, y: f64) -> i32 {
        ((1.0 - (y - PILL_H) / PLOT_H) * self.ceiling as f64).round_ties_even() as i32
    }

    /// The handle under a point (control-local pixels), if any. None when read-only.
    pub fn handle_at(&self, px: f64, py: f64) -> Option<usize> {
        if self.read_only {
            return None;
        }
        for i in 0..self.temps.len() {
            if (px - self.x(self.temps[i] as f64)).abs() <= HIT_X && (py - self.y(self.levels[i] as f64)).abs() <= HIT_Y {
                return Some(i);
            }
        }
        None
    }

    /// What Engine.SetCurve will keep (FanCurve.ClampOrOff): 0 is off, 1..floor-1 is not a speed a fan holds and is saved as floor.
    /// Drawn that way while dragging, so the point does not jump on release.
    pub fn legal(&self, lvl: i32) -> i32 {
        let lvl = lvl.clamp(0, self.ceiling.max(0));
        if lvl == 0 { 0 } else { self.floor.min(self.ceiling).max(lvl) }
    }

    /// The pointer went down at (px, py): start a drag when it is on a handle. True when it did.
    pub fn press(&mut self, px: f64, py: f64) -> bool {
        self.drag = self.handle_at(px, py);
        self.drag.is_some()
    }

    /// The pointer moved to y while the button is down. True when the levels changed (the caller then raises `Changed` with a copy).
    /// `shift`: move the whole curve by the same step.
    pub fn drag_to(&mut self, py: f64, shift: bool) -> bool {
        let Some(d) = self.drag else { return false };
        let lvl = self.legal(self.level_at(py));
        if lvl == self.levels[d] {
            return false;
        }
        if shift {
            let step = lvl - self.levels[d];
            for i in 0..self.levels.len() {
                self.levels[i] = self.legal(self.levels[i] + step);
            }
        } else {
            self.levels[d] = lvl;
            // a fan curve never falls as it gets hotter
            for i in d + 1..self.levels.len() {
                if self.levels[i] < lvl {
                    self.levels[i] = lvl;
                }
            }
            for i in (0..d).rev() {
                if self.levels[i] > lvl {
                    self.levels[i] = lvl;
                }
            }
        }
        true
    }

    /// Button released, or the capture was lost (Alt+Tab, the Win key or a UAC prompt mid-drag take it without a button-up; left alone,
    /// the drag never ended). True when a drag was in progress: the caller raises `Changed` once more.
    pub fn release(&mut self) -> bool {
        let was = self.drag.is_some();
        self.drag = None;
        was
    }

    /// Hover without a button: true when the hovered handle changed (repaint, hand cursor when `hover` is Some).
    pub fn hover_at(&mut self, px: f64, py: f64) -> bool {
        let hv = self.handle_at(px, py);
        if hv != self.hover {
            self.hover = hv;
            return true;
        }
        false
    }
    pub fn leave(&mut self) {
        if self.drag.is_none() {
            self.hover = None;
        }
    }

    /// Radius of a handle: bigger while dragged or hovered.
    pub fn handle_radius(&self, i: usize) -> f64 {
        if self.drag == Some(i) || self.hover == Some(i) { 6.0 } else { 4.5 }
    }

    /// The live reading's place on the graph: (x, y, label), or None without a temperature or a level.
    pub fn live_spot(&self) -> Option<(f64, f64, String)> {
        if self.live_temp.is_nan() || self.live_level <= 0 {
            return None;
        }
        let lo = self.temps[0] as f64;
        let hi = self.temps[self.temps.len() - 1] as f64;
        let lx = self.x(self.live_temp.clamp(lo, hi)).round_ties_even() + 0.5;
        let ly = self.y((self.live_level.clamp(self.floor.min(self.ceiling), self.ceiling)) as f64);
        let label = format!("{}\u{b0} \u{2192} {}%", self.live_temp.round_ties_even() as i32, (100.0 * self.live_level as f64 / self.ceiling as f64).round_ties_even() as i32);
        Some((lx, ly, label))
    }

    /// The y of a grid line at `pct` percent, snapped to a pixel centre like the C# (Math.Round(..) + 0.5).
    pub fn grid_y(&self, pct: i32) -> f64 {
        self.y(self.ceiling as f64 * pct as f64 / 100.0).round_ties_even() + 0.5
    }
    pub fn grid_x(&self, i: usize) -> f64 {
        self.x(self.temps[i] as f64).round_ties_even() + 0.5
    }
    /// The user floor line's y, if one is to be drawn.
    pub fn user_floor_y(&self) -> Option<f64> {
        if self.user_floor > self.floor { Some(self.y(self.user_floor.min(self.ceiling) as f64).round_ties_even() + 0.5) } else { None }
    }

    /// One ring every 2.2 s, gone by half way: progress 0..1 of the live dot's pulse at `t` seconds since it started, None when it is
    /// not showing. Radius is 5 + 9k, alpha 0x50 * (1 - k).
    pub fn pulse(t: f64) -> Option<f64> {
        let k = ((t % 2.2) / 1.1).min(1.0);
        if k < 1.0 { Some(k) } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m() -> CurveModel {
        CurveModel { width: 407.0, ..CurveModel::default() }
    }

    #[test]
    fn geometry_ends() {
        let c = m();
        assert!((c.x(30.0) - c.x0()).abs() < 1e-9);
        assert!((c.x(90.0) - c.x1()).abs() < 1e-9);
        assert!((c.y(0.0) - (PILL_H + PLOT_H)).abs() < 1e-9);
        assert!((c.y(57.0) - PILL_H).abs() < 1e-9);
        assert_eq!(c.level_at(c.y(30.0)), 30);
    }

    #[test]
    fn legal_levels() {
        let c = m();
        assert_eq!(c.legal(0), 0);
        assert_eq!(c.legal(5), 18); // 1..17 is not a speed a fan holds
        assert_eq!(c.legal(30), 30);
        assert_eq!(c.legal(500), 57);
        assert_eq!(c.legal(-4), 0);
    }

    #[test]
    fn drag_keeps_curve_monotonic() {
        let mut c = m();
        let (px, py) = (c.x(60.0), c.y(30.0));
        assert!(c.press(px, py));
        assert_eq!(c.drag, Some(3));
        assert!(c.drag_to(c.y(50.0), false));
        assert_eq!(c.levels[3], 50);
        assert!(c.levels[4] >= 50 && c.levels[5] >= 50 && c.levels[6] >= 50);
        assert!(c.drag_to(c.y(20.0), false));
        assert_eq!(c.levels[3], 20);
        assert!(c.levels[2] <= 20 && c.levels[0] <= 20);
        assert!(c.release());
        assert!(!c.release());
    }

    #[test]
    fn shift_moves_whole_curve() {
        let mut c = m();
        let before = c.levels;
        c.press(c.x(60.0), c.y(30.0));
        assert!(c.drag_to(c.y(36.0), true));
        for i in 0..7 {
            assert_eq!(c.levels[i], c.legal(before[i] + 6));
        }
    }

    #[test]
    fn read_only_has_no_handles() {
        let mut c = m();
        c.read_only = true;
        assert_eq!(c.handle_at(c.x(60.0), c.y(30.0)), None);
        assert!(!c.press(c.x(60.0), c.y(30.0)));
    }

    #[test]
    fn live_label() {
        let mut c = m();
        c.live_temp = 62.4;
        c.live_level = 30;
        let (_, _, l) = c.live_spot().unwrap();
        assert_eq!(l, "62\u{b0} \u{2192} 53%");
        c.live_level = -1;
        assert!(c.live_spot().is_none());
    }
}
