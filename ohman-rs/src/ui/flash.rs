// SPDX-License-Identifier: GPL-3.0-or-later
// The key OSD: Controls.cs `Osd` (window) + Ui.cs `Flash`. The small flash at the bottom centre of the work area when the OMEN key or a
// hotkey changes something while the panel is hidden. Content and timing are `controls::Osd` (fade in 120 ms, hold 1.4 s, fade out
// 260 ms); this file is the window.
//
// PORT-NOTE: the panel may be hidden in the tray, and a hidden egui window draws no frames, so the OSD is not an egui viewport. It is a
// plain Win32 layered window on a thread of its own, painted once per flash into a premultiplied BGRA bitmap by a small CPU rasteriser
// (rounded box + 1 px border by distance field, icon = the SVG path of icons.rs stroked with round caps, text = GDI glyph coverage) and
// shown with UpdateLayeredWindow; the fade only changes the constant alpha. Same window styles as the C#: topmost, no activation, not in
// Alt-Tab (TOOLWINDOW), click-through (TRANSPARENT), so it never steals focus from a game.
// PORT-NOTE: the C# font was the UI font; here it is Segoe UI (Semibold for the title), 15 / 12.5 DIP like the C#.
// Plain Win32 declared by hand (no extra windows-crate features). Only used through `flash` / `flash_for` / `stop`.

use crate::lighting::Rgb;
use crate::ui::controls::Osd;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use std::ffi::c_void;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Ui.cs ModeSubs: the line under the title of a mode flash.
pub const MODE_SUBS: [&str; 3] = [
    "Windows efficiency mode · GPU base power",
    "Default thermal policy · GPU boost",
    "Performance thermal policy · GPU max",
];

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
struct MsgOsd {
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
    fn RegisterClassExWOsd(wc: *const WndClassExW) -> u16;
    #[link_name = "CreateWindowExW"]
    fn CreateWindowExWOsd(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, inst: isize, param: *mut c_void) -> isize;
    #[link_name = "DefWindowProcW"]
    fn DefWindowProcOsd(hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    #[link_name = "ShowWindow"]
    fn ShowWindowOsd(hwnd: isize, cmd: i32) -> i32;
    #[link_name = "DestroyWindow"]
    fn DestroyWindowOsd(hwnd: isize) -> i32;
    #[link_name = "UpdateLayeredWindow"]
    fn UpdateLayeredWindowOsd(hwnd: isize, dst_dc: isize, dst: *const Point, size: *const SizeI, src_dc: isize, src: *const Point, key: u32, blend: *const BlendFunction, flags: u32) -> i32;
    #[link_name = "GetDC"]
    fn GetDcOsd(hwnd: isize) -> isize;
    #[link_name = "ReleaseDC"]
    fn ReleaseDcOsd(hwnd: isize, dc: isize) -> i32;
    #[link_name = "PeekMessageW"]
    fn PeekMessageWOsd(msg: *mut MsgOsd, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
    #[link_name = "TranslateMessage"]
    fn TranslateMessageOsd(msg: *const MsgOsd) -> i32;
    #[link_name = "DispatchMessageW"]
    fn DispatchMessageWOsd(msg: *const MsgOsd) -> isize;
    #[link_name = "SystemParametersInfoW"]
    fn SystemParametersInfoWOsd(action: u32, param: u32, pv: *mut c_void, winini: u32) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    #[link_name = "CreateCompatibleDC"]
    fn CreateCompatibleDcOsd(dc: isize) -> isize;
    #[link_name = "DeleteDC"]
    fn DeleteDcOsd(dc: isize) -> i32;
    #[link_name = "CreateDIBSection"]
    fn CreateDibSectionOsd(dc: isize, bmi: *const BitmapInfo, usage: u32, bits: *mut *mut c_void, section: isize, offset: u32) -> isize;
    #[link_name = "SelectObject"]
    fn SelectObjectOsd(dc: isize, obj: isize) -> isize;
    #[link_name = "DeleteObject"]
    fn DeleteObjectOsd(obj: isize) -> i32;
    #[link_name = "CreateFontW"]
    fn CreateFontWOsd(h: i32, w: i32, esc: i32, orient: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, out_prec: u32, clip_prec: u32, quality: u32, pitch: u32, face: *const u16) -> isize;
    #[link_name = "SetTextColor"]
    fn SetTextColorOsd(dc: isize, rgb: u32) -> u32;
    #[link_name = "SetBkMode"]
    fn SetBkModeOsd(dc: isize, mode: i32) -> i32;
    #[link_name = "TextOutW"]
    fn TextOutWOsd(dc: isize, x: i32, y: i32, s: *const u16, n: i32) -> i32;
    #[link_name = "GetTextExtentPoint32W"]
    fn GetTextExtentPoint32WOsd(dc: isize, s: *const u16, n: i32, size: *mut SizeI) -> i32;
    #[link_name = "GetDeviceCaps"]
    fn GetDeviceCapsOsd(dc: isize, index: i32) -> i32;
    #[link_name = "GdiFlush"]
    fn GdiFlushOsd() -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetModuleHandleW"]
    fn GetModuleHandleWOsd(name: *const u16) -> isize;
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---------------------------------------------------------------- layout and painting (pure, tested)

struct Layout {
    w: i32,
    h: i32,
    tx: i32,
    ty: i32,
    sub_y: i32, // first row of the detail line: rows above it are the title
    ix: i32,
    iy: i32,
    isz: i32,
    border: i32,
    radius: f64,
}

fn px(v: f64, scale: f64) -> i32 {
    (v * scale).round() as i32
}

/// Border CornerRadius 14, Padding (18, 12, 20, 12), BorderThickness 1, icon 18 with margin-right 12, detail 3 below the title.
fn layout(scale: f64, tw: i32, th: i32, dw: i32, dh: i32, has_detail: bool) -> Layout {
    let border = px(1.0, scale).max(1);
    let pl = px(18.0, scale) + border;
    let pr = px(20.0, scale) + border;
    let pt = px(12.0, scale) + border;
    let pb = px(12.0, scale) + border;
    let isz = px(18.0, scale);
    let gap = px(12.0, scale);
    let sub_gap = px(3.0, scale);
    let text_w = if has_detail { tw.max(dw) } else { tw };
    let text_h = th + if has_detail { sub_gap + dh } else { 0 };
    let content_h = isz.max(text_h);
    let ty = pt + (content_h - text_h) / 2;
    Layout {
        w: pl + isz + gap + text_w + pr,
        h: pt + content_h + pb,
        tx: pl + isz + gap,
        ty,
        sub_y: ty + th + sub_gap,
        ix: pl,
        iy: pt + (content_h - isz) / 2,
        isz,
        border,
        radius: 14.0 * scale,
    }
}

/// Signed distance (pixels, negative inside) from a point to a rounded rectangle of w x h at the origin.
fn sdf_rrect(x: f64, y: f64, w: f64, h: f64, r: f64) -> f64 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let qx = (x - w / 2.0).abs() - (w / 2.0 - r);
    let qy = (y - h / 2.0).abs() - (h / 2.0 - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn dist_seg(px_: f64, py_: f64, s: &(f64, f64, f64, f64)) -> f64 {
    let (dx, dy) = (s.2 - s.0, s.3 - s.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= 1e-12 { 0.0 } else { (((px_ - s.0) * dx + (py_ - s.1) * dy) / len2).clamp(0.0, 1.0) };
    (px_ - (s.0 + t * dx)).hypot(py_ - (s.1 + t * dy))
}

/// The icon as line segments in bitmap pixels: the geometry is stretched uniformly into the icon box less the stroke (WPF Stretch.Uniform
/// on a Path), centred.
fn icon_segments(d: &str, l: &Layout, stroke: f64) -> Vec<(f64, f64, f64, f64)> {
    let ic = Icon::parse(d);
    let Some((x0, y0, x1, y1)) = ic.bounds() else { return Vec::new() };
    let avail = (l.isz as f64 - stroke).max(1.0);
    let (gw, gh) = ((x1 - x0).max(1e-4), (y1 - y0).max(1e-4));
    let k = avail / gw.max(gh);
    let ox = l.ix as f64 + (l.isz as f64 - gw * k) / 2.0 - x0 * k;
    let oy = l.iy as f64 + (l.isz as f64 - gh * k) / 2.0 - y0 * k;
    let mut segs = Vec::new();
    for s in &ic.subs {
        for w in s.pts.windows(2) {
            segs.push((w[0].0 * k + ox, w[0].1 * k + oy, w[1].0 * k + ox, w[1].1 * k + oy));
        }
        if s.closed && s.pts.len() > 2 {
            let (a, b) = (s.pts[s.pts.len() - 1], s.pts[0]);
            segs.push((a.0 * k + ox, a.1 * k + oy, b.0 * k + ox, b.1 * k + oy));
        }
        if s.pts.len() == 1 {
            let a = s.pts[0];
            segs.push((a.0 * k + ox, a.1 * k + oy, a.0 * k + ox, a.1 * k + oy));
        }
    }
    segs
}

fn over(c: &mut [f32; 4], col: Rgb, a: f32) {
    if a <= 0.0 {
        return;
    }
    let (r, g, b) = (col.r as f32 / 255.0, col.g as f32 / 255.0, col.b as f32 / 255.0);
    c[0] = r * a + c[0] * (1.0 - a);
    c[1] = g * a + c[1] * (1.0 - a);
    c[2] = b * a + c[2] * (1.0 - a);
    c[3] = a + c[3] * (1.0 - a);
}

/// The whole flash as premultiplied BGRA, top-down. `mask` is the GDI text (white on black, 4 bytes a pixel, grey = coverage).
fn compose(l: &Layout, mask: &[u8], color: Rgb, icon_d: &str, scale: f64) -> Vec<u8> {
    let (w, h) = (l.w as usize, l.h as usize);
    let bw = l.border as f64;
    let stroke = 1.8 * scale;
    let segs = icon_segments(icon_d, l, stroke);
    let (ix0, iy0, ix1, iy1) = (l.ix - 3, l.iy - 3, l.ix + l.isz + 3, l.iy + l.isz + 3);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            let d = sdf_rrect(cx, cy, w as f64, h as f64, l.radius);
            let a_out = (0.5 - d).clamp(0.0, 1.0);
            let a_in = (0.5 - (d + bw)).clamp(0.0, 1.0);
            // Background #F2161311 under, the 1 px line on top of it
            let mut c = [0.0f32; 4];
            over(&mut c, theme::CARD, (0xF2 as f32 / 255.0) * a_out as f32);
            over(&mut c, theme::LINE, (a_out - a_in).max(0.0) as f32);
            // text (title in TextB, detail in Sub)
            let m = mask.get((y * w + x) * 4 + 1).copied().unwrap_or(0) as f32 / 255.0;
            if m > 0.0 {
                over(&mut c, if (y as i32) < l.sub_y { theme::TEXT_HI } else { theme::SUB }, m);
            }
            // icon
            if (x as i32) >= ix0 && (x as i32) < ix1 && (y as i32) >= iy0 && (y as i32) < iy1 {
                let mut best = f64::MAX;
                for s in &segs {
                    best = best.min(dist_seg(cx, cy, s));
                }
                let cov = (stroke / 2.0 + 0.5 - best).clamp(0.0, 1.0) as f32;
                over(&mut c, color, cov);
            }
            let o = (y * w + x) * 4;
            out[o] = (c[2] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[o + 1] = (c[1] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[o + 2] = (c[0] * 255.0).round().clamp(0.0, 255.0) as u8;
            out[o + 3] = (c[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

// ---------------------------------------------------------------- GDI text

fn font(size_px: i32, weight: i32) -> isize {
    let face = wide("Segoe UI");
    // charset DEFAULT, precision/clip default, ANTIALIASED_QUALITY (grey scale, so the grey level is the coverage)
    unsafe { CreateFontWOsd(-size_px, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr()) }
}

fn extent(dc: isize, f: isize, s: &[u16]) -> (i32, i32) {
    let mut sz = SizeI::default();
    unsafe {
        SelectObjectOsd(dc, f);
        if GetTextExtentPoint32WOsd(dc, s.as_ptr(), s.len() as i32, &mut sz) == 0 {
            return (0, 0);
        }
    }
    (sz.cx, sz.cy)
}

/// Measure both lines, lay the flash out, and draw the text into a mask bitmap the size of the flash.
fn gdi_text(title: &str, detail: &str, scale: f64) -> Option<(Layout, Vec<u8>)> {
    let t: Vec<u16> = title.encode_utf16().collect();
    let d: Vec<u16> = detail.encode_utf16().collect();
    unsafe {
        let screen = GetDcOsd(0);
        if screen == 0 {
            return None;
        }
        let dc = CreateCompatibleDcOsd(screen);
        let f1 = font(px(15.0, scale), 600);
        let f2 = font((12.5 * scale).round() as i32, 400);
        let free = |bmp: isize, old: isize| {
            if old != 0 {
                SelectObjectOsd(dc, old);
            }
            if bmp != 0 {
                DeleteObjectOsd(bmp);
            }
            DeleteObjectOsd(f1);
            DeleteObjectOsd(f2);
            DeleteDcOsd(dc);
            ReleaseDcOsd(0, screen);
        };
        if dc == 0 || f1 == 0 || f2 == 0 {
            free(0, 0);
            return None;
        }
        let (tw, th) = extent(dc, f1, &t);
        let (dw, dh) = extent(dc, f2, &d);
        let lay = layout(scale, tw, th, dw, dh, !d.is_empty());
        let bmi = BitmapInfo {
            header: BitmapInfoHeader { size: 40, width: lay.w, height: -lay.h, planes: 1, bit_count: 32, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 },
            colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDibSectionOsd(dc, &bmi, 0, &mut bits, 0, 0);
        if bmp == 0 || bits.is_null() {
            free(0, 0);
            return None;
        }
        let old = SelectObjectOsd(dc, bmp);
        SetBkModeOsd(dc, 1); // TRANSPARENT
        SetTextColorOsd(dc, 0x00FF_FFFF);
        SelectObjectOsd(dc, f1);
        if !t.is_empty() {
            TextOutWOsd(dc, lay.tx, lay.ty, t.as_ptr(), t.len() as i32);
        }
        SelectObjectOsd(dc, f2);
        if !d.is_empty() {
            TextOutWOsd(dc, lay.tx, lay.sub_y, d.as_ptr(), d.len() as i32);
        }
        GdiFlushOsd();
        let mask = std::slice::from_raw_parts(bits as *const u8, (lay.w as usize) * (lay.h as usize) * 4).to_vec();
        free(bmp, old);
        Some((lay, mask))
    }
}

fn dpi_scale() -> f64 {
    unsafe {
        let dc = GetDcOsd(0);
        if dc == 0 {
            return 1.0;
        }
        let dpi = GetDeviceCapsOsd(dc, LOGPIXELSX);
        ReleaseDcOsd(0, dc);
        if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 }
    }
}

// ---------------------------------------------------------------- the window

/// A finished flash: the bitmap in a DC, where it goes on screen.
struct Presented {
    dc: isize,
    bmp: isize,
    old: isize,
    w: i32,
    h: i32,
    x: i32,
    y: i32,
}

impl Presented {
    fn free(self) {
        unsafe {
            SelectObjectOsd(self.dc, self.old);
            DeleteObjectOsd(self.bmp);
            DeleteDcOsd(self.dc);
        }
    }
    fn present(&self, hwnd: isize, alpha: u8) {
        let dst = Point { x: self.x, y: self.y };
        let src = Point { x: 0, y: 0 };
        let size = SizeI { cx: self.w, cy: self.h };
        let bf = BlendFunction { op: 0, flags: 0, alpha, format: 1 }; // AC_SRC_OVER, AC_SRC_ALPHA (premultiplied bitmap)
        unsafe {
            UpdateLayeredWindowOsd(hwnd, 0, &dst, &size, self.dc, &src, 0, &bf, ULW_ALPHA);
        }
    }
}

fn create_window() -> isize {
    unsafe {
        let inst = GetModuleHandleWOsd(std::ptr::null());
        let cls = wide("OhmanOsd");
        let wc = WndClassExW {
            size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            proc_: DefWindowProcOsd,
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
        RegisterClassExWOsd(&wc);
        // never steal focus (games), never appear in Alt-Tab, never take a click meant for the game
        let h = CreateWindowExWOsd(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, cls.as_ptr(), cls.as_ptr(), WS_POPUP, 0, 0, 1, 1, 0, 0, inst, std::ptr::null_mut());
        if h == 0 {
            crate::log::write("osd: window not created");
        }
        h
    }
}

/// Render a flash and put it in a DC at its place in the work area.
fn build(title: &str, detail: &str, color: Rgb, icon_d: &str) -> Option<Presented> {
    let scale = dpi_scale();
    let (lay, mask) = gdi_text(title, detail, scale)?;
    let bytes = compose(&lay, &mask, color, icon_d, scale);
    let mut work = RectI { left: 0, top: 0, right: 1920, bottom: 1040 };
    unsafe {
        SystemParametersInfoWOsd(SPI_GETWORKAREA, 0, &mut work as *mut RectI as *mut c_void, 0);
        let screen = GetDcOsd(0);
        if screen == 0 {
            return None;
        }
        let dc = CreateCompatibleDcOsd(screen);
        let bmi = BitmapInfo {
            header: BitmapInfoHeader { size: 40, width: lay.w, height: -lay.h, planes: 1, bit_count: 32, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 },
            colors: [0],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = CreateDibSectionOsd(dc, &bmi, 0, &mut bits, 0, 0);
        if dc == 0 || bmp == 0 || bits.is_null() {
            if bmp != 0 {
                DeleteObjectOsd(bmp);
            }
            if dc != 0 {
                DeleteDcOsd(dc);
            }
            ReleaseDcOsd(0, screen);
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), bits as *mut u8, bytes.len());
        let old = SelectObjectOsd(dc, bmp);
        ReleaseDcOsd(0, screen);
        let (x, y) = Osd::position(
            (work.left as f64, work.top as f64, (work.right - work.left) as f64, (work.bottom - work.top) as f64),
            lay.w as f64,
            lay.h as f64,
        );
        Some(Presented { dc, bmp, old, w: lay.w, h: lay.h, x: x.round() as i32, y: y.round() as i32 })
    }
}

fn pump() {
    let mut m = MsgOsd::default();
    unsafe {
        while PeekMessageWOsd(&mut m, 0, 0, 0, 1) != 0 {
            TranslateMessageOsd(&m);
            DispatchMessageWOsd(&m);
        }
    }
}

enum Req {
    Flash { title: String, detail: String, color: Rgb, icon: String },
    Quit,
}

fn worker(rx: mpsc::Receiver<Req>) {
    let t0 = Instant::now();
    let mut osd = Osd::default();
    let mut hwnd: isize = 0;
    let mut cur: Option<Presented> = None;
    let mut shown = false;
    loop {
        let wait = if shown { Duration::from_millis(16) } else { Duration::from_millis(250) };
        match rx.recv_timeout(wait) {
            Ok(Req::Flash { title, detail, color, icon }) => {
                if hwnd == 0 {
                    hwnd = create_window();
                }
                if hwnd != 0 {
                    if let Some(p) = build(&title, &detail, color, &icon) {
                        if let Some(old) = cur.replace(p) {
                            old.free();
                        }
                        osd.flash(t0.elapsed().as_secs_f64(), &title, &detail, color, &icon);
                    }
                }
            }
            Ok(Req::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        pump();
        let op = osd.opacity(t0.elapsed().as_secs_f64());
        match (&cur, op >= 0.05 && hwnd != 0) {
            (Some(p), true) => {
                p.present(hwnd, (op * 255.0).round().clamp(0.0, 255.0) as u8);
                if !shown {
                    unsafe {
                        ShowWindowOsd(hwnd, SW_SHOWNOACTIVATE);
                    }
                    shown = true;
                }
            }
            _ => {
                if shown {
                    unsafe {
                        ShowWindowOsd(hwnd, SW_HIDE);
                    }
                    shown = false;
                }
            }
        }
    }
    if let Some(p) = cur.take() {
        p.free();
    }
    if hwnd != 0 {
        unsafe {
            DestroyWindowOsd(hwnd);
        }
    }
}

static TX: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();

fn sender() -> Sender<Req> {
    let m = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new().name("osd".into()).spawn(move || worker(rx)).is_err() {
            crate::log::write("osd: thread not started");
        }
        Mutex::new(tx)
    });
    m.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---------------------------------------------------------------- API

/// Show a flash now: title, a line under it (may be empty), the icon colour and the SVG path of the icon.
pub fn flash(title: &str, detail: &str, color: Rgb, icon: &str) {
    let _ = sender().send(Req::Flash { title: title.to_string(), detail: detail.to_string(), color, icon: icon.to_string() });
}

/// Ui.cs Flash(title, detail, modeIndex): a mode index (0..2) takes that mode's colour and icon (leaf, scale, bolt); -1 takes `accent` and
/// the fan icon.
pub fn flash_for(title: &str, detail: &str, mode_index: i32, accent: Rgb) {
    let paths = [icons::LEAF, icons::SCALE, icons::BOLT];
    if (0..3).contains(&mode_index) {
        flash(title, detail, theme::mode_color(mode_index), paths[mode_index as usize]);
    } else {
        flash(title, detail, accent, icons::FAN);
    }
}

/// The mode flash of a hotkey / the OMEN key: "Balanced mode" + its line.
pub fn flash_mode(mode_index: i32) {
    let i = mode_index.clamp(0, 2) as usize;
    flash_for(&format!("{} mode", crate::engine::MODE_NAMES[i]), MODE_SUBS[i], i as i32, theme::mode_color(i as i32));
}

/// ExitApp: close the OSD window (only if it was ever used).
pub fn stop() {
    if let Some(m) = TX.get() {
        let _ = m.lock().unwrap_or_else(|e| e.into_inner()).send(Req::Quit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdf_corner_outside_centre_inside() {
        assert!(sdf_rrect(0.5, 0.5, 200.0, 60.0, 14.0) > 4.0);
        assert!(sdf_rrect(100.0, 30.0, 200.0, 60.0, 14.0) < -20.0);
        // on the straight edge the distance is the distance to the edge
        assert!((sdf_rrect(100.0, 0.0, 200.0, 60.0, 14.0)).abs() < 1e-9);
    }

    #[test]
    fn layout_grows_with_detail_and_scale() {
        let a = layout(1.0, 80, 20, 0, 0, false);
        let b = layout(1.0, 80, 20, 150, 16, true);
        assert!(b.h > a.h && b.w > a.w);
        assert_eq!(b.sub_y, b.ty + 20 + 3);
        let c = layout(2.0, 80, 20, 150, 16, true);
        assert!(c.radius == 28.0 && c.isz == 36);
    }

    #[test]
    fn compose_corner_clear_centre_solid() {
        let lay = layout(1.0, 80, 20, 150, 16, true);
        let mask = vec![0u8; (lay.w * lay.h * 4) as usize];
        let px_ = compose(&lay, &mask, Rgb::new(0x3F, 0x8C, 0xFF), icons::BOLT, 1.0);
        assert_eq!(px_.len(), (lay.w * lay.h * 4) as usize);
        assert_eq!(px_[3], 0, "the corner is outside the rounded box");
        let mid = ((lay.h / 2) * lay.w + lay.w - 30) as usize * 4;
        assert!(px_[mid + 3] >= 240, "the box is nearly opaque");
        // the icon draws its colour somewhere inside the icon box
        let mut found = false;
        for y in lay.iy..lay.iy + lay.isz {
            for x in lay.ix..lay.ix + lay.isz {
                let o = ((y * lay.w + x) * 4) as usize;
                if px_[o] > 0xA0 && px_[o + 2] < 0x80 {
                    found = true; // blue-ish: B high, R low
                }
            }
        }
        assert!(found);
    }

    #[test]
    fn icon_segments_fit_the_box() {
        let lay = layout(1.0, 80, 20, 0, 0, false);
        let segs = icon_segments(icons::FAN, &lay, 1.8);
        assert!(!segs.is_empty());
        for s in segs {
            for (x, y) in [(s.0, s.1), (s.2, s.3)] {
                assert!(x >= lay.ix as f64 - 0.01 && x <= (lay.ix + lay.isz) as f64 + 0.01);
                assert!(y >= lay.iy as f64 - 0.01 && y <= (lay.iy + lay.isz) as f64 + 0.01);
            }
        }
    }
}
