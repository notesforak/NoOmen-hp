// SPDX-License-Identifier: GPL-3.0-or-later
// The Keyboard page (item 7d): Ui.xaml PageKbd + Ui.cs BuildKeyboard, Group, SelectGroup, SelectedZones, UpdateSelectionText, Paint,
// SyncSwatch, OneColour, SyncPickerFromSelection, OnFrame, ApplyEditorState, RefreshLighting. Only built with `--features gui`.
//
// PORT-NOTE (deviations, same behaviour as far as egui allows):
//  * immediate mode: no `syncing` flag. The colours the user just painted are kept in `local` for 700 ms (or until the debounced
//    write has been sent) so the engine's asynchronous write cannot snap the drawing back; level and speed use `Slide` the same way.
//  * the debounces are the C# ones: colour 120 ms, brightness 200 ms, speed 200 ms.
//  * the effect frames arrive through Engine::on_frame_changed (worker thread) into `frames`; the page takes the newest one each frame.
//    That engine hook holds ONE handler: this page registers it in `new`. The Home mini keyboard must read `frames` from here, not
//    register its own.
//  * the small Segoe icons in front of the colour chip and the brightness slider are left out (the embedded fonts have no such glyphs).

use crate::engine::Engine;
use crate::lighting::{LightKind, Lighting, Rgb, WinLighting};
use crate::ui::controls::{LinkSeg, Seg, SegKind, StripPicker};
use crate::ui::controls_paint::{link_seg, seg, strip_picker};
use crate::ui::keyboard::{display_order, zone_name, KeyboardModel};
use crate::ui::keyboard_paint;
use crate::ui::skin::c32;
use crate::ui::theme::{self, Choice, LIGHT_NAMES};
use crate::ui::widgets;
use eframe::egui::{self, pos2, vec2, Align, Align2, FontFamily, FontId, Layout, Rect, Sense, Stroke, StrokeKind, UiBuilder};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GRAN_NAMES: [&str; 4] = ["Key", "Row", "Zone", "All"];
const GRAN_KEY: usize = 0;
const GRAN_ROW: usize = 1;
const GRAN_ZONE: usize = 2;
const GRAN_ALL: usize = 3;
const COLOR_DEBOUNCE_MS: u128 = 120;
const SLIDER_DEBOUNCE_MS: u128 = 200;
const HOLD: Duration = Duration::from_millis(700);
const FX_NAMES: [&str; 4] = ["static", "breathe", "cycle", "wave"];

/// A slider value the user just set: shown instead of the settings until its write has had time to land.
struct Slide {
    v: Option<f64>,
    at: Instant,
    dirty: bool,
}

impl Slide {
    fn new() -> Slide {
        Slide { v: None, at: Instant::now(), dirty: false }
    }
    fn value(&mut self, real: f64) -> f64 {
        match self.v {
            Some(v) if self.dirty || self.at.elapsed() < HOLD => v,
            _ => {
                self.v = None;
                real
            }
        }
    }
    fn set(&mut self, v: f64) {
        self.v = Some(v);
        self.at = Instant::now();
        self.dirty = true;
    }
    /// The value to send, once, when the debounce has run out and the pointer is up.
    fn due(&mut self, ctx: &egui::Context, ms: u128) -> Option<f64> {
        if !self.dirty {
            return None;
        }
        if self.at.elapsed().as_millis() >= ms && !ctx.input(|i| i.pointer.any_down()) {
            self.dirty = false;
            self.at = Instant::now();
            return self.v;
        }
        ctx.request_repaint_after(Duration::from_millis(60));
        None
    }
}

pub struct KeyboardPage {
    modes: LinkSeg,
    gran_seg: Seg,
    big: KeyboardModel,
    hue: StripPicker,
    shade: StripPicker,
    built: bool,
    gran: usize,
    cur_color: Rgb,
    hex_text: String,
    last_hex: String,
    /// The colours the user painted, until the engine has caught up.
    local: Option<Vec<Rgb>>,
    local_at: Instant,
    /// A colour write is pending since this moment (C# colorDebounce).
    color_due: Option<Instant>,
    level: Slide,
    speed: Slide,
    /// The newest effect frame the engine wrote (C# FrameChanged).
    pub frames: Arc<Mutex<Option<Vec<Rgb>>>>,
}

impl KeyboardPage {
    pub fn new(engine: &Arc<Engine>) -> KeyboardPage {
        let tips: [Option<&str>; 6] = [
            None,
            None,
            Some("The zone colours pulse"),
            Some("Every zone through the spectrum together"),
            Some("The spectrum travels across the zones"),
            Some("Hand the keyboard to Windows Dynamic Lighting"),
        ];
        let modes = LinkSeg::new(&LIGHT_NAMES, 22.0, 13.5, 4.0, &tips);
        let gran_seg = Seg::new(&GRAN_NAMES, &[None, None, None, None], SegKind::Row);
        let frames: Arc<Mutex<Option<Vec<Rgb>>>> = Arc::new(Mutex::new(None));
        let sink = frames.clone();
        engine.on_frame_changed(move |f: &[Rgb]| {
            *sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(f.to_vec());
        });
        KeyboardPage {
            modes,
            gran_seg,
            big: KeyboardModel::new(true, 5.0, 39.0),
            hue: StripPicker::new(36, false),
            shade: StripPicker::new(30, true),
            built: false,
            gran: GRAN_ZONE,
            cur_color: Rgb { r: 0x3F, g: 0x8C, b: 0xFF },
            hex_text: String::new(),
            last_hex: String::from("\u{1}"),
            local: None,
            local_at: Instant::now(),
            color_due: None,
            level: Slide::new(),
            speed: Slide::new(),
            frames,
        }
    }

    /// C# BuildKeyboard: the drawing and the controls that depend on what this keyboard can do.
    fn build(&mut self, light: &Arc<dyn Lighting>) {
        self.big.set_layout(light.drawing());
        if light.inert() {
            for i in 1..=4 {
                self.modes.set_enabled(i, false, "This keyboard offers no lighting interface NoOmen can drive; see the note below");
            }
        }
        if light.is_mcu() {
            self.modes.set_enabled(5, false, "Windows Dynamic Lighting cannot drive this keyboard");
        }
        // what one click takes. Key and Row need per-key hardware; the firmware's zone table cannot address one key.
        let per_key = light.kind() == LightKind::PerKey && light.zones() > 4;
        self.gran_seg.set_enabled(GRAN_KEY, per_key, "This keyboard lights in zones, not per key");
        self.gran_seg.set_enabled(GRAN_ROW, per_key, "This keyboard lights in zones, not per key");
        self.gran = if per_key { GRAN_KEY } else { GRAN_ZONE };
        self.gran_seg.select(self.gran, false);
        self.built = true;
    }

    /// C# Group: the keys one click takes.
    fn group(&self, key: usize) -> Vec<usize> {
        let Some(k) = self.big.keys.get(key) else {
            return Vec::new();
        };
        let (row, zone, index) = (k.row(), k.zone, k.index);
        self.big
            .keys
            .iter()
            .filter(|x| match self.gran {
                GRAN_ALL => true,
                GRAN_ROW => x.row() == row,
                GRAN_ZONE => x.zone == zone,
                _ => x.index == index,
            })
            .map(|x| x.index)
            .collect()
    }

    /// C# SelectedZones: the zones that hold a selected key, sorted.
    fn selected_zones(&self) -> Vec<usize> {
        let mut z: Vec<usize> = Vec::new();
        for k in self.big.keys.iter() {
            if self.big.selected.contains(&k.index) && !z.contains(&k.zone) {
                z.push(k.zone);
            }
        }
        z.sort_unstable();
        z
    }

    /// C# OneColour: true when the selection is one colour, so there is something to show in the field.
    fn one_colour(&self, colors: &[Rgb]) -> bool {
        let z = self.selected_zones();
        if z.is_empty() {
            return false;
        }
        for i in 1..z.len() {
            if z[i] >= colors.len() || z[0] >= colors.len() {
                return false;
            }
            if colors[z[0]] != colors[z[i]] {
                return false;
            }
        }
        true
    }

    /// C# UpdateSelectionText.
    fn selection_text(&self, zones: usize) -> String {
        let n = self.big.selected.len();
        if n == 0 {
            return "Click the map to select".to_string();
        }
        if self.gran == GRAN_ALL {
            return "whole keyboard".to_string();
        }
        if self.gran == GRAN_ZONE {
            let z = self.selected_zones();
            let mut names: Vec<String> = Vec::new();
            for zz in display_order(zones) {
                if z.contains(&zz) {
                    names.push(zone_name(zones, zz).to_lowercase());
                }
            }
            return if z.len() == zones { "every zone".to_string() } else { names.join(" + ") };
        }
        format!("{} {}", n, if n == 1 { "key selected" } else { "keys selected" })
    }

    /// C# SyncPickerFromSelection: the picker shows the colour of the first selected zone.
    fn sync_picker(&mut self, colors: &[Rgb]) {
        let z = self.selected_zones();
        if !z.is_empty() && colors.len() > z[0] {
            self.cur_color = colors[z[0]];
        }
    }

    /// C# Paint: the drawing updates at once, the firmware write is debounced. Nothing selected means everything.
    fn paint(&mut self, base: &[Rgb], c: Rgb) {
        if self.big.selected.is_empty() {
            let all: Vec<usize> = self.big.keys.iter().map(|k| k.index).collect();
            for i in all {
                self.big.selected.insert(i);
            }
        }
        self.cur_color = c;
        let mut v = self.local.clone().unwrap_or_else(|| base.to_vec());
        for z in self.selected_zones() {
            if z < v.len() {
                v[z] = c;
            }
        }
        self.big.set_colors(&v, false);
        self.local = Some(v);
        self.local_at = Instant::now();
        self.color_due = Some(Instant::now());
    }

    pub fn show(&mut self, ui: &mut egui::Ui, engine: &Arc<Engine>, accent: Rgb) {
        let ctx = ui.ctx().clone();
        let Some(light) = engine.light() else {
            widgets::title(ui, "Keyboard");
            ui.add_space(24.0);
            widgets::hint(ui, "No keyboard lighting was found on this machine.");
            return;
        };
        if !self.built {
            self.build(&light);
        }

        // ---- what the settings say (C# ApplyEditorState)
        let (s_light, fx, s_level, s_speed) = {
            let s = engine.sg();
            (s.light, s.light_effect.clamp(0, 3), s.light_level, s.light_speed)
        };
        let inert = light.inert();
        let mut m = s_light;
        // A per-key board answers every firmware lighting call and lights nothing by them, so none of our own modes can be offered:
        // Windows Dynamic Lighting talks to the keyboard directly and is the only one that works there.
        if inert {
            m = if s_light == 2 { 2 } else { 0 };
        }
        // A Primax keyboard nobody has asked us to light yet shows its own lighting, and no mode is ours.
        let untouched = engine.light_untouched();
        if untouched {
            m = -1;
        }
        let lit = m == 1;
        let pick = lit && (fx == 0 || fx == 1);
        let effect = lit && fx != 0;
        let level_inline = pick && !effect;
        let zones = light.zones();
        let desc = light.describe();

        if !untouched {
            let want = Choice::of_light(m, fx);
            if self.modes.selected() != Some(want) {
                let first = self.modes.selected().is_none();
                self.modes.select(want, !first);
            }
        }

        let level_v = self.level.value(s_level.max(5) as f64);
        let speed_v = self.speed.value(s_speed as f64);
        self.big.selectable = pick;
        self.big.off = m <= 0;
        self.big.windows_owned = m == 2;
        self.big.smooth = effect;
        self.big.level = level_v / 100.0;
        if !pick {
            self.big.selected.clear();
            self.big.hover.clear();
        }

        // ---- the colours on the drawing: effects repaint from the engine's frames, the rest from what the zones hold
        let eng_colors = engine.light_colors();
        let colors: Vec<Rgb> = match &self.local {
            Some(l) if self.color_due.is_some() || self.local_at.elapsed() < HOLD => l.clone(),
            _ => {
                self.local = None;
                eng_colors.clone()
            }
        };
        if effect {
            let frame = self.frames.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(f) = frame {
                self.big.set_colors(&f, true);
            } else if self.big.shown().is_empty() {
                self.big.set_colors(&eng_colors, false);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.big.shown() != colors.as_slice() {
            self.big.set_colors(&colors, false);
        }

        // ---- header: the title and the status
        let fx_name = FX_NAMES[fx as usize];
        let status = if untouched {
            "per-key · keyboard's own lighting".to_string()
        } else if inert && m != 2 {
            "per-key · no interface we can drive".to_string()
        } else if m == 2 {
            "windows lighting".to_string()
        } else if m == 0 {
            "backlight off".to_string()
        } else if fx >= 2 {
            format!("{} · {} · own colours", desc, fx_name)
        } else {
            format!("{} · {}", desc, fx_name)
        };
        ui.horizontal(|ui| {
            widgets::title(ui, "Keyboard");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                widgets::mono(ui, &status);
            });
        });

        // ---- the mode
        ui.add_space(24.0);
        if let Some(i) = link_seg(ui, &mut self.modes, accent) {
            let (nm, nfx) = (Choice::light_mode(i), Choice::light_effect(i));
            {
                let mut s = engine.sg();
                s.light = nm;
                s.light_effect = nfx;
                if light.is_mcu() {
                    s.mcu_light_chosen = true; // show the editor now, not after the write
                }
            }
            let e = engine.clone();
            engine.post(move || e.set_light(nm, nfx, false));
        }

        // ---- what a click selects, and what is selected
        if pick {
            ui.add_space(22.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Select").font(FontId::new(13.0, FontFamily::Proportional)).color(c32(theme::SEG_TEXT)));
                ui.add_space(10.0);
                if let Some(i) = seg(ui, &mut self.gran_seg, accent) {
                    self.gran = i;
                    self.big.selected.clear();
                    self.big.hover.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(self.selection_text(zones)).font(FontId::new(11.5, FontFamily::Monospace)).color(c32(theme::DESC)),
                    );
                });
            });
        }

        // ---- the drawing
        ui.add_space(22.0);
        let ev = keyboard_paint::show(ui, &mut self.big, None);
        if let Some(h) = ev.hovered {
            self.big.hover.clear();
            if let Some(k) = h {
                for i in self.group(k) {
                    self.big.hover.insert(i);
                }
            }
        }
        if let Some(Some(k)) = ev.clicked {
            let add = ctx.input(|i| i.modifiers.ctrl);
            if !add {
                self.big.selected.clear();
            }
            for i in self.group(k) {
                self.big.selected.insert(i);
            }
            self.sync_picker(&colors);
        }

        // ---- the editor: colour for the per-zone modes, speed + brightness for the effects
        ui.add_space(22.0);
        widgets::divider(ui);
        ui.add_space(18.0);
        if pick {
            self.colour_editor(ui, &colors, level_inline, level_v, accent);
        }
        if effect {
            if pick {
                ui.add_space(18.0);
            }
            self.effect_editor(ui, speed_v, level_v, accent);
        }
        if !lit {
            let win_here = WinLighting::present() || engine.hw.is_demo();
            let text = if untouched {
                "The keyboard is showing its own lighting; NoOmen has not written to it. Pick a mode to light it from here.".to_string()
            } else if inert && m != 2 {
                format!(
                    "NoOmen cannot light this keyboard. HP's firmware interface answers for per-key boards but does nothing, and this keyboard offers no lighting interface of its own.{} Use the Report issue button in Settings and open an issue with what it makes.",
                    if WinLighting::keyboard_found() { " Windows Dynamic Lighting can still light it." } else { "" }
                )
            } else if m == 0 {
                "The backlight is off. Pick a mode to turn it back on, or press the keyboard backlight key.".to_string()
            } else if win_here {
                "Windows Dynamic Lighting has the keyboard. Its colours and effects come from Windows settings.".to_string()
            } else {
                "No Dynamic Lighting device for this keyboard was found; Windows cannot drive it.".to_string()
            };
            widgets::hint(ui, &text);
            if m == 2 {
                ui.add_space(10.0);
                if widgets::link(ui, "Open Windows lighting settings", accent).clicked() {
                    let r = std::process::Command::new("cmd").args(["/C", "start", "", "ms-settings:personalization-lighting"]).spawn();
                    if let Err(e) = r {
                        crate::log::write(&format!("Cannot open Windows settings: {}", e));
                    }
                }
            }
        }

        // ---- the debounced writes (C# colorDebounce, levelDebounce, speedDebounce)
        if let Some(t) = self.color_due {
            if t.elapsed().as_millis() >= COLOR_DEBOUNCE_MS {
                self.color_due = None;
                self.local_at = Instant::now();
                let zs = self.selected_zones();
                let v = self.cur_color;
                let e = engine.clone();
                engine.post(move || e.set_light_color(Some(&zs), v));
            } else {
                ctx.request_repaint_after(Duration::from_millis(40));
            }
        }
        if let Some(v) = self.level.due(&ctx, SLIDER_DEBOUNCE_MS) {
            let e = engine.clone();
            engine.post(move || e.set_light_level(v as i32));
        }
        if let Some(v) = self.speed.due(&ctx, SLIDER_DEBOUNCE_MS) {
            let e = engine.clone();
            engine.post(move || e.set_light_speed(v as i32));
        }
    }

    /// The colour block: chip + hex field (+ brightness) on the left, hue and shade strips on the right.
    fn colour_editor(&mut self, ui: &mut egui::Ui, colors: &[Rgb], level_inline: bool, level_v: f64, accent: Rgb) {
        let one = self.one_colour(colors);
        // C# SyncSwatch
        self.hue.current = if one { Some(self.cur_color) } else { None };
        self.shade.current = if one { Some(self.cur_color) } else { None };
        self.shade.hue = if one { self.cur_color.to_hsv().0 } else { 210.0 };
        let want = if one { self.cur_color.hex().to_lowercase() } else { String::new() };
        if want != self.last_hex {
            self.hex_text = want.clone();
            self.last_hex = want;
        }

        let avail = ui.available_width();
        let top = ui.cursor().min;
        let (left_w, gap) = (176.0_f32, 12.0_f32);
        let right_w = (avail - left_w - gap).max(100.0);
        let mut lui = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(left_w, 400.0))).layout(Layout::top_down(Align::Min)));
        let mut rui = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(pos2(top.x + left_w + gap, top.y), vec2(right_w, 400.0))).layout(Layout::top_down(Align::Min)),
        );
        lui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        rui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        // the right column: hue, then shade
        let mut picked: Option<Rgb> = None;
        if let Some(c) = strip_picker(&mut rui, &self.hue) {
            picked = Some(c);
        }
        if let Some(c) = strip_picker(&mut rui, &self.shade) {
            picked = Some(c);
        }

        // the left column is centred against the strips: with the brightness row gone the chip sits level with their middle
        let strips_h = 2.0 * StripPicker::HEIGHT as f32;
        let left_h = 34.0 + if level_inline { 32.0 } else { 0.0 };
        lui.add_space(((strips_h - left_h) / 2.0).max(0.0));
        let (rect, _) = lui.allocate_exact_size(vec2(left_w, 34.0), Sense::hover());
        let bx = Rect::from_min_max(pos2(rect.min.x + 21.0, rect.min.y), rect.max);
        let p = lui.painter();
        p.rect_filled(bx, 0.0, c32(theme::SUNKEN));
        p.rect_stroke(bx, 0.0, Stroke::new(1.0, c32(theme::LINE)), StrokeKind::Inside);
        let chip = Rect::from_min_size(bx.min + vec2(1.0, 1.0), vec2(40.0, 32.0));
        p.rect_filled(chip, 0.0, c32(if one { self.cur_color } else { Rgb { r: 0x2C, g: 0x28, b: 0x25 } }));
        p.text(pos2(bx.min.x + 50.0, bx.center().y), Align2::LEFT_CENTER, "#", FontId::new(13.5, FontFamily::Monospace), c32(theme::FOOT));
        let mut fui = lui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(bx.min.x + 58.0, bx.min.y + 2.0), vec2(bx.width() - 62.0, 30.0))));
        if widgets::field(&mut fui, &mut self.hex_text, 80.0) {
            self.hex_text = self.hex_text.chars().filter(|c| *c != '#').take(6).collect();
            if let Some(c) = Rgb::try_parse(self.hex_text.trim()) {
                picked = Some(c);
                self.last_hex = self.hex_text.to_lowercase();
            }
        }
        if level_inline {
            lui.add_space(6.0);
            lui.horizontal(|ui| {
                ui.add_space(21.0);
                let mut v = level_v;
                if widgets::slider(ui, &mut v, 5.0, 100.0, 5.0, Some(left_w - 21.0 - 44.0), true, accent) {
                    self.level.set(v);
                }
                widgets::mono_val(ui, &format!("{}%", level_v as i32));
            });
        }

        if let Some(c) = picked {
            self.paint(colors, c);
        }
        let h = lui.min_rect().height().max(rui.min_rect().height());
        ui.allocate_space(vec2(avail, h));
    }

    /// The effect block: speed and brightness side by side.
    fn effect_editor(&mut self, ui: &mut egui::Ui, speed_v: f64, level_v: f64, accent: Rgb) {
        let avail = ui.available_width();
        let top = ui.cursor().min;
        let col_w = ((avail - 32.0) / 2.0).max(100.0);
        let mut a = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(top, vec2(col_w, 40.0))).layout(Layout::top_down(Align::Min)));
        let mut b = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_size(pos2(top.x + col_w + 32.0, top.y), vec2(col_w, 40.0))).layout(Layout::top_down(Align::Min)),
        );
        a.horizontal(|ui| {
            widgets::row(ui, "Speed");
            ui.add_space(12.0);
            let mut v = speed_v;
            if widgets::slider(ui, &mut v, 1.0, 5.0, 1.0, Some(col_w - 70.0 - 44.0), true, accent) {
                self.speed.set(v);
            }
            widgets::mono_val(ui, &format!("{}", speed_v as i32));
        });
        b.horizontal(|ui| {
            widgets::row(ui, "Brightness");
            ui.add_space(12.0);
            let mut v = level_v;
            if widgets::slider(ui, &mut v, 5.0, 100.0, 5.0, Some(col_w - 90.0 - 44.0), true, accent) {
                self.level.set(v);
            }
            widgets::mono_val(ui, &format!("{}%", level_v as i32));
        });
        let h = a.min_rect().height().max(b.min_rect().height());
        ui.allocate_space(vec2(avail, h));
    }
}
