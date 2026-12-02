// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the window morph of Ui.cs (Morph / MorphTick / NaturalHeight, lines ~1300-1400): the window's four edges are springs that
// chase the size the current page wants; each frame the app asks `step` for the rect and sends it to the OS window.
// Plain Rust, no egui, so it builds with the CLI and is tested here. The app (ui/app.rs) feeds it the page's natural height and
// the work area and applies the result with a viewport command.
//
// Numbers are the C#'s: grow 0.40 s with bounce 0.15 (zeta 0.85), shrink 0.32 s critically damped, hard stop after 1.2 s, a settled
// edge is within 0.25 px and 6 px/s, a stall counts as at most 50 ms, the first frame moves by at least 1/120 s.
//
// PORT-NOTE: WPF needed WM_ENTERSIZEMOVE/SWP_NOCOPYBITS tricks to present each frame cleanly; egui redraws the whole window every frame
// so none of that is ported.

use crate::ui::theme::spring_step;

pub const RAIL_W: f64 = 62.0;
pub const PAGE_W: f64 = 398.0;
pub const KBD_PAGE_W: f64 = 638.0;
pub const SETTINGS_H: f64 = 640.0;

pub const GROW_DUR: f64 = 0.40;
pub const GROW_BOUNCE: f64 = 0.15;
pub const SHRINK_DUR: f64 = 0.32;
pub const SHRINK_BOUNCE: f64 = 0.0;
pub const MORPH_MAX_SEC: f64 = 1.2;

/// A window rectangle by its edges (left, top, right, bottom) in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges {
    pub l: f64,
    pub t: f64,
    pub r: f64,
    pub b: f64,
}

impl Edges {
    pub fn new(l: f64, t: f64, w: f64, h: f64) -> Edges {
        Edges { l, t, r: l + w, b: t + h }
    }
    pub fn width(&self) -> f64 {
        self.r - self.l
    }
    pub fn height(&self) -> f64 {
        self.b - self.t
    }
    fn arr(&self) -> [f64; 4] {
        [self.l, self.t, self.r, self.b]
    }
    fn near(&self, o: &Edges, tol: f64) -> bool {
        self.arr().iter().zip(o.arr().iter()).all(|(a, b)| (a - b).abs() < tol)
    }
}

/// The window width a page wants: the keyboard page is wider.
pub fn page_width(keyboard: bool) -> f64 {
    if keyboard { KBD_PAGE_W } else { PAGE_W }
}

/// Where the window should end up for a page `natural` tall (0 = not measured yet: no target): at most the work area minus 24 (never
/// below 360), pulled back inside the work area (6 px margin) when it would hang off the right or bottom edge. `work` is
/// (left, top, right, bottom). `at` is where the window is now.
pub fn target(at: (f64, f64), keyboard: bool, natural: f64, work: (f64, f64, f64, f64)) -> Option<Edges> {
    if natural < 100.0 {
        return None;
    }
    let w = RAIL_W + page_width(keyboard);
    let wa_h = work.3 - work.1;
    let h = natural.ceil().min((wa_h - 24.0).max(360.0));
    let (mut l, mut t) = at;
    if l + w > work.2 - 6.0 {
        l = (work.0 + 6.0).max(work.2 - 6.0 - w);
    }
    if t + h > work.3 - 6.0 {
        t = (work.1 + 6.0).max(work.3 - 6.0 - h);
    }
    Some(Edges::new(l, t, w, h))
}

#[derive(Clone, Debug)]
pub struct Morph {
    x: [f64; 4],
    v: [f64; 4],
    t: [f64; 4],
    grow: bool,
    age: f64,
    pub active: bool,
}

impl Default for Morph {
    fn default() -> Self {
        Morph { x: [0.0; 4], v: [0.0; 4], t: [0.0; 4], grow: false, age: 0.0, active: false }
    }
}

impl Morph {
    /// Aim at `goal` from the window as it is now. Returns false when there is nothing to do (already there, or already heading
    /// there). Retargeting mid-flight keeps the velocity; only the spring changes.
    pub fn retarget(&mut self, now: Edges, goal: Edges) -> bool {
        if !self.active {
            if now.near(&goal, 0.5) {
                return false;
            }
            self.x = now.arr();
            self.v = [0.0; 4];
            self.age = 0.0;
        } else {
            let cur = Edges { l: self.t[0], t: self.t[1], r: self.t[2], b: self.t[3] };
            if cur.near(&goal, 0.5) {
                return false;
            }
        }
        let cur_area = (self.x[2] - self.x[0]) * (self.x[3] - self.x[1]);
        self.grow = goal.width() * goal.height() > cur_area;
        self.t = goal.arr();
        self.active = true;
        true
    }

    /// One frame of `dt` seconds (the caller clamps a stall to 0.05). Returns the edges to apply, and clears `active` on the frame
    /// that lands (the edges are then exactly the target).
    pub fn step(&mut self, dt: f64) -> Edges {
        if !self.active {
            return Edges { l: self.t[0], t: self.t[1], r: self.t[2], b: self.t[3] };
        }
        self.age += dt;
        let w0 = 2.0 * std::f64::consts::PI / if self.grow { GROW_DUR } else { SHRINK_DUR };
        let zeta = 1.0 - if self.grow { GROW_BOUNCE } else { SHRINK_BOUNCE };
        let mut settled = self.age >= MORPH_MAX_SEC;
        if !settled {
            settled = true;
            for i in 0..4 {
                let (mut x, mut v) = (self.x[i], self.v[i]);
                spring_step(&mut x, &mut v, self.t[i], dt, w0, zeta);
                self.x[i] = x;
                self.v[i] = v;
                if (x - self.t[i]).abs() > 0.25 || v.abs() > 6.0 {
                    settled = false;
                }
            }
        }
        if settled {
            self.x = self.t;
            self.v = [0.0; 4];
            self.active = false;
        }
        Edges { l: self.x[0], t: self.x[1], r: self.x[2], b: self.x[3] }
    }

    /// Stop where it is (a window drag in progress: content changes during a drag just resize at the end).
    pub fn stop(&mut self) {
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: (f64, f64, f64, f64) = (0.0, 0.0, 1920.0, 1040.0);

    #[test]
    fn target_sizes() {
        let e = target((100.0, 100.0), false, 600.2, WORK).unwrap();
        assert_eq!((e.width(), e.height()), (460.0, 601.0));
        let k = target((100.0, 100.0), true, 700.0, WORK).unwrap();
        assert_eq!(k.width(), 700.0);
        assert!(target((0.0, 0.0), false, 50.0, WORK).is_none());
    }

    #[test]
    fn target_clamps_height_and_position() {
        let e = target((1800.0, 900.0), false, 5000.0, WORK).unwrap();
        assert_eq!(e.height(), 1016.0);
        assert_eq!(e.r, 1914.0);
        assert_eq!(e.t, 18.0); // bottom edge = work bottom - 6 = 1034, so top = 1034 - 1016
    }

    #[test]
    fn grows_and_lands_exactly() {
        let mut m = Morph::default();
        let now = Edges::new(100.0, 100.0, 460.0, 500.0);
        let goal = Edges::new(100.0, 100.0, 700.0, 640.0);
        assert!(m.retarget(now, goal));
        assert!(!m.retarget(now, goal) || m.active);
        let mut last = now;
        for _ in 0..200 {
            last = m.step(1.0 / 60.0);
            if !m.active {
                break;
            }
        }
        assert!(!m.active);
        assert_eq!(last, goal);
    }

    #[test]
    fn nothing_to_do_when_there() {
        let mut m = Morph::default();
        let e = Edges::new(10.0, 10.0, 460.0, 600.0);
        assert!(!m.retarget(e, e));
        assert!(!m.active);
    }

    #[test]
    fn shrink_never_overshoots() {
        let mut m = Morph::default();
        let now = Edges::new(0.0, 0.0, 700.0, 640.0);
        let goal = Edges::new(0.0, 0.0, 460.0, 500.0);
        m.retarget(now, goal);
        for _ in 0..200 {
            let e = m.step(1.0 / 60.0);
            assert!(e.r >= goal.r - 1e-6 && e.b >= goal.b - 1e-6);
            if !m.active {
                break;
            }
        }
    }
}
