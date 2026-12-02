//! A small popup at the bottom middle of the screen ("Switched to Best
//! performance"). It is a plain Win32 window that:
//!
//! * never takes focus and ignores the mouse, so it cannot interrupt a game,
//! * lives for about 2 seconds, then is destroyed (nothing keeps running),
//! * is replaced at once if you press the shortcut again.
//!
//! It looks like the NoOmen window: the card colour and text colours of the
//! chosen colour theme (read from the small `theme.txt` file the dashboard
//! writes), small square corners, a thin outline in the mode's colour, the
//! theme's heading font in capitals and its text font below. The fonts are
//! bundled in the exe and loaded privately for this program only (not
//! installed into Windows), and only the two the theme needs.
//!
//! It is drawn once into a picture in memory, with smooth (anti-aliased)
//! corners and a per-pixel transparent background, then only faded in and
//! out. It is sharp on high-DPI screens (the sizes scale with Windows'
//! display scaling). Windows may hide it above a game in true fullscreen mode.
//! The Win32 calls are declared here directly, so no extra feature is needed.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Size in "100%" pixels. Everything is multiplied by the screen scale.
const LOGICAL_W: f32 = 440.0;
const LOGICAL_H: f32 = 72.0;
/// Corner radius and outline width in "100%" pixels (the window uses 2 to 4 px corners).
const RADIUS: f32 = 4.0;
const OUTLINE: f32 = 1.2;
/// Total time on screen, and when the fade-out starts (milliseconds).
const TOTAL_MS: i32 = 2300;
const FADE_OUT_AT_MS: i32 = 1900;
const FADE_IN_MS: i32 = 160;
const MAX_ALPHA: i32 = 250;

// The fonts of the dashboard (the same files it bundles).
static ANTON: &[u8] = include_bytes!("../../gui/fonts/Anton-Regular.ttf");
static SPACE_MONO: &[u8] = include_bytes!("../../gui/fonts/SpaceMono-Regular.ttf");
static STENCIL: &[u8] = include_bytes!("../../gui/fonts/BigShouldersStencilDisplay.ttf");
static BARLOW: &[u8] = include_bytes!("../../gui/fonts/BarlowSemiCondensed-Regular.ttf");

type Hwnd = isize;

#[repr(C)]
struct WndClassW {
    style: u32,
    wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cls_extra: i32,
    wnd_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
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
    x_ppm: i32,
    y_ppm: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct BlendFunction {
    op: u8,
    flags: u8,
    alpha: u8,
    format: u8,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: isize,
        instance: isize,
        param: *const c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn UpdateLayeredWindow(
        hwnd: Hwnd,
        dst_dc: isize,
        dst_pos: *const [i32; 2],
        size: *const [i32; 2],
        src_dc: isize,
        src_pos: *const [i32; 2],
        key: u32,
        blend: *const BlendFunction,
        flags: u32,
    ) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn FillRect(hdc: isize, rect: *const [i32; 4], brush: isize) -> i32;
    fn DrawTextW(hdc: isize, text: *const u16, count: i32, rect: *mut [i32; 4], format: u32)
    -> i32;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    fn GetDpiForSystem() -> u32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> isize;
    fn CreateCompatibleDC(hdc: isize) -> isize;
    fn CreateDIBSection(
        hdc: isize,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: isize,
        offset: u32,
    ) -> isize;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        char_set: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> isize;
    /// Loads a font from memory for this program only (it is not installed into Windows).
    fn AddFontMemResourceEx(
        file_view: *const c_void,
        size: u32,
        reserved: *mut c_void,
        num_fonts: *mut u32,
    ) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn DeleteDC(hdc: isize) -> i32;
    fn SelectObject(hdc: isize, object: isize) -> isize;
    fn SetBkMode(hdc: isize, mode: i32) -> i32;
    fn SetTextColor(hdc: isize, color: u32) -> u32;
    fn GdiFlush() -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}

/// Counts popups, so an older one stops as soon as a newer one starts.
static LATEST: AtomicU32 = AtomicU32::new(0);
/// Which bundled fonts are already loaded (one bit each).
static FONTS_LOADED: AtomicU32 = AtomicU32::new(0);

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn split(hex: u32) -> (u8, u8, u8) {
    ((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

// ------------------------------------------------------------------ colour theme

/// The colours and fonts of the chosen colour theme (the same values as the dashboard's theme.rs).
struct Pal {
    card: (u8, u8, u8),
    text: (u8, u8, u8),
    muted: (u8, u8, u8),
    accent: (u8, u8, u8),
    calm: (u8, u8, u8),
    hot: (u8, u8, u8),
    /// Heading font and text font, and the bits that mark them in FONTS_LOADED.
    display: &'static str,
    body: &'static str,
    stencil: bool,
}

/// id, card, text, muted, accent, calm, hot, uses the stencil / condensed fonts
const THEMES: [(&str, u32, u32, u32, u32, u32, u32, bool); 6] = [
    ("ember_black", 0x161412, 0xEDE6DC, 0x948B80, 0xF04E18, 0xE6DDD0, 0xDC2626, false),
    ("neon_mint", 0x121915, 0xF0F5F2, 0x8EA396, 0x1DB954, 0x4ADE80, 0xFF5A36, false),
    ("electric_cyan", 0x0E181E, 0xECF8FA, 0x84A4AD, 0x25D1DA, 0x38BDF8, 0xF43F5E, false),
    ("cinema_crimson", 0x151010, 0xF5F0F0, 0x9E8E8E, 0xE50914, 0xF4A261, 0xFF2A2A, false),
    ("ultraviolet", 0x14111E, 0xF2EFFA, 0x968FA8, 0x9146FF, 0x38BDF8, 0xF43F5E, false),
    ("signal_green", 0x111511, 0xDDE3D8, 0x8E9B8C, 0x3DDC6E, 0xBFD0BA, 0xFF6B5E, true),
];

/// Reads the saved theme (Ember Black when there is none), like the dashboard does.
fn palette() -> Pal {
    let saved = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .and_then(|base| {
            std::fs::read_to_string(base.join("hp-charge-limit-desktop").join("theme.txt")).ok()
        })
        .unwrap_or_default();
    let row = THEMES
        .iter()
        .find(|t| t.0 == saved.trim())
        .unwrap_or(&THEMES[0]);
    Pal {
        card: split(row.1),
        text: split(row.2),
        muted: split(row.3),
        accent: split(row.4),
        calm: split(row.5),
        hot: split(row.6),
        display: if row.7 { "Big Shoulders Stencil Display" } else { "Anton" },
        body: if row.7 { "Barlow Semi Condensed" } else { "Space Mono" },
        stencil: row.7,
    }
}

/// Loads the two bundled fonts of the theme (once per program run).
fn load_fonts(pal: &Pal) {
    let (display, body, bits) = if pal.stencil {
        (STENCIL, BARLOW, 0b1100)
    } else {
        (ANTON, SPACE_MONO, 0b0011)
    };
    for (bit, bytes) in [(bits & 0b0101, display), (bits & 0b1010, body)] {
        if bit != 0 && FONTS_LOADED.fetch_or(bit, Ordering::SeqCst) & bit == 0 {
            let mut count = 0u32;
            unsafe {
                AddFontMemResourceEx(
                    bytes.as_ptr() as *const c_void,
                    bytes.len() as u32,
                    std::ptr::null_mut(),
                    &mut count,
                );
            }
        }
    }
}

/// Colour of the popup for each mode (the theme's calm, accent and hot colours).
pub fn accent_efficiency() -> (u8, u8, u8) {
    palette().calm
}

pub fn accent_balanced() -> (u8, u8, u8) {
    palette().accent
}

pub fn accent_performance() -> (u8, u8, u8) {
    palette().hot
}

/// Shows the popup for about 2 seconds. Returns at once (the popup has its own thread).
pub fn show(title: String, second_line: String, accent: (u8, u8, u8)) {
    let mine = LATEST.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || run(mine, title, second_line, accent));
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        0x0084 => -1, // WM_NCHITTEST -> HTTRANSPARENT: clicks pass through
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

unsafe fn text_line(
    hdc: isize,
    face: &str,
    text: &str,
    rect: [i32; 4],
    height: i32,
    color: u32,
) {
    let face = wide(face);
    // Quality 5 = ClearType (sharp text). Weight 400: the bundled fonts have one regular weight.
    let font = unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            face.as_ptr(),
        )
    };
    let old = unsafe { SelectObject(hdc, font) };
    unsafe { SetTextColor(hdc, color) };
    let chars: Vec<u16> = text.encode_utf16().collect();
    let mut rect = rect;
    // DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS
    unsafe {
        DrawTextW(
            hdc,
            chars.as_ptr(),
            chars.len() as i32,
            &mut rect,
            0x4 | 0x20 | 0x800 | 0x8000,
        )
    };
    unsafe { SelectObject(hdc, old) };
    unsafe { DeleteObject(font) };
}

/// Draws the whole popup into a memory picture. Returns (memory DC, bitmap, old bitmap).
unsafe fn draw(
    k: f32,
    w: i32,
    h: i32,
    title: &str,
    sub: &str,
    accent: (u8, u8, u8),
    pal: &Pal,
) -> Option<(isize, isize, isize)> {
    let memdc = unsafe { CreateCompatibleDC(0) };
    if memdc == 0 {
        return None;
    }
    let info = BitmapInfo {
        header: BitmapInfoHeader {
            size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            width: w,
            height: -h, // negative = top row first
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_ppm: 0,
            y_ppm: 0,
            clr_used: 0,
            clr_important: 0,
        },
        colors: [0],
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bitmap = unsafe { CreateDIBSection(memdc, &info, 0, &mut bits, 0, 0) };
    if bitmap == 0 || bits.is_null() {
        unsafe { DeleteDC(memdc) };
        return None;
    }
    let old = unsafe { SelectObject(memdc, bitmap) };

    // 1. The card colour and the two lines of text (normal GDI drawing).
    let card = pal.card;
    let bg_brush = unsafe { CreateSolidBrush(rgb(card.0, card.1, card.2)) };
    unsafe { FillRect(memdc, &[0, 0, w, h], bg_brush) };
    unsafe { DeleteObject(bg_brush) };
    unsafe { SetBkMode(memdc, 1) }; // TRANSPARENT
    let sc = |v: f32| (v * k).round() as i32;
    let left = sc(24.0);
    let right = w - sc(24.0);
    unsafe {
        // The heading is in capitals, like the headings of the window.
        text_line(
            memdc,
            pal.display,
            &title.to_uppercase(),
            [left, sc(9.0), right, sc(42.0)],
            sc(24.0),
            rgb(pal.text.0, pal.text.1, pal.text.2),
        );
        text_line(
            memdc,
            pal.body,
            sub,
            [left, sc(42.0), right, sc(64.0)],
            sc(13.0),
            rgb(pal.muted.0, pal.muted.1, pal.muted.2),
        );
        GdiFlush();
    }

    // 2. The small rounded corners, the outline in the mode's colour and the transparent
    //    corners, computed pixel by pixel.
    let pixels = unsafe { std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize) };
    let accent_f = [accent.0 as f32, accent.1 as f32, accent.2 as f32];
    let (wf, hf) = (w as f32, h as f32);
    let radius = RADIUS * k;
    let outline = OUTLINE * k;
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let raw = pixels[(y * w + x) as usize];
            let mut c = [
                ((raw >> 16) & 255) as f32,
                ((raw >> 8) & 255) as f32,
                (raw & 255) as f32,
            ];

            // Distance to the rounded outline (negative inside).
            let ex = (fx - wf / 2.0).abs() - (wf / 2.0 - radius);
            let ey = (fy - hf / 2.0).abs() - (hf / 2.0 - radius);
            let outside = (ex.max(0.0).powi(2) + ey.max(0.0).powi(2)).sqrt()
                + ex.max(ey).min(0.0)
                - radius;
            let coverage = clamp01(0.5 - outside);
            // Thin outline in the mode's colour, just inside the edge.
            let edge = clamp01(outside + outline + 0.5);
            c = mix(c, accent_f, edge);

            // Premultiplied colour, as Windows expects for per-pixel transparency.
            let to_byte = |v: f32| (v * coverage).clamp(0.0, 255.0) as u32;
            pixels[(y * w + x) as usize] =
                ((coverage * 255.0) as u32) << 24 | to_byte(c[0]) << 16 | to_byte(c[1]) << 8 | to_byte(c[2]);
        }
    }
    Some((memdc, bitmap, old))
}

fn pump() {
    let mut msg: Msg = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, 0, 0, 0, 1) } != 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn run(mine: u32, title: String, second_line: String, accent: (u8, u8, u8)) {
    let class = wide("HpChargeLimitToast3");
    let name = wide("");
    let pal = palette();
    load_fonts(&pal);
    unsafe {
        // Real pixels (not stretched by Windows), so the text stays sharp.
        SetThreadDpiAwarenessContext(-4); // PER_MONITOR_AWARE_V2
        let dpi = GetDpiForSystem();
        let k = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
        let w = (LOGICAL_W * k).round() as i32;
        let h = (LOGICAL_H * k).round() as i32;

        let Some((memdc, bitmap, old)) = draw(k, w, h, &title, &second_line, accent, &pal) else {
            return;
        };

        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WndClassW {
            style: 0,
            wnd_proc: Some(wnd_proc),
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: 0,
            cursor: 0,
            background: 0,
            menu_name: std::ptr::null(),
            class_name: class.as_ptr(),
        };
        // Returns 0 if an earlier popup already registered it, which is fine.
        RegisterClassW(&wc);

        let screen_w = GetSystemMetrics(0);
        let screen_h = GetSystemMetrics(1);
        let x = (screen_w - w) / 2;
        let y = screen_h - h - (110.0 * k) as i32;
        // TOPMOST | TOOLWINDOW (no taskbar button) | NOACTIVATE | TRANSPARENT | LAYERED
        let ex_style = 0x0000_0008 | 0x0000_0080 | 0x0800_0000 | 0x0000_0020 | 0x0008_0000;
        let hwnd = CreateWindowExW(
            ex_style,
            class.as_ptr(),
            name.as_ptr(),
            0x8000_0000, // WS_POPUP
            x,
            y,
            w,
            h,
            0,
            0,
            instance,
            std::ptr::null(),
        );
        if hwnd != 0 {
            let show_with = |alpha: u8| {
                let blend = BlendFunction {
                    op: 0,     // AC_SRC_OVER
                    flags: 0,
                    alpha,
                    format: 1, // AC_SRC_ALPHA: use the picture's own transparency
                };
                UpdateLayeredWindow(
                    hwnd,
                    0,
                    &[x, y],
                    &[w, h],
                    memdc,
                    &[0, 0],
                    0,
                    &blend,
                    2, // ULW_ALPHA
                );
            };
            show_with(0);
            ShowWindow(hwnd, 4); // SW_SHOWNOACTIVATE

            let start = Instant::now();
            loop {
                if LATEST.load(Ordering::SeqCst) != mine {
                    break; // a newer popup took over
                }
                let ms = start.elapsed().as_millis() as i32;
                if ms >= TOTAL_MS {
                    break;
                }
                let alpha = if ms < FADE_IN_MS {
                    MAX_ALPHA * ms / FADE_IN_MS
                } else if ms > FADE_OUT_AT_MS {
                    MAX_ALPHA * (TOTAL_MS - ms) / (TOTAL_MS - FADE_OUT_AT_MS)
                } else {
                    MAX_ALPHA
                };
                show_with(alpha.clamp(0, 255) as u8);
                pump();
                std::thread::sleep(Duration::from_millis(16));
            }
            DestroyWindow(hwnd);
            pump();
        }
        SelectObject(memdc, old);
        DeleteObject(bitmap);
        DeleteDC(memdc);
    }
}
