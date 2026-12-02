//! Omen Lighting: the keyboard map and everything that goes with it, after Ohman's own Keyboard page
//! (ohman-rs\src\ui\keyboard_page.rs + keyboard.rs). Ohman's non-egui model `KeyboardModel` does the key geometry,
//! colours, smooth effect blend and the look of each key; this file only draws it with GPUI divs.
//!
//! What lives here: the Select row (Key / Row / Zone / All), the drawn map (click, ctrl-click for several, hover shows
//! the group one click would take), the typed hex box, and the colour state (what you painted, until the engine has
//! caught up). lighting.rs calls these and sends the writes through host.rs.

use super::host::{self, Snap};
use crate::Dashboard;
use crate::insights::{alpha, blue};
use gpui_kit::component::{ActiveTheme, StyledExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use ohman_rs::lighting::Rgb;
use ohman_rs::ui::keyboard::{KeyDef, KeyboardModel, display_order, zone_name};
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub(super) const GRAN_NAMES: [&str; 4] = ["Key", "Row", "Zone", "All"];
const GRAN_KEY: usize = 0;
const GRAN_ROW: usize = 1;
const GRAN_ZONE: usize = 2;
const GRAN_ALL: usize = 3;
const COLOR_GAP: Duration = Duration::from_millis(120);
const HOLD: Duration = Duration::from_millis(1500);
/// Ohman's page defaults: gap 5, row pitch 39. A little taller here because the window is bigger.
const GAP: f64 = 4.0;
const PITCH: f64 = 44.0;

fn recent(t: Option<Instant>) -> bool {
    t.is_some_and(|t| t.elapsed() < HOLD)
}

pub(super) struct Km {
    pub model: KeyboardModel,
    layout: Option<Arc<Vec<KeyDef>>>,
    pub gran: usize,
    /// The colours you painted, per zone, until the engine has caught up.
    local: Option<Vec<[u8; 3]>>,
    local_at: Option<Instant>,
    /// What the engine says each zone shows.
    base: Vec<[u8; 3]>,
    /// The colour the editor works on.
    pub cur: [u8; 3],
    pub hue: f64,
    pending: bool,
    sent: Option<Instant>,
    /// The newest effect frame the engine wrote.
    frame: Option<Vec<[u8; 3]>>,
    pub hex: String,
    last_hex: String,
    hex_on: bool,
    hov: Option<usize>,
    fast: bool,
    seen: Option<Instant>,
}

impl Km {
    fn new() -> Km {
        Km {
            model: KeyboardModel::new(true, GAP, PITCH),
            layout: None,
            gran: GRAN_ZONE,
            local: None,
            local_at: None,
            base: Vec::new(),
            cur: [0x3F, 0x8C, 0xFF],
            hue: 210.0,
            pending: false,
            sent: None,
            frame: None,
            hex: String::new(),
            last_hex: "\u{1}".to_string(),
            hex_on: false,
            hov: None,
            fast: false,
            seen: None,
        }
    }

    /// The colours per zone: what you just painted, else what the engine holds.
    pub fn colours(&self) -> Vec<[u8; 3]> {
        match &self.local {
            Some(l) if self.pending || recent(self.local_at) => l.clone(),
            _ => self.base.clone(),
        }
    }

    /// The keys one click takes (Ohman's Group). `n` is the position in `model.keys`.
    fn group(&self, n: usize) -> Vec<usize> {
        let Some(k) = self.model.keys.get(n) else { return Vec::new() };
        let (row, zone, index) = (k.row(), k.zone, k.index);
        self.model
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

    /// The zones that hold a selected key, sorted (Ohman's SelectedZones).
    pub fn selected_zones(&self) -> Vec<usize> {
        let mut z: Vec<usize> = Vec::new();
        for k in self.model.keys.iter() {
            if self.model.selected.contains(&k.index) && !z.contains(&k.zone) {
                z.push(k.zone);
            }
        }
        z.sort_unstable();
        z
    }

    /// True when the selection is one colour (so there is something to show in the hex field).
    pub fn one_colour(&self, colors: &[[u8; 3]]) -> bool {
        let z = self.selected_zones();
        if z.is_empty() {
            return false;
        }
        for i in 1..z.len() {
            if z[i] >= colors.len() || z[0] >= colors.len() || colors[z[0]] != colors[z[i]] {
                return false;
            }
        }
        z[0] < colors.len()
    }

    fn selection_text(&self, zones: usize) -> String {
        let n = self.model.selected.len();
        if n == 0 {
            return "Click the map to select".to_string();
        }
        if self.gran == GRAN_ALL {
            return "whole keyboard".to_string();
        }
        if self.gran == GRAN_ZONE {
            let z = self.selected_zones();
            if z.len() == zones {
                return "every zone".to_string();
            }
            let mut names: Vec<String> = Vec::new();
            for zz in display_order(zones) {
                if z.contains(&zz) {
                    names.push(zone_name(zones, zz).to_lowercase());
                }
            }
            return names.join(" + ");
        }
        format!("{} {}", n, if n == 1 { "key selected" } else { "keys selected" })
    }

    /// The editor shows the colour of the first selected zone (Ohman's SyncPickerFromSelection).
    fn sync_picker(&mut self) {
        let z = self.selected_zones();
        let colors = self.colours();
        if let Some(&z0) = z.first() {
            if let Some(c) = colors.get(z0) {
                self.cur = *c;
                if let Some(h) = hue_of(*c) {
                    self.hue = h;
                }
            }
        }
    }

    /// Ohman's Paint: the drawing changes at once, the firmware write is debounced. Nothing selected means everything.
    pub fn paint(&mut self, c: [u8; 3], hue: Option<f64>) {
        if self.model.selected.is_empty() {
            let all: Vec<usize> = self.model.keys.iter().map(|k| k.index).collect();
            for i in all {
                self.model.selected.insert(i);
            }
        }
        self.cur = c;
        if let Some(h) = hue.or_else(|| hue_of(c)) {
            self.hue = h;
        }
        let mut v = self.local.clone().unwrap_or_else(|| self.base.clone());
        for z in self.selected_zones() {
            if z < v.len() {
                v[z] = c;
            }
        }
        self.local = Some(v);
        self.local_at = Some(Instant::now());
        self.pending = true;
    }
}

/// The hue (0..360) of a colour, None for a grey (no hue to keep).
fn hue_of(c: [u8; 3]) -> Option<f64> {
    let (r, g, b) = (c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if d < 0.04 {
        return None;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    Some(h * 60.0)
}

pub(super) fn km() -> MutexGuard<'static, Km> {
    static KM: OnceLock<Mutex<Km>> = OnceLock::new();
    KM.get_or_init(|| Mutex::new(Km::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Called at the start of every Lighting render: layout, engine colours, effect frame, and the view's flags.
pub(super) fn sync(snap: &Snap, pick: bool, effect: bool, off: bool, windows: bool, level: i32) {
    let mut k = km();
    let new_layout = match (&snap.light_keys, &k.layout) {
        (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
        (Some(_), None) => true,
        _ => false,
    };
    if new_layout {
        if let Some(a) = &snap.light_keys {
            k.model.set_layout((**a).clone());
            k.layout = Some(a.clone());
            k.gran = if snap.light_per_key { GRAN_KEY } else { GRAN_ZONE };
            k.model.selected.clear();
            k.model.hover.clear();
            k.hov = None;
        }
    }
    k.base = snap.light_colors.clone();
    if let Some(f) = host::take_frame() {
        k.frame = Some(f);
    }
    k.model.selectable = pick;
    k.model.off = off;
    k.model.windows_owned = windows;
    k.model.smooth = effect;
    k.model.level = level as f64 / 100.0;
    if !pick {
        k.model.selected.clear();
        k.model.hover.clear();
        k.hov = None;
    }
    let own = k.colours();
    let colors = if effect { k.frame.clone().unwrap_or(own) } else { own };
    let rgb: Vec<Rgb> = colors.iter().map(|c| Rgb::new(c[0], c[1], c[2])).collect();
    if k.model.shown() != rgb.as_slice() {
        k.model.set_colors(&rgb, false);
    }
    k.fast = effect || k.pending;
    k.seen = Some(Instant::now());
}

/// True while the Lighting page is on screen and something moves (an effect, or a colour write waiting): the page repaints fast.
pub(crate) fn want_fast() -> bool {
    let k = km();
    k.fast && k.seen.is_some_and(|t| t.elapsed() < Duration::from_millis(500))
}

/// The colour write that is due (zones, colour): at most every 120 ms, or at once with `force`.
pub(super) fn due_color(force: bool) -> Option<(Vec<usize>, [u8; 3])> {
    let mut k = km();
    if k.pending && (force || k.sent.is_none_or(|t| t.elapsed() >= COLOR_GAP)) {
        k.pending = false;
        k.sent = Some(Instant::now());
        k.local_at = Some(Instant::now());
        Some((k.selected_zones(), k.cur))
    } else {
        None
    }
}

/// Keeps the hex field in step with the selection (Ohman's SyncSwatch): the colour when the selection is one colour, else empty.
pub(super) fn hex_sync(one: bool) {
    let mut k = km();
    let want = if one { format!("{:02x}{:02x}{:02x}", k.cur[0], k.cur[1], k.cur[2]) } else { String::new() };
    if want != k.last_hex {
        k.hex = want.clone();
        k.last_hex = want;
    }
}

// ---------------------------------------------------------------- colours for GPUI

pub(super) fn white() -> Hsla {
    hsla(0.0, 0.0, 1.0, 1.0)
}

/// Plain RGB to the GPUI colour type.
pub(super) fn gcol(c: [u8; 3]) -> Hsla {
    let r = c[0] as f32 / 255.0;
    let g = c[1] as f32 / 255.0;
    let b = c[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    let (h, s) = if d < 1e-6 {
        (0.0, 0.0)
    } else {
        let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    hsla(h, s.clamp(0.0, 1.0), l, 1.0)
}

fn rgb_arr(c: Rgb) -> [u8; 3] {
    [c.r, c.g, c.b]
}

// ---------------------------------------------------------------- the small keyboard on Home

const MINI_GAP: f64 = 2.0;
const MINI_PITCH: f64 = 15.0;

type Mini = (KeyboardModel, Option<Arc<Vec<KeyDef>>>);

/// Ohman's Home shows the keyboard in miniature on its lighting row. This is the same drawing as the Lighting tab's map, smaller, not
/// clickable, with no key letters, and with its own model so the Lighting tab's selection is not touched.
pub(super) fn mini_map(snap: &Snap) -> Option<Div> {
    static MINI: OnceLock<Mutex<Mini>> = OnceLock::new();
    let cell = MINI.get_or_init(|| Mutex::new((KeyboardModel::new(true, MINI_GAP, MINI_PITCH), None)));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    let (model, layout) = &mut *guard;
    let incoming = snap.light_keys.as_ref()?;
    let fresh = layout.as_ref().is_none_or(|l| !Arc::ptr_eq(l, incoming));
    if fresh {
        model.set_layout((**incoming).clone());
        *layout = Some(incoming.clone());
    }
    model.selectable = false;
    model.selected.clear();
    model.hover.clear();
    model.off = snap.light_mode == 0;
    model.windows_owned = snap.light_mode == 2;
    model.smooth = false;
    model.level = snap.light_level as f64 / 100.0;
    let rgb: Vec<Rgb> = snap.light_colors.iter().map(|c| Rgb::new(c[0], c[1], c[2])).collect();
    if model.shown() != rgb.as_slice() {
        model.set_colors(&rgb, false);
    }
    let keys = model.keys.clone();
    if keys.is_empty() {
        return None;
    }
    let uw = keys.iter().fold(0.0f64, |m, kd| m.max(kd.x + kd.w)).max(1.0);
    let height = model.height();
    let looks: Vec<_> = keys.iter().map(|kd| model.key_look(kd)).collect();
    drop(guard);
    let mut map = div()
        .relative()
        .w(px((uw * MINI_PITCH) as f32))
        .max_w_full()
        .h(px((height + MINI_GAP).max(20.0) as f32))
        .flex_shrink_0()
        .rounded_md()
        .overflow_hidden()
        .bg(hsla(0.0, 0.0, 0.0, 0.25));
    for (kd, look) in keys.iter().zip(looks.iter()) {
        map = map.child(
            div()
                .absolute()
                .left(relative((kd.x / uw) as f32))
                .top(px((kd.y * MINI_PITCH) as f32))
                .w(relative((kd.w / uw) as f32))
                .h(px(MINI_PITCH as f32))
                .p(px(1.))
                .child(div().size_full().rounded_sm().bg(gcol(rgb_arr(look.fill)))),
        );
    }
    Some(map)
}

// ---------------------------------------------------------------- the Select row

pub(super) fn select_row(zones: usize, per_key: bool, cx: &Context<Dashboard>) -> Div {
    let muted = cx.theme().muted_foreground;
    let (gran, text) = {
        let k = km();
        (k.gran, k.selection_text(zones))
    };
    let mut seg = div().h_flex().gap_1().p_1().rounded_lg().bg(hsla(0.0, 0.0, 0.0, 0.35));
    for (i, name) in GRAN_NAMES.iter().enumerate() {
        let on = gran == i;
        let dim = i <= GRAN_ROW && !per_key; // Key and Row need per-key hardware
        seg = seg.child(
            div()
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(if on { blue() } else { alpha(blue(), 0.0) })
                .text_color(if on {
                    white()
                } else if dim {
                    alpha(muted, 0.4)
                } else {
                    muted
                })
                .child(*name)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        if !dim {
                            let mut k = km();
                            k.gran = i;
                            k.model.selected.clear();
                            k.model.hover.clear();
                            k.hov = None;
                        }
                        cx.notify();
                    }),
                ),
        );
    }
    div()
        .h_flex()
        .items_center()
        .justify_between()
        .gap_3()
        .flex_wrap()
        .child(div().h_flex().items_center().gap_3().child(div().text_color(muted).child("Select")).child(seg))
        .child(div().text_xs().text_color(muted).child(text))
}

// ---------------------------------------------------------------- the map

/// Ohman's drawing of the keyboard. Each key is an absolutely placed div (x and width as fractions of the card, y and height in
/// pixels), with a small padding so the gap between keys still belongs to a key: there are no dead clicks.
pub(super) fn keymap(cx: &Context<Dashboard>) -> Div {
    let (keys, looks, uw, height, selectable) = {
        let k = km();
        let keys = k.model.keys.clone();
        let looks: Vec<_> = keys.iter().map(|kd| k.model.key_look(kd)).collect();
        let uw = keys.iter().fold(0.0f64, |m, kd| m.max(kd.x + kd.w)).max(1.0);
        (keys, looks, uw, k.model.height(), k.model.selectable)
    };
    let mut map = div()
        .relative()
        .w_full()
        .h(px((height + GAP).max(40.0) as f32))
        .rounded_xl()
        .overflow_hidden()
        .bg(hsla(0.0, 0.0, 0.0, 0.25));
    for (n, (kd, look)) in keys.iter().zip(looks.iter()).enumerate() {
        let selected = look.selected;
        let hovered = look.hovered;
        let legend = alpha(gcol(rgb_arr(look.legend)), look.legend_alpha as f32 / 255.0);
        let inner = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded_md()
            .bg(gcol(rgb_arr(look.fill)))
            .text_xs()
            .text_color(legend)
            .when(selected, |d| d.border_2().border_color(white()))
            .when(hovered && !selected, |d| d.border_1().border_color(alpha(white(), 0.6)))
            .child(kd.label.clone());
        let mut key = div()
            .id(("omen-key", n))
            .absolute()
            .left(relative((kd.x / uw) as f32))
            .top(px((kd.y * PITCH) as f32))
            .w(relative((kd.w / uw) as f32))
            .h(px(PITCH as f32))
            .p_0p5()
            .child(inner);
        if selectable {
            key = key
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                        click(n, ev.modifiers.control);
                        cx.notify();
                    }),
                )
                .on_hover(cx.listener(move |_, h: &bool, _, cx| {
                    hover(n, *h);
                    cx.notify();
                }));
        }
        map = map.child(key);
    }
    map
}

/// A click on key `n`: it takes the group (key, row, zone or all); ctrl adds to the selection.
fn click(n: usize, ctrl: bool) {
    let mut k = km();
    if !ctrl {
        k.model.selected.clear();
    }
    for i in k.group(n) {
        k.model.selected.insert(i);
    }
    k.sync_picker();
}

/// The pointer is over key `n` (or left it): the group a click would take is lit.
fn hover(n: usize, on: bool) {
    let mut k = km();
    if on {
        let g = k.group(n);
        k.model.hover.clear();
        for i in g {
            k.model.hover.insert(i);
        }
        k.hov = Some(n);
    } else if k.hov == Some(n) {
        k.model.hover.clear();
        k.hov = None;
    }
}

// ---------------------------------------------------------------- the hex box

thread_local! {
    static HEX_FOCUS: RefCell<Option<FocusHandle>> = const { RefCell::new(None) };
}

fn hex_focus(cx: &App) -> FocusHandle {
    HEX_FOCUS.with(|f| f.borrow_mut().get_or_insert_with(|| cx.focus_handle()).clone())
}

/// A typed colour: six hex digits.
fn parse_hex(s: &str) -> Option<[u8; 3]> {
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([p(0)?, p(2)?, p(4)?])
}

/// A key pressed while the hex box has the focus: hex digits, backspace, paste (ctrl+V), enter or escape to leave.
fn hex_key(key: &str, ctrl: bool, paste: Option<String>) {
    let mut k = km();
    if !k.hex_on {
        return;
    }
    match key {
        "backspace" => {
            k.hex.pop();
        }
        "enter" | "escape" => {
            k.hex_on = false;
        }
        _ => {
            if let Some(p) = paste {
                let clean: String = p.chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect();
                if !clean.is_empty() {
                    k.hex = clean.to_lowercase();
                }
            } else if !ctrl && key.chars().count() == 1 {
                let ch = key.chars().next().unwrap_or(' ');
                if ch.is_ascii_hexdigit() && k.hex.len() < 6 {
                    k.hex.push(ch.to_ascii_lowercase());
                }
            }
        }
    }
    if let Some(c) = parse_hex(&k.hex) {
        k.last_hex = k.hex.to_lowercase();
        k.paint(c, None);
    }
}

/// The colour chip and the box you type the hex colour into. `shown` is the colour to show (None = no single colour).
pub(super) fn hex_box(shown: Option<[u8; 3]>, cx: &Context<Dashboard>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let handle = hex_focus(cx);
    let h2 = handle.clone();
    let (text, active) = {
        let k = km();
        (k.hex.clone(), k.hex_on)
    };
    let shown_text = if active { format!("{text}|") } else if text.is_empty() { "\u{2014}".to_string() } else { text };
    div()
        .id("omen-hex")
        .track_focus(&handle)
        .h_flex()
        .items_center()
        .gap_2()
        .w(px(176.))
        .h(px(34.))
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(if active { blue() } else { cx.theme().border })
        .bg(hsla(0.0, 0.0, 0.0, 0.3))
        .cursor_pointer()
        .child(
            div()
                .w(px(28.))
                .h(px(22.))
                .flex_shrink_0()
                .rounded_sm()
                .bg(shown.map_or(alpha(muted, 0.2), gcol)),
        )
        .child(div().text_color(muted).child("#"))
        .child(div().child(shown_text))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, _, window, cx| {
                km().hex_on = true;
                window.focus(&h2, cx);
                cx.notify();
            }),
        )
        .on_mouse_down_out(cx.listener(|_, _, _, cx| {
            let mut k = km();
            if k.hex_on {
                k.hex_on = false;
                drop(k);
                cx.notify();
            }
        }))
        .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
            let ctrl = ev.keystroke.modifiers.control;
            let paste = if ctrl && ev.keystroke.key == "v" { cx.read_from_clipboard().and_then(|i| i.text()) } else { None };
            hex_key(&ev.keystroke.key, ctrl, paste);
            cx.notify();
        }))
}
