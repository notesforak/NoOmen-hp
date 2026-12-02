// SPDX-License-Identifier: GPL-3.0-or-later
// The Fans page (item 7c): Ui.xaml PageFans + Ui.cs BuildFans, RefreshFans, UpdateMaxBlock, UpdateFanFooter, UpdateCurveLive,
// UpdateFanStatus. Only built with `--features gui`. `FansPage` owns the page's own widgets; app.rs hands it the engine and the latest
// readings every frame and draws it in the page host.
//
// PORT-NOTE (deviations, same behaviour as far as egui allows):
//  * immediate mode: there is no `syncing` flag. Every frame the controls are read back from the settings, except while the user is
//    touching them: `Held` keeps a value the user just set for 700 ms (or until its debounced write has been sent), so the engine's
//    asynchronous write cannot snap a slider or switch back (the C# #65 problem for the curve is handled by `curve_pending`).
//  * the debounces are the C# ones: curve 250 ms, floor 250 ms, manual fans 300 ms. The ramp slider sends after 150 ms (the C# sent
//    on every step; this only limits the rate).
//  * the CPU/GPU live dot uses the levels the engine last wrote (`cur_level1/2`, C# AutoLevel1/2).
//  * the "Ctrl+Alt+M toggles" footer text is the C# literal (it does not follow a re-bound hotkey there either).
//  * temperature trend: the last 8 readings, one per 2 s (C# tempTrail length not checked).

use crate::engine::settings::FanMode;
use crate::engine::{CHOICE_FAN, Engine};
use crate::lighting::Rgb;
use crate::ui::controls::{LinkSeg, Seg, SegKind};
use crate::ui::controls_paint::{link_seg, seg};
use crate::ui::curve::CurveModel;
use crate::ui::curve_paint;
use crate::ui::skin::{c32, sans_semibold};
use crate::ui::theme;
use crate::ui::widgets;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, FontFamily, FontId, Layout, RichText, Sense, vec2};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The Choice.FanModes order of the C#: the four segments of the page.
const FAN_MODES: [FanMode; 4] = [FanMode::Auto, FanMode::Max, FanMode::Custom, FanMode::Manual];
const CURVE_DEBOUNCE_MS: u128 = 250;
const FLOOR_DEBOUNCE_MS: u128 = 250;
const FAN_DEBOUNCE_MS: u128 = 300;
const RAMP_DEBOUNCE_MS: u128 = 150;
const HOLD: Duration = Duration::from_millis(700);
const TRAIL_LEN: usize = 8;
const STOP_AFTER: [i32; 4] = [15, 30, 60, 0];

/// A value the user just set: shown instead of the settings until its write has had time to land.
struct Held {
    v: Option<[f64; 2]>,
    at: Instant,
    dirty: bool, // a debounced write is still to be sent
}

impl Held {
    fn new() -> Held {
        Held { v: None, at: Instant::now(), dirty: false }
    }
    fn value(&mut self, real: [f64; 2]) -> [f64; 2] {
        match self.v {
            Some(v) if self.dirty || self.at.elapsed() < HOLD => v,
            _ => {
                self.v = None;
                real
            }
        }
    }
    /// The user changed it: a write is due after the debounce.
    fn set(&mut self, v: [f64; 2]) {
        self.v = Some(v);
        self.at = Instant::now();
        self.dirty = true;
    }
    /// The user changed it and the write goes out now.
    fn set_sent(&mut self, v: [f64; 2]) {
        self.v = Some(v);
        self.at = Instant::now();
        self.dirty = false;
    }
    /// True once, when the debounce has run out and the pointer is up.
    fn due(&mut self, ctx: &egui::Context, ms: u128) -> bool {
        if !self.dirty {
            return false;
        }
        if self.at.elapsed().as_millis() >= ms && !ctx.input(|i| i.pointer.any_down()) {
            self.dirty = false;
            self.at = Instant::now();
            return true;
        }
        ctx.request_repaint_after(Duration::from_millis(60));
        false
    }
}

pub struct FansPage {
    fan_seg: Seg,
    which: LinkSeg,
    stop: Seg,
    curve: CurveModel,
    gpu: bool,      // the CPU / GPU switch: which curve is on screen (C# curveGpu)
    edit_gpu: bool, // which curve the drag in flight belongs to (C# curveEditGpu), taken when the drag changes it
    curve_changed: Option<Instant>,
    curve_pending: Arc<AtomicI32>,
    floor: Held,
    ramp: Held,
    fans: Held,
    eco: Held,
    link: Held,
    max_cool: Held,
    man_link: Held,
    stop_ovr: Held,
    trail: Vec<f64>,
    trail_at: Option<Instant>,
}

impl FansPage {
    pub fn new() -> FansPage {
        let tips: [Option<&str>; 4] = [
            Some("This model's own curve"),
            Some("Both fans at full speed"),
            Some("Your own curve, remembered per mode"),
            Some("Fixed levels, held"),
        ];
        let fan_seg = Seg::new(&CHOICE_FAN, &tips, SegKind::Page);
        let which = LinkSeg::new(&["CPU", "GPU"], 12.0, 13.0, 3.0, &[None, None]);
        let stop = Seg::new(&["15m", "30m", "60m", "Never"], &[None, None, None, None], SegKind::Row);
        FansPage {
            fan_seg,
            which,
            stop,
            curve: CurveModel::default(),
            gpu: false,
            edit_gpu: false,
            curve_changed: None,
            curve_pending: Arc::new(AtomicI32::new(0)),
            floor: Held::new(),
            ramp: Held::new(),
            fans: Held::new(),
            eco: Held::new(),
            link: Held::new(),
            max_cool: Held::new(),
            man_link: Held::new(),
            stop_ovr: Held::new(),
            trail: Vec::new(),
            trail_at: None,
        }
    }

    fn trend(&self) -> &'static str {
        if self.trail.len() < 4 {
            return "steady";
        }
        let half = self.trail.len() / 2;
        let a: f64 = self.trail[..half].iter().sum::<f64>() / half as f64;
        let b: f64 = self.trail[half..].iter().sum::<f64>() / (self.trail.len() - half) as f64;
        let d = b - a;
        if d > 0.8 { "rising" } else if d < -0.8 { "falling" } else { "steady" }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, fans: Option<[i32; 2]>, amb: i32, accent: Rgb) {
        let ctx = ui.ctx().clone();

        // ---- what the settings say (C# RefreshFans)
        let (fan, linked, floor_s, ramp_s, f1_s, f2_s, eco_s, maxcool_s, manlink_s, stop_s, cpu_lv, gpu_lv) = {
            let s = engine.sg();
            let c = s.cur();
            (
                c.fan,
                c.curve_linked,
                c.curve_floor,
                c.curve_ramp,
                c.fan1,
                c.fan2,
                s.eco_cool,
                s.max_back_when_cool,
                s.manual_linked,
                s.max_stop_after_min,
                c.curve_levels.clone(),
                c.gpu_curve_levels.clone(),
            )
        };
        let (pfloor, pceil, rpm_per, use_chassis, cool_below, cool_secs, level1, level2) = {
            let st = engine.lock();
            (
                st.p.curve.floor,
                st.p.curve.ceiling,
                st.p.rpm_per_level,
                st.p.curve.use_chassis,
                st.p.guard.max_fan_cool_below,
                st.p.guard.max_fan_cool_seconds,
                st.cur_level1,
                st.cur_level2,
            )
        };
        let (cpu_t, gpu_t) = {
            let lv = engine.lv();
            (lv.cpu_temp, lv.gpu_temp)
        };
        let gpu_asleep = engine.gpu_asleep.load(Ordering::Relaxed);
        let guard_active = engine.guard_active.load(Ordering::SeqCst);
        let guard_level = engine.guard_level();
        let guard_hot = engine.guard_cpu_hot();

        // the temperature trail behind "rising / falling" on the Max block
        if !cpu_t.is_nan() && self.trail_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            self.trail_at = Some(Instant::now());
            self.trail.push(cpu_t);
            if self.trail.len() > TRAIL_LEN {
                self.trail.remove(0);
            }
        }

        let level_text = |l: i32| -> String {
            if l < 0 {
                "--".to_string()
            } else if rpm_per > 0 {
                (l * rpm_per).to_string()
            } else {
                engine.percent(l).trim_end_matches('%').to_string()
            }
        };
        let pct = |l: i32| engine.percent(l);
        let rpm = |l: i32| engine.rpm(l);
        let temp_text = |t: f64| if t.is_nan() { "--".to_string() } else { format!("{}", (t + 0.5).floor() as i64) };

        if linked || fan != FanMode::Custom {
            self.gpu = false;
        }
        let want = crate::engine::choice_of(fan);
        if self.fan_seg.selected() != Some(want) {
            let first = self.fan_seg.selected().is_none();
            self.fan_seg.select(want, !first);
        }

        // ---- header: the title and the fan readout
        let status = match fans {
            None => String::new(),
            Some(f) => {
                let top = if f[0] > 0 && pceil > 0 {
                    format!(" · {}%", (100.0 * f[0].max(f[1]) as f64 / pceil as f64).round_ties_even() as i32)
                } else {
                    String::new()
                };
                format!("{} / {}{}", level_text(f[0]), rpm(f[1].max(0)), top)
            }
        };
        ui.horizontal(|ui| {
            widgets::title(ui, "Fans");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::mono(ui, &status);
            });
        });

        // ---- the mode
        ui.add_space(24.0);
        if let Some(i) = seg(ui, &mut self.fan_seg, accent) {
            let m = FAN_MODES[i];
            let [a, b] = self.fans.value([f1_s as f64, f2_s as f64]);
            let (f1, f2) = (a as i32, b as i32);
            engine.sg().cur_mut().fan = m; // the page follows at once; the engine's own change arrives after the write
            let e = engine.clone();
            engine.post(move || e.set_fan(m, f1, f2, false));
        }

        // ---- the graph (Auto: read-only vendor curve, Curve: yours)
        ui.add_space(24.0);
        let floor_now = {
            let real = if floor_s <= pfloor { pfloor } else { floor_s };
            self.floor.value([real as f64, 0.0])[0] as i32
        };
        let user_floor = if fan == FanMode::Custom && floor_now > pfloor { floor_now } else { 0 };
        match fan {
            FanMode::Auto | FanMode::Custom => {
                let mut picked = None;
                ui.horizontal(|ui| {
                    widgets::row(ui, if fan == FanMode::Auto { "This model's curve" } else if !linked { "Fan curve" } else { "CPU curve" });
                    if fan == FanMode::Custom && !linked {
                        ui.add_space(14.0);
                        let idx = self.gpu as usize;
                        if self.which.selected() != Some(idx) {
                            let first = self.which.selected().is_none();
                            self.which.select(idx, !first);
                        }
                        picked = link_seg(ui, &mut self.which, accent);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hint = if fan == FanMode::Auto {
                            "read-only"
                        } else if linked {
                            "drag a point · shift-drag moves all"
                        } else {
                            "shift-drag moves all"
                        };
                        ui.label(RichText::new(hint).font(FontId::new(11.5, FontFamily::Monospace)).color(c32(theme::DESC)));
                    });
                });
                if let Some(i) = picked {
                    self.gpu = i == 1;
                }
                ui.add_space(14.0);

                let arr = |v: &[i32]| -> Option<[i32; 7]> { if v.len() == 7 { Some([v[0], v[1], v[2], v[3], v[4], v[5], v[6]]) } else { None } };
                let busy = self.curve.dragging() || self.curve_changed.is_some() || self.curve_pending.load(Ordering::SeqCst) > 0;
                self.curve.temps = crate::engine::CURVE_TEMPS;
                self.curve.floor = pfloor;
                self.curve.ceiling = pceil;
                self.curve.read_only = fan != FanMode::Custom;
                self.curve.user_floor = user_floor;
                if fan == FanMode::Auto {
                    if let Some(a) = arr(&engine.vendor_curve(false)) {
                        self.curve.levels = a;
                    }
                } else if !busy {
                    let src = if self.gpu { gpu_lv.clone().or_else(|| cpu_lv.clone()) } else { cpu_lv.clone() };
                    let lv = src.unwrap_or_else(|| engine.vendor_curve(self.gpu));
                    if let Some(a) = arr(&lv) {
                        self.curve.levels = a;
                    }
                }
                // UpdateCurveLive: which temperature and which level the live dot shows
                let (t, lvl) = if fan == FanMode::Custom && !linked && self.gpu {
                    (gpu_t, level2)
                } else if fan == FanMode::Custom && linked {
                    (if cpu_t.is_nan() { gpu_t } else if gpu_t.is_nan() { cpu_t } else { cpu_t.max(gpu_t) }, level1)
                } else {
                    (cpu_t, level1)
                };
                self.curve.live_temp = t;
                self.curve.live_level = lvl;
                if curve_paint::show(ui, &mut self.curve, accent).is_some() {
                    self.edit_gpu = self.gpu;
                    self.curve_changed = Some(Instant::now());
                }
                // the debounced save (C# curveDebounce): pending from here until the worker has saved it
                if let Some(t) = self.curve_changed {
                    if t.elapsed().as_millis() >= CURVE_DEBOUNCE_MS && !self.curve.dragging() {
                        self.curve_changed = None;
                        let lv = self.curve.levels;
                        let gpu = self.edit_gpu;
                        self.curve_pending.fetch_add(1, Ordering::SeqCst);
                        let pend = self.curve_pending.clone();
                        let e = engine.clone();
                        let c2 = ctx.clone();
                        engine.post(move || {
                            e.set_curve(&lv, gpu);
                            pend.fetch_sub(1, Ordering::SeqCst);
                            c2.request_repaint();
                        });
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(60));
                    }
                }
            }
            FanMode::Max => {
                let f1 = fans.map_or(0, |f| f[0].max(0));
                let f2 = fans.map_or(0, |f| f[1].max(0));
                let left = engine.max_left_seconds();
                let (mins, mins_sub) = if stop_s > 0 && left > 0.0 {
                    (((left / 60.0).ceil()) as i32, "Until it stops")
                } else {
                    (engine.max_minutes(), "Running at max")
                };
                let sub1 = format!("CPU fan{}", if f1 > 0 { format!(" · {}", pct(f1)) } else { String::new() });
                let sub2 = format!("GPU fan{}", if f2 > 0 { format!(" · {}", pct(f2)) } else { String::new() });
                let trend = self.trend();
                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        big(ui, &level_text(f1), " rpm", 15.0);
                        ui.add_space(6.0);
                        widgets::cap(ui, &sub1);
                        ui.add_space(18.0);
                    });
                    cols[1].horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.vertical(|ui| {
                            big(ui, &level_text(f2), " rpm", 15.0);
                            ui.add_space(6.0);
                            widgets::cap(ui, &sub2);
                            ui.add_space(18.0);
                        });
                    });
                });
                widgets::divider(ui);
                ui.add_space(18.0);
                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        big(ui, &temp_text(cpu_t), "°C", 18.0);
                        ui.add_space(6.0);
                        widgets::cap(ui, &format!("CPU · {trend}"));
                    });
                    cols[1].horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.vertical(|ui| {
                            big(ui, &mins.to_string(), " min", 15.0);
                            ui.add_space(6.0);
                            widgets::cap(ui, mins_sub);
                        });
                    });
                });
            }
            FanMode::Manual => {
                let [a, b] = self.fans.value([f1_s as f64, f2_s as f64]);
                let (f1, f2) = (a as i32, b as i32);
                let p1 = pct(f1).trim_end_matches('%').to_string();
                let p2 = pct(f2).trim_end_matches('%').to_string();
                let s1 = format!("{} · CPU fan", rpm(f1));
                let s2 = format!("{} · GPU fan", rpm(f2));
                ui.columns(2, |cols| {
                    cols[0].vertical(|ui| {
                        big(ui, &p1, "%", 18.0);
                        ui.add_space(6.0);
                        widgets::cap(ui, &s1);
                    });
                    cols[1].horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.vertical(|ui| {
                            big(ui, &p2, "%", 18.0);
                            ui.add_space(6.0);
                            widgets::cap(ui, &s2);
                        });
                    });
                });
            }
        }

        // ---- the options of the mode
        ui.add_space(24.0);
        match fan {
            FanMode::Auto => {
                ui.horizontal(|ui| {
                    widgets::row(ui, "Cooler fans in Eco");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(on) = toggle(ui, &mut self.eco, eco_s, accent) {
                            let e = engine.clone();
                            engine.post(move || e.set_eco_cool(on));
                        }
                    });
                });
            }
            FanMode::Custom => {
                ui.horizontal(|ui| {
                    widgets::row(ui, "Link GPU fan to CPU curve").on_hover_text("On: one curve, both fans follow the hotter chip. Off: a curve per fan.");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(on) = toggle(ui, &mut self.link, linked, accent) {
                            let e = engine.clone();
                            engine.post(move || e.set_curve_linked(on));
                        }
                    });
                });
                ui.add_space(20.0);
                // Floor
                let fmax = (pfloor + (pceil - pfloor) * 2 / 3) as f64;
                let mut fv = floor_now as f64;
                let mut moved = false;
                ui.horizontal(|ui| {
                    widgets::row(ui, "Floor").on_hover_text("The lowest speed the curve may hold, whatever the temperature");
                    ui.add_space(18.0);
                    let w = (ui.available_width() - 18.0 - 52.0).max(30.0);
                    moved = widgets::slider(ui, &mut fv, pfloor as f64, fmax.max(pfloor as f64 + 1.0), 1.0, Some(w), true, accent);
                    ui.add_space(18.0);
                    widgets::mono_val(ui, &if fv as i32 <= pfloor { "off".to_string() } else { pct(fv as i32) });
                });
                if moved {
                    self.floor.set([fv, 0.0]);
                }
                if self.floor.due(&ctx, FLOOR_DEBOUNCE_MS) {
                    let f = self.floor.v.map_or(floor_now, |v| v[0] as i32);
                    let e = engine.clone();
                    engine.post(move || e.set_curve_floor(f));
                }
                ui.add_space(20.0);
                // Ramp delay
                let mut rv = self.ramp.value([ramp_s as f64, 0.0])[0];
                let mut moved = false;
                ui.horizontal(|ui| {
                    widgets::row(ui, "Ramp delay").on_hover_text("How long the curve has to want the fans before they start, and how gently they climb after");
                    ui.add_space(18.0);
                    let w = (ui.available_width() - 18.0 - 52.0).max(30.0);
                    moved = widgets::slider(ui, &mut rv, 1.0, 10.0, 1.0, Some(w), true, accent);
                    ui.add_space(18.0);
                    widgets::mono_val(ui, &format!("{} s", rv as i32));
                });
                if moved {
                    self.ramp.set([rv, 0.0]);
                }
                if self.ramp.due(&ctx, RAMP_DEBOUNCE_MS) {
                    let r = self.ramp.v.map_or(ramp_s, |v| v[0] as i32);
                    let e = engine.clone();
                    engine.post(move || e.set_curve_ramp(r));
                }
            }
            FanMode::Max => {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        widgets::row(ui, "Back to Auto when cool");
                        ui.add_space(3.0);
                        widgets::cap(ui, &format!("Below {}° for {} minutes", cool_below, cool_secs / 60));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(on) = toggle(ui, &mut self.max_cool, maxcool_s, accent) {
                            let e = engine.clone();
                            engine.post(move || e.set_max_back_when_cool(on));
                        }
                    });
                });
                ui.add_space(20.0);
                let idx = STOP_AFTER.iter().position(|m| *m == self.stop_ovr.value([stop_s as f64, 0.0])[0] as i32);
                if let Some(idx) = idx {
                    if self.stop.selected() != Some(idx) {
                        let first = self.stop.selected().is_none();
                        self.stop.select(idx, !first);
                    }
                }
                ui.horizontal(|ui| {
                    widgets::row(ui, "Stop after");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(i) = seg(ui, &mut self.stop, accent) {
                            let m = STOP_AFTER[i];
                            self.stop_ovr.set_sent([m as f64, 0.0]);
                            let e = engine.clone();
                            engine.post(move || e.set_max_stop_after(m));
                        }
                    });
                });
            }
            FanMode::Manual => {
                let [mut a, mut b] = self.fans.value([f1_s as f64, f2_s as f64]);
                let linked_m = self.man_link.value([manlink_s as i32 as f64, 0.0])[0] > 0.5;
                let mut moved = false;
                for (n, name) in ["CPU fan", "GPU fan"].iter().enumerate() {
                    if n > 0 {
                        ui.add_space(20.0);
                    }
                    ui.horizontal(|ui| {
                        widgets::row(ui, name);
                        ui.add_space(18.0);
                        let w = (ui.available_width() - 18.0 - 52.0).max(30.0);
                        let v = if n == 0 { &mut a } else { &mut b };
                        if widgets::slider(ui, v, 0.0, pceil.max(1) as f64, 1.0, Some(w), true, accent) {
                            moved = true;
                            let nv = *v;
                            if linked_m {
                                if n == 0 { b = nv } else { a = nv }
                            }
                        }
                        ui.add_space(18.0);
                        widgets::mono_val(ui, &pct((if n == 0 { a } else { b }) as i32));
                    });
                }
                if moved {
                    self.fans.set([a, b]);
                }
                if self.fans.due(&ctx, FAN_DEBOUNCE_MS) {
                    let [x, y] = self.fans.v.unwrap_or([a, b]);
                    let (f1, f2) = (x as i32, y as i32);
                    let e = engine.clone();
                    engine.post(move || e.set_fan(FanMode::Manual, f1, f2, false));
                }
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    widgets::row(ui, "Move both together");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(on) = toggle(ui, &mut self.man_link, manlink_s, accent) {
                            let e = engine.clone();
                            engine.post(move || e.set_manual_linked(on));
                        }
                    });
                });
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.0, c32(Rgb { r: 0xF3, g: 0x82, b: 0x1D }));
                    ui.add_space(9.0);
                    let what = if guard_level > 0 { format!("at least {}", rpm(guard_level)) } else { "max fan".to_string() };
                    widgets::cap(ui, &format!("NoOmen forces {what} above {guard_hot}° CPU"));
                });
            }
        }

        // ---- footer: what is applied, and the curve action / the live temperatures
        ui.add_space(24.0);
        widgets::divider(ui);
        ui.add_space(14.0);
        let (left, right) = if fan == FanMode::Max {
            let ambient = if amb > 0 && use_chassis { format!(" · ambient {amb}°") } else { String::new() };
            (format!("Loud{ambient}"), "Ctrl+Alt+M toggles".to_string())
        } else {
            let left = if guard_active {
                let what = if guard_level > 0 { format!("at least {}", rpm(guard_level)) } else { "max fan".to_string() };
                format!("Thermal guard: {what} until cool")
            } else {
                format!("Applied to {}", engine.mode_name())
            };
            let gpu_txt = if gpu_asleep { "asleep".to_string() } else if gpu_t.is_nan() { "--".to_string() } else { format!("{}°", temp_text(gpu_t)) };
            let cpu_txt = if cpu_t.is_nan() { "--".to_string() } else { format!("{}°", temp_text(cpu_t)) };
            (left, format!("CPU {cpu_txt} · GPU {gpu_txt}"))
        };
        let action = fan == FanMode::Auto || fan == FanMode::Custom;
        ui.horizontal(|ui| {
            widgets::mono_foot(ui, &left);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if action {
                    let text = if fan == FanMode::Auto { "Edit as curve" } else { "Reset curve" };
                    if widgets::link(ui, text, accent).clicked() {
                        if fan == FanMode::Auto {
                            let e = engine.clone();
                            engine.post(move || e.seed_curve_from_vendor());
                            engine.sg().cur_mut().fan = FanMode::Custom;
                        } else {
                            let v = engine.vendor_curve(self.gpu);
                            if v.len() == 7 {
                                self.curve.levels = [v[0], v[1], v[2], v[3], v[4], v[5], v[6]];
                            }
                            let gpu = self.gpu;
                            let e = engine.clone();
                            engine.post(move || e.set_curve(&v, gpu));
                        }
                    }
                } else {
                    widgets::mono_foot(ui, &right);
                }
            });
        });
    }
}

impl Default for FansPage {
    fn default() -> Self {
        Self::new()
    }
}

/// A big-style switch row helper: the held value follows the settings unless the user just flipped it. Some(new) when flipped.
fn toggle(ui: &mut egui::Ui, held: &mut Held, real: bool, accent: Rgb) -> Option<bool> {
    let mut on = held.value([real as i32 as f64, 0.0])[0] > 0.5;
    if widgets::switch(ui, &mut on, true, accent) {
        held.set_sent([on as i32 as f64, 0.0]);
        Some(on)
    } else {
        None
    }
}

/// The Big style: 42 semibold, then the unit smaller and grey.
fn big(ui: &mut egui::Ui, value: &str, unit: &str, unit_size: f32) {
    let mut job = LayoutJob::default();
    job.append(value, 0.0, TextFormat { font_id: FontId::new(42.0, sans_semibold()), color: c32(theme::TEXT_HI), ..Default::default() });
    job.append(unit, 0.0, TextFormat { font_id: FontId::new(unit_size, FontFamily::Proportional), color: c32(theme::SUB), ..Default::default() });
    ui.label(job);
}
