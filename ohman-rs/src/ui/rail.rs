// SPDX-License-Identifier: GPL-3.0-or-later
// The rail of Ui.xaml / Ui.cs BuildRail + Controls.cs NavBtn (item 7c): the mark on top (click = Home), Home / Fans / Keyboard / Benchmark
// below it, the optional update signpost and Settings at the bottom, and the pill that slides behind the current page.
// Only built with `--features gui`.
//
// Numbers are the C#'s: rail 62 wide, button 42x42 radius 12 with 2 px above and below, icon box 18 px (24-unit icons at 0.75) pen 1.6,
// logo 20 px from the top, 13 px square turned 45 degrees, 16 px under it, bottom group 20 px above the bottom edge, pill = Pill colour
// gliding 360 ms with the spring. Tint: selected TextHi, hovered Sub, accent (update button only) the accent, else Axis.
//
// PORT-NOTE: the mark was a gradient in WPF (ColorSource.MakeGradient); it is the flat accent here. Its corner radius 2 is dropped (a
// plain diamond). The gear is drawn as a triangle-fan ring mesh (outline to hole) instead of an even-odd path.

use crate::lighting::Rgb;
use crate::ui::controls_paint::{icon_fill, icon_stroke};
use crate::ui::icons::{self, Icon};
use crate::ui::skin::c32;
use crate::ui::theme;
use crate::ui::widgets::LINE2;
use eframe::egui::{self, pos2, vec2, Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke};

pub const RAIL_W: f32 = 62.0;
pub const PAGE_W: f32 = 398.0;
pub const KBD_PAGE_W: f32 = 638.0;
pub const SETTINGS_H: f32 = 640.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home = 0,
    Fans = 1,
    Keyboard = 2,
    Settings = 3,
    Bench = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailEvent {
    Go(Page),
    /// the update signpost (Ui.cs: ShowUpdateRow)
    Update,
}

#[derive(Clone, Copy, Debug)]
pub struct RailOpts {
    /// false when the machine has no controllable keyboard lighting (`E.Light == null`): the button is hidden
    pub show_keyboard: bool,
    /// a staged update exists: the signpost shows above Settings
    pub show_update: bool,
}

pub struct Rail {
    pub cur: Page,
    pill_y: f64,
    vy: f64,
    pill_on: bool,
    gear: Vec<(f32, f32)>, // outline points in the 24-unit box, ascending angle
    hole: Vec<(f32, f32)>, // the same angles at the hole radius
    icons: RailIcons,
}

struct RailIcons {
    home_ring: Icon,
    home_dot: Icon,
    fans: Icon,
    kbd: Icon,
    bench: Icon,
    bench_dot: Icon,
    update: Icon,
}

/// Ui.cs GearPath: `teeth` teeth between radius `r_in` and `r_out`, a round hole of radius `hole`.
fn gear(cx: f64, cy: f64, r_out: f64, r_in: f64, teeth: usize, hole: f64) -> (Vec<(f32, f32)>, Vec<(f32, f32)>) {
    let step = 2.0 * std::f64::consts::PI / teeth as f64;
    let mut outline = Vec::new();
    let mut inner = Vec::new();
    for i in 0..teeth {
        let a0 = i as f64 * step;
        let angs = [a0 + 0.06 * step, a0 + 0.44 * step, a0 + 0.56 * step, a0 + 0.94 * step];
        let rads = [r_out, r_out, r_in, r_in];
        for k in 0..4 {
            outline.push(((cx + rads[k] * angs[k].cos()) as f32, (cy + rads[k] * angs[k].sin()) as f32));
            inner.push(((cx + hole * angs[k].cos()) as f32, (cy + hole * angs[k].sin()) as f32));
        }
    }
    (outline, inner)
}

impl Rail {
    pub fn new(cur: Page) -> Rail {
        let (gear, hole) = gear(12.0, 12.0, 10.0, 7.6, 8, 3.4);
        Rail {
            cur,
            pill_y: 0.0,
            vy: 0.0,
            pill_on: false,
            gear,
            hole,
            icons: RailIcons {
                home_ring: Icon::parse(icons::ICO_HOME_RING),
                home_dot: Icon::parse(icons::ICO_HOME_DOT),
                fans: Icon::parse(icons::ICO_FANS),
                kbd: Icon::parse(icons::ICO_KBD),
                bench: Icon::parse(icons::ICO_BENCH),
                bench_dot: Icon::parse(icons::ICO_BENCH_DOT),
                update: Icon::parse(icons::ICO_UPDATE),
            },
        }
    }

    fn tint(sel: bool, hovered: bool, accent_on: bool, accent: Rgb) -> Rgb {
        if sel {
            theme::TEXT_HI
        } else if hovered {
            theme::SUB
        } else if accent_on {
            accent
        } else {
            theme::AXIS
        }
    }

    fn draw_gear(&self, p: &egui::Painter, center: Pos2, color: Color32) {
        // the 24-unit icon in the 18 px box: origin = centre - 9, scale 0.75
        let o = pos2(center.x - 9.0, center.y - 9.0);
        let at = |q: &(f32, f32)| pos2(o.x + q.0 * 0.75, o.y + q.1 * 0.75);
        let mut m = Mesh::default();
        let n = self.gear.len();
        for q in self.gear.iter() {
            m.colored_vertex(at(q), color);
        }
        for q in self.hole.iter() {
            m.colored_vertex(at(q), color);
        }
        for k in 0..n {
            let k1 = (k + 1) % n;
            let (a, b, c, d) = (k as u32, k1 as u32, (n + k) as u32, (n + k1) as u32);
            m.add_triangle(a, b, c);
            m.add_triangle(c, b, d);
        }
        p.add(Shape::mesh(m));
    }

    /// Draw the rail into `ui`'s whole rect and return what was clicked. `accent` follows the mode.
    pub fn show(&mut self, ui: &mut egui::Ui, accent: Rgb, opts: RailOpts) -> Option<RailEvent> {
        let full = ui.max_rect();
        let rect = Rect::from_min_size(full.min, vec2(RAIL_W, full.height()));
        let id = ui.make_persistent_id("rail");
        let dt = ui.input(|i| i.stable_dt) as f64;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, c32(theme::SUNKEN));
        painter.rect_filled(Rect::from_min_size(pos2(rect.max.x - 1.0, rect.min.y), vec2(1.0, rect.height())), 0.0, c32(LINE2));

        let mut event = None;

        // logo: 20 px down, a 13 px square, 16 px under it: clicking anywhere in that band goes Home
        let logo_band = Rect::from_min_size(rect.min, vec2(RAIL_W, 49.0));
        let logo = ui.interact(logo_band, id.with("logo"), Sense::click());
        if logo.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if logo.clicked() {
            event = Some(RailEvent::Go(Page::Home));
        }
        let lc = pos2(rect.center().x, rect.min.y + 20.0 + 6.5);
        let r = 13.0 * std::f32::consts::SQRT_2 / 2.0; // half the diagonal of a 13 px square
        painter.add(Shape::convex_polygon(
            vec![pos2(lc.x, lc.y - r), pos2(lc.x + r, lc.y), pos2(lc.x, lc.y + r), pos2(lc.x - r, lc.y)],
            c32(accent),
            Stroke::NONE,
        ));

        // button rectangles: 42 x 42, centred, 2 px above and below each
        let bx = rect.min.x + (RAIL_W - 42.0) / 2.0;
        let mut top: Vec<Page> = vec![Page::Home, Page::Fans];
        if opts.show_keyboard {
            top.push(Page::Keyboard);
        }
        top.push(Page::Bench);
        let mut slots: Vec<(Option<Page>, Rect)> = Vec::new();
        for (i, p) in top.iter().enumerate() {
            let y = rect.min.y + 49.0 + 2.0 + i as f32 * 46.0;
            slots.push((Some(*p), Rect::from_min_size(pos2(bx, y), vec2(42.0, 42.0))));
        }
        // bottom group: Settings last, the update signpost above it
        let mut bottom: Vec<Option<Page>> = Vec::new();
        if opts.show_update {
            bottom.push(None);
        }
        bottom.push(Some(Page::Settings));
        let nb = bottom.len();
        for (i, p) in bottom.iter().enumerate() {
            let from_bottom = (nb - 1 - i) as f32;
            let y = rect.max.y - 20.0 - 2.0 - 42.0 - from_bottom * 46.0;
            slots.push((*p, Rect::from_min_size(pos2(bx, y), vec2(42.0, 42.0))));
        }

        // the pill first, so the icons sit on it
        if let Some((_, r)) = slots.iter().find(|(p, _)| *p == Some(self.cur)) {
            let target = (r.min.y - rect.min.y) as f64;
            if !self.pill_on {
                self.pill_y = target;
                self.vy = 0.0;
                self.pill_on = true;
            } else {
                theme::spring_step(&mut self.pill_y, &mut self.vy, target, dt, 2.0 * std::f64::consts::PI / 0.36, 0.8);
                if (self.pill_y - target).abs() > 0.05 || self.vy.abs() > 0.05 {
                    ui.ctx().request_repaint();
                }
            }
            let pr = Rect::from_min_size(pos2(bx, rect.min.y + self.pill_y as f32), vec2(42.0, 42.0));
            painter.rect_filled(pr, 12.0, c32(theme::PILL));
        }

        for (slot, (page, r)) in slots.iter().enumerate() {
            let resp = ui.interact(*r, id.with(("nav", slot)), Sense::click());
            let tip = match page {
                Some(Page::Home) => "Home",
                Some(Page::Fans) => "Fans",
                Some(Page::Keyboard) => "Keyboard",
                Some(Page::Bench) => "Benchmark",
                Some(Page::Settings) => "Settings",
                None => "Update available",
            };
            let resp = resp.on_hover_text(tip);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                event = Some(match page {
                    Some(p) => RailEvent::Go(*p),
                    None => RailEvent::Update,
                });
            }
            let sel = *page == Some(self.cur);
            let col = Self::tint(sel, resp.hovered(), page.is_none(), accent);
            let c = c32(col);
            let center = r.center();
            let origin = pos2(center.x - 9.0, center.y - 9.0);
            let pen = Stroke::new(1.6, c);
            match page {
                Some(Page::Home) => {
                    icon_stroke(&painter, &self.icons.home_ring, origin, 0.75, pen);
                    icon_fill(&painter, &self.icons.home_dot, origin, 0.75, c);
                }
                Some(Page::Fans) => icon_stroke(&painter, &self.icons.fans, origin, 0.75, pen),
                Some(Page::Keyboard) => icon_stroke(&painter, &self.icons.kbd, origin, 0.75, pen),
                Some(Page::Bench) => {
                    icon_stroke(&painter, &self.icons.bench, origin, 0.75, pen);
                    icon_fill(&painter, &self.icons.bench_dot, origin, 0.75, c);
                }
                Some(Page::Settings) => self.draw_gear(&painter, center, c),
                None => icon_stroke(&painter, &self.icons.update, origin, 0.75, pen),
            }
        }
        event
    }
}
