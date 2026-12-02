// SPDX-License-Identifier: GPL-3.0-or-later
// The in-game pill (BenchUi.cs `BenchPill`, item 8b): the small pill over the game with the phase and the time. Click-through, never
// activated, kept on top. It shows while warming up, goes away a couple of seconds before measuring (a window over a borderless game can drop
// it out of independent flip and cost frames) and comes back for the result. Over a game in exclusive fullscreen nothing can show without
// injecting into it, so the start and end also have a sound (bench/games.rs Cues). Only built with `--features gui`.
//
// PORT-NOTE: like the key OSD (ui/flash.rs) this is a plain Win32 layered window on a thread of its own, not an egui viewport: the panel is
// usually hidden in the tray while a game runs, and a hidden egui window draws no frames. The pill is drawn once per change on the card
// canvas (IBM Plex Mono, same as the C# Ink.Mono 11) and shown with UpdateLayeredWindow; the whole box has the C# alpha 0xD1 (a hair
// dimmer text than WPF, which drew opaque text on the translucent box).
// PORT-NOTE: same window styles as the C#: TRANSPARENT | TOOLWINDOW | NOACTIVATE | TOPMOST. It is put back on top once a second (a launcher's
// toast or the Game Bar can land above it). Position: 16 px in from the top-left of the game's monitor (work area when there is no game).
// Plain Win32 declared by hand (no extra windows-crate features). Used through `display` / `off` / `timed` / `stop`.

use crate::lighting::Rgb;
use crate::ui::card_canvas::{fit, line_h, text_w, Canvas, Face};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What the pill shows (BenchPill.Display's arguments).
#[derive(Clone, Debug)]
pub struct PillSpec {
    /// The game's window (0 = none): the pill goes to that window's monitor.
    pub game: isize,
    pub dot: Rgb,
    pub phase: String,
    pub phase_color: Rgb,
    pub value: String,
    pub extra: String,
    /// 0..1, or below 0 for no bar.
    pub progress: f64,
    pub bar: Rgb,
    /// Hide itself after this many seconds (0 = stay until `off`).
    pub seconds: u32,
}

// ---------------------------------------------------------------- Win32

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SizeI {
    cx: i32,
    cy: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RectI {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
struct BlendFunction {
    op: u8,
    flags: u8,
    alpha: u8,
    format: u8,
}
#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    xppm: i32,
    yppm: i32,
    clr_used: u32,
    clr_important: u32,
}
#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}
#[repr(C)]
struct WndClassExW {
    size: u32,
    style: u32,
    proc_: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
    icon_sm: isize,
}
#[repr(C)]
#[derive(Default)]
struct MsgPill {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "RegisterClassExW"]
    fn RegisterClassExWPill(wc: *const WndClassExW) -> u16;
    #[link_name = "CreateWindowExW"]
    fn CreateWindowExWPill(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, inst: isize, param: *mut c_void) -> isize;
    #[link_name = "DefWindowProcW"]
    fn DefWindowProcPill(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    #[link_name = "ShowWindow"]
    fn ShowWindowPill(hwnd: isize, cmd: i32) -> i32;
    #[link_name = "DestroyWindow"]
    fn DestroyWindowPill(hwnd: isize) -> i32;
    #[link_name = "UpdateLayeredWindow"]
    fn UpdateLayeredWindowPill(hwnd: isize, dst_dc: isize, dst: *const Point, size: *const SizeI, src_dc: isize, src: *const Point, key: u32, blend: *const BlendFunction, flags: u32) -> i32;
    #[link_name = "GetDC"]
    fn GetDcPill(hwnd: isize) -> isize;
    #[link_name = "ReleaseDC"]
    fn ReleaseDcPill(hwnd: isize, dc: isize) -> i32;
    #[link_name = "PeekMessageW"]
    fn PeekMessageWPill(msg: *mut MsgPill, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
    #[link_name = "TranslateMessage"]
    fn TranslateMessagePill(msg: *const MsgPill) -> i32;
    #[link_name = "DispatchMessageW"]
    fn DispatchMessageWPill(msg: *const MsgPill) -> isize;
    #[link_name = "SystemParametersInfoW"]
    fn SystemParametersInfoWPill(action: u32, param: u32, pv: *mut c_void, winini: u32) -> i32;
    #[link_name = "SetWindowPos"]
    fn SetWindowPosPill(hwnd: isize, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    #[link_name = "GetWindow"]
    fn GetWindowPill(hwnd: isize, cmd: u32) -> isize;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    #[link_name = "CreateCompatibleDC"]
    fn CreateCompatibleDcPill(dc: isize) -> isize;
    #[link_name = "DeleteDC"]
    fn DeleteDcPill(dc: isize) -> i32;
    #[link_name = "CreateDIBSection"]
    fn CreateDibSectionPill(dc: isize, bmi: *const BitmapInfo, usage: u32, bits: *mut *mut c_void, section: isize, offset: u32) -> isize;
    #[link_name = "SelectObject"]
    fn SelectObjectPill(dc: isize, obj: isize) -> isize;
    #[link_name = "DeleteObject"]
    fn DeleteObjectPill(obj: isize) -> i32;
    #[link_name = "GetDeviceCaps"]
    fn GetDeviceCapsPill(dc: isize, index: i32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetModuleHandleW"]
    fn GetModuleHandleWPill(name: *const u16) -> isize;
}

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const ULW_ALPHA: u32 = 2;
const SPI_GETWORKAREA: u32 = 0x0030;
const LOGPIXELSX: i32 = 88;
const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOACTIVATE: u32 = 0x10;
const GW_HWNDPREV: u32 = 3;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- layout and painting (pure, tested)

const BOX_ALPHA: f32 = 0xD1 as f32 / 255.0; // Color.FromArgb(0xD1, 0x0F, 0x0D, 0x0B)
const BOX_BG: Rgb = Rgb { r: 0x0F, g: 0x0D, b: 0x0B };
const TEXT_HI: Rgb = Rgb { r: 0xED, g: 0xEA, b: 0xE8 };
const STATUS: Rgb = Rgb { r: 0x8A, g: 0x85, b: 0x81 };

struct Metrics {
    k: f32,
    w: i32,
    pill_h: i32,
    h: i32,
    phase_w: f32,
    value_w: f32,
    extra: String,
    extra_w: f32,
    has_bar: bool,
}

/// Border Height 26 (radius 13), Padding (10, 0, 12, 0), mark 7 + margin 8, value / extra 8 left of themselves, extra at most 300 wide,
/// then the 2 px track 4 below. `k` is the DPI scale.
fn metrics(s: &PillSpec, k: f32) -> Metrics {
    let size = 11.0 * k;
    let phase_w = text_w(Face::Mono, size, &s.phase, 0.0);
    let value_w = if s.value.is_empty() { 0.0 } else { text_w(Face::Mono, size, &s.value, 0.0) };
    let extra = if s.extra.is_empty() { String::new() } else { fit(Face::Mono, size, &s.extra, 300.0 * k) };
    let extra_w = if extra.is_empty() { 0.0 } else { text_w(Face::Mono, size, &extra, 0.0) };
    let mut inner = 10.0 * k + 7.0 * k + 8.0 * k + phase_w + 12.0 * k;
    if value_w > 0.0 {
        inner += 8.0 * k + value_w;
    }
    if extra_w > 0.0 {
        inner += 8.0 * k + extra_w;
    }
    let pill_h = (26.0 * k).round() as i32;
    let has_bar = s.progress >= 0.0;
    let h = if has_bar { pill_h + (4.0 * k).round() as i32 + (2.0 * k).round().max(1.0) as i32 } else { pill_h };
    Metrics { k, w: inner.ceil() as i32, pill_h, h, phase_w, value_w, extra, extra_w, has_bar }
}

fn sdf_rrect(x: f64, y: f64, w: f64, h: f64, r: f64) -> f64 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The pill as premultiplied BGRA, top-down, `m.w` x `m.h`.
fn compose(s: &PillSpec, m: &Metrics) -> Option<Vec<u8>> {
    let k = m.k;
    let (w, h) = (m.w as usize, m.h as usize);
    let mut cv = Canvas::new(m.w as u32, m.pill_h as u32, BOX_BG)?;
    let size = 11.0 * k;
    let lh = line_h(Face::Mono, size);
    let ty = (m.pill_h as f32 - lh) / 2.0;
    let mut x = 10.0 * k;
    cv.diamond(x + 3.5 * k, m.pill_h as f32 / 2.0, 7.0 * k, 1.0 * k, s.dot);
    x += 7.0 * k + 8.0 * k;
    cv.text(Face::Mono, size, x, ty, &s.phase, s.phase_color, 0.0);
    x += m.phase_w;
    if m.value_w > 0.0 {
        x += 8.0 * k;
        cv.text(Face::Mono, size, x, ty, &s.value, TEXT_HI, 0.0);
        x += m.value_w;
    }
    if m.extra_w > 0.0 {
        x += 8.0 * k;
        cv.text(Face::Mono, size, x, ty, &m.extra, STATUS, 0.0);
    }
    let px = cv.pm.data();
    let mut out = vec![0u8; w * h * 4];
    let radius = m.pill_h as f64 / 2.0;
    for y in 0..m.pill_h as usize {
        for xx in 0..w {
            let d = sdf_rrect(xx as f64 + 0.5, y as f64 + 0.5, w as f64, m.pill_h as f64, radius);
            let cov = (0.5 - d).clamp(0.0, 1.0) as f32;
            let a = cov * BOX_ALPHA;
            let i = (y * w + xx) * 4;
            let (r, g, b) = (px[i] as f32 / 255.0, px[i + 1] as f32 / 255.0, px[i + 2] as f32 / 255.0);
            out[i] = (b * a * 255.0).round() as u8;
            out[i + 1] = (g * a * 255.0).round() as u8;
            out[i + 2] = (r * a * 255.0).round() as u8;
            out[i + 3] = (a * 255.0).round() as u8;
        }
    }
    if m.has_bar {
        let top = m.pill_h as usize + (4.0 * k).round() as usize;
        let th = ((2.0 * k).round() as usize).max(1);
        let on = ((s.progress.clamp(0.0, 1.0)) * w as f64).round() as usize;
        for y in top..(top + th).min(h) {
            for xx in 0..w {
                let i = (y * w + xx) * 4;
                if xx < on {
                    out[i] = s.bar.b;
                    out[i + 1] = s.bar.g;
                    out[i + 2] = s.bar.r;
                    out[i + 3] = 255;
                } else {
                    // Color.FromArgb(0x1F, 0xFF, 0xFF, 0xFF), premultiplied
                    out[i] = 0x1F;
                    out[i + 1] = 0x1F;
                    out[i + 2] = 0x1F;
                    out[i + 3] = 0x1F;
                }
            }
        }
    }
    Some(out)
}

fn dpi_scale() -> f32 {
    unsafe {
        let dc = GetDcPill(0);
        if dc == 0 {
            return 1.0;
        }
        let dpi = GetDeviceCapsPill(dc, LOGPIXELSX);
        ReleaseDcPill(0, dc);
        if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 }
    }
}

// ---------------------------------------------------------------- the window

/// The bitmap in a DC.
struct Bitmap {
    dc: isize,
    bmp: isize,
    old: isize,
    w: i32,
    h: i32,
}

impl Bitmap {
    fn free(self) {
        unsafe {
            SelectObjectPill(self.dc, self.old);
            DeleteObjectPill(self.bmp);
            DeleteDcPill(self.dc);
        }
    }
}

fn make_bitmap(bytes: &[u8], w: i32, h: i32) -> Option<Bitmap> {
    unsafe {
        let screen = GetDcPill(0);
        if screen == 0 {
            return None;
        }
        let dc = CreateCompatibleDcPill(screen);
        let bmi = BitmapInfo {
            header: BitmapInfoHeader { size: 40, width: w, height: -h, planes: 1, bit_count: 32, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 },
            colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDibSectionPill(dc, &bmi, 0, &mut bits, 0, 0);
        if dc == 0 || bmp == 0 || bits.is_null() {
            if bmp != 0 {
                DeleteObjectPill(bmp);
            }
            if dc != 0 {
                DeleteDcPill(dc);
            }
            ReleaseDcPill(0, screen);
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), bits as *mut u8, bytes.len().min((w as usize) * (h as usize) * 4));
        let old = SelectObjectPill(dc, bmp);
        ReleaseDcPill(0, screen);
        Some(Bitmap { dc, bmp, old, w, h })
    }
}

fn create_window() -> isize {
    unsafe {
        let inst = GetModuleHandleWPill(std::ptr::null());
        let cls = wide("OhmanBenchPill");
        let wc = WndClassExW {
            size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            proc_: DefWindowProcPill,
            cls_extra: 0,
            wnd_extra: 0,
            instance: inst,
            icon: 0,
            cursor: 0,
            background: 0,
            menu_name: std::ptr::null(),
            class_name: cls.as_ptr(),
            icon_sm: 0,
        };
        RegisterClassExWPill(&wc);
        // never steal focus from the game, never appear in Alt-Tab, let every click through to the game
        let h = CreateWindowExWPill(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, cls.as_ptr(), cls.as_ptr(), WS_POPUP, -10000, -10000, 1, 1, 0, 0, inst, std::ptr::null_mut());
        if h == 0 {
            crate::log::write("pill: window not created");
        }
        h
    }
}

/// BenchPill.Place: 16 px in from the top-left of the game's monitor, or of the work area.
fn place(game: isize) -> (i32, i32) {
    if game != 0 {
        if let Some((rc, _hz)) = crate::bench::Games::monitor(game) {
            return (rc.left + 16, rc.top + 16);
        }
    }
    let mut work = RectI { left: 0, top: 0, right: 1920, bottom: 1040 };
    unsafe {
        SystemParametersInfoWPill(SPI_GETWORKAREA, 0, &mut work as *mut RectI as *mut c_void, 0);
    }
    (work.left + 16, work.top + 16)
}

fn present(hwnd: isize, b: &Bitmap, x: i32, y: i32) {
    let dst = Point { x, y };
    let src = Point { x: 0, y: 0 };
    let size = SizeI { cx: b.w, cy: b.h };
    let bf = BlendFunction { op: 0, flags: 0, alpha: 255, format: 1 }; // AC_SRC_OVER, AC_SRC_ALPHA (premultiplied bitmap)
    unsafe {
        UpdateLayeredWindowPill(hwnd, 0, &dst, &size, b.dc, &src, 0, &bf, ULW_ALPHA);
    }
}

fn pump() {
    let mut m = MsgPill::default();
    unsafe {
        while PeekMessageWPill(&mut m, 0, 0, 0, 1) != 0 {
            TranslateMessagePill(&m);
            DispatchMessageWPill(&m);
        }
    }
}

static TIMED: AtomicBool = AtomicBool::new(false);

enum Req {
    Show(PillSpec),
    Off,
    Quit,
}

fn worker(rx: mpsc::Receiver<Req>) {
    let mut hwnd: isize = 0;
    let mut cur: Option<Bitmap> = None;
    let mut shown = false;
    let mut hide_at: Option<Instant> = None;
    let mut top_at = Instant::now();
    let hide = |hwnd: isize, shown: &mut bool, hide_at: &mut Option<Instant>| {
        if *shown && hwnd != 0 {
            unsafe {
                ShowWindowPill(hwnd, SW_HIDE);
            }
        }
        *shown = false;
        *hide_at = None;
        TIMED.store(false, Ordering::SeqCst);
    };
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Req::Show(spec)) => {
                if hwnd == 0 {
                    hwnd = create_window();
                }
                if hwnd != 0 {
                    let m = metrics(&spec, dpi_scale());
                    if let Some(bytes) = compose(&spec, &m) {
                        if let Some(b) = make_bitmap(&bytes, m.w, m.h) {
                            let (x, y) = place(spec.game);
                            present(hwnd, &b, x, y);
                            if let Some(old) = cur.replace(b) {
                                old.free();
                            }
                            if !shown {
                                unsafe {
                                    ShowWindowPill(hwnd, SW_SHOWNOACTIVATE);
                                }
                                shown = true;
                                top_at = Instant::now();
                            }
                            hide_at = if spec.seconds > 0 { Some(Instant::now() + Duration::from_secs(spec.seconds as u64)) } else { None };
                            TIMED.store(hide_at.is_some(), Ordering::SeqCst);
                        }
                    }
                }
            }
            Ok(Req::Off) => hide(hwnd, &mut shown, &mut hide_at),
            Ok(Req::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        pump();
        if let Some(t) = hide_at {
            if Instant::now() >= t {
                hide(hwnd, &mut shown, &mut hide_at);
            }
        }
        // another topmost window can land above it: put it back once a second
        if shown && hwnd != 0 && top_at.elapsed() >= Duration::from_secs(1) {
            top_at = Instant::now();
            unsafe {
                if GetWindowPill(hwnd, GW_HWNDPREV) != 0 {
                    SetWindowPosPill(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            }
        }
    }
    if let Some(b) = cur.take() {
        b.free();
    }
    if hwnd != 0 {
        unsafe {
            DestroyWindowPill(hwnd);
        }
    }
}

static TX: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();

fn sender() -> Sender<Req> {
    let m = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new().name("bench-pill".into()).spawn(move || worker(rx)).is_err() {
            crate::log::write("pill: thread not started");
        }
        Mutex::new(tx)
    });
    m.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---------------------------------------------------------------- API

/// BenchPill.Display.
pub fn display(spec: PillSpec) {
    if spec.seconds > 0 {
        TIMED.store(true, Ordering::SeqCst); // the C# `Timed` is true from the call on, so UpdatePill does not hide it in between
    }
    let _ = sender().send(Req::Show(spec));
}

/// BenchPill.Off.
pub fn off() {
    // nothing to hide when the pill was never used: do not start its thread for that
    if let Some(m) = TX.get() {
        let _ = m.lock().unwrap_or_else(|e| e.into_inner()).send(Req::Off);
        TIMED.store(false, Ordering::SeqCst);
    }
}

/// BenchPill.Timed: a pill with a hide timer is up (the result, an ended run).
pub fn timed() -> bool {
    TIMED.load(Ordering::SeqCst)
}

/// ExitApp: close the pill window (only if it was ever used).
pub fn stop() {
    if let Some(m) = TX.get() {
        let _ = m.lock().unwrap_or_else(|e| e.into_inner()).send(Req::Quit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(value: &str, extra: &str, progress: f64) -> PillSpec {
        PillSpec { game: 0, dot: Rgb { r: 0x3F, g: 0x8C, b: 0xFF }, phase: "warm".into(), phase_color: Rgb { r: 0xA8, g: 0xA3, b: 0xA0 }, value: value.into(), extra: extra.into(), progress, bar: Rgb { r: 0x7E, g: 0x79, b: 0x76 }, seconds: 0 }
    }

    #[test]
    fn grows_with_value_extra_and_bar() {
        let a = metrics(&spec("", "", -1.0), 1.0);
        let b = metrics(&spec("1:23", "settling", 0.5), 1.0);
        assert!(b.w > a.w);
        assert_eq!(a.h, 26);
        assert_eq!(b.h, 26 + 4 + 2);
        let c = metrics(&spec("1:23", "settling", 0.5), 2.0);
        assert_eq!(c.pill_h, 52);
    }

    #[test]
    fn extra_is_cut_at_300() {
        let long = "x".repeat(200);
        let m = metrics(&spec("", &long, -1.0), 1.0);
        assert!(m.extra_w <= 300.5);
    }

    #[test]
    fn compose_corner_clear_middle_dim_and_bar_solid() {
        let s = spec("1:23", "settling", 0.5);
        let m = metrics(&s, 1.0);
        let px = compose(&s, &m).expect("canvas");
        assert_eq!(px.len(), (m.w * m.h * 4) as usize);
        assert_eq!(px[3], 0, "the corner is outside the rounded box");
        let mid = ((13 * m.w + m.w - 6) as usize) * 4;
        assert!(px[mid + 3] >= 0xC8 && px[mid + 3] <= 0xD1, "the box has the C# alpha");
        let bar_row = (m.pill_h + 4) as usize;
        let on = (bar_row * m.w as usize + 2) * 4;
        assert_eq!(px[on + 3], 255, "the filled part of the bar is solid");
        let off = (bar_row * m.w as usize + m.w as usize - 3) * 4;
        assert_eq!(px[off + 3], 0x1F, "the rest of the track is the faint white");
    }
}
