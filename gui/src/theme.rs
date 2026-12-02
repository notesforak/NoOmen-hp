//! Colour themes. Every theme has the same 8 colours:
//!   bg      page background          card    panels and chips
//!   text    main text                muted   small labels
//!   accent  main colour (active, "balanced", charging)
//!   calm    all is fine (holding at limit, "efficiency")
//!   caution getting high (warning, more than your goal)
//!   hot     too high / danger ("performance", over limit)
//! The border colour is worked out from card and text.
//!
//! The choice is kept in a tiny file, so it is still there next time. Nothing
//! runs in the background; picking a theme just repaints the window.

use gpui_kit::component::Theme;
use gpui_kit::*;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub bg: u32,
    pub card: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub calm: u32,
    pub caution: u32,
    pub hot: u32,
    /// Heading font and the text font of this theme (the font files are bundled in the exe).
    pub display: &'static str,
    pub body: &'static str,
    /// Size in px of the app name in the side panel, and of normal text.
    pub brand_px: f32,
    pub body_px: f32,
}

const ANTON: &str = "Anton";
const SPACE_MONO: &str = "Space Mono";

pub static THEMES: [Palette; 5] = [
    Palette {
        id: "ember_black",
        name: "Ember Black",
        bg: 0x0D0C0B,
        card: 0x161412,
        text: 0xEDE6DC,
        muted: 0x948B80,
        accent: 0xF04E18,
        calm: 0xE6DDD0,
        caution: 0xF59E0B,
        hot: 0xDC2626,
        display: ANTON,
        body: SPACE_MONO,
        brand_px: 24.0,
        body_px: 13.0,
    },
    Palette {
        id: "neon_mint",
        name: "Neon Mint",
        bg: 0x0B0E0C,
        card: 0x121915,
        text: 0xF0F5F2,
        muted: 0x8EA396,
        accent: 0x1DB954,
        calm: 0x4ADE80,
        caution: 0xFACC15,
        hot: 0xFF5A36,
        display: ANTON,
        body: SPACE_MONO,
        brand_px: 24.0,
        body_px: 13.0,
    },
    Palette {
        id: "electric_cyan",
        name: "Electric Cyan",
        bg: 0x070D10,
        card: 0x0E181E,
        text: 0xECF8FA,
        muted: 0x84A4AD,
        accent: 0x25D1DA,
        calm: 0x38BDF8,
        caution: 0xFBBF24,
        hot: 0xF43F5E,
        display: ANTON,
        body: SPACE_MONO,
        brand_px: 24.0,
        body_px: 13.0,
    },
    Palette {
        id: "cinema_crimson",
        name: "Cinema Crimson",
        bg: 0x0B0909,
        card: 0x151010,
        text: 0xF5F0F0,
        muted: 0x9E8E8E,
        accent: 0xE50914,
        calm: 0xF4A261,
        caution: 0xFB8500,
        hot: 0xFF2A2A,
        display: ANTON,
        body: SPACE_MONO,
        brand_px: 24.0,
        body_px: 13.0,
    },
    Palette {
        id: "ultraviolet",
        name: "Ultraviolet",
        bg: 0x0B0910,
        card: 0x14111E,
        text: 0xF2EFFA,
        muted: 0x968FA8,
        accent: 0x9146FF,
        calm: 0x38BDF8,
        caution: 0xFACC15,
        hot: 0xF43F5E,
        display: ANTON,
        body: SPACE_MONO,
        brand_px: 24.0,
        body_px: 13.0,
    },
];

/// Width in px of the content column on EVERY page (Battery, Screen time, Omen, About). One shared value, so each page title
/// starts at exactly the same left position whichever tab is open.
pub const PAGE_MAX_W: f32 = 1100.0;

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

pub fn index() -> usize {
    ACTIVE.load(Ordering::Relaxed).min(THEMES.len() - 1)
}

pub fn current() -> &'static Palette {
    &THEMES[index()]
}

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn accent() -> Hsla {
    color(current().accent)
}

pub fn calm() -> Hsla {
    color(current().calm)
}

pub fn caution() -> Hsla {
    color(current().caution)
}

pub fn hot() -> Hsla {
    color(current().hot)
}

pub fn text() -> Hsla {
    color(current().text)
}

/// Heading font of the chosen theme.
pub fn display() -> &'static str {
    current().display
}

/// Size in px of the app name in the side panel.
pub fn brand_px() -> f32 {
    current().brand_px
}

/// Size in px of normal text.
pub fn body_px() -> f32 {
    current().body_px
}

/// Base size ("rem") of the window in px. Small text (`text_xs`, `text_sm`) and spacing (`p_5`, `gap_3`) are all counted in
/// rems, so a theme with a narrow font gets a bigger rem and everything scales up with it. 16 px for the 13 px themes.
pub fn rem_px() -> f32 {
    current().body_px / 13.0 * 16.0
}

/// Blends two colours (0 = all `a`, 1 = all `b`).
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        (x + (y - x) * t).round().clamp(0.0, 255.0) as u32
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from))
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))
        })?;
    Some(base.join("hp-charge-limit-desktop").join("theme.txt"))
}

/// The NoOmen mark in each theme's colours (same order as THEMES). Made by APPLY_NOOMEN_ICONS.bat into gui\assets.
const LOGOS: [&[u8]; 5] = [
    include_bytes!("../assets/logo_ember_black.png"),
    include_bytes!("../assets/logo_neon_mint.png"),
    include_bytes!("../assets/logo_electric_cyan.png"),
    include_bytes!("../assets/logo_cinema_crimson.png"),
    include_bytes!("../assets/logo_ultraviolet.png"),
];

/// The full NoOmen logo with the name written in it (About page), in each theme's colours (same order as THEMES).
const WORDMARKS: [&[u8]; 5] = [
    include_bytes!("../assets/logo_wordmark.png"),
    include_bytes!("../assets/logo_wordmark_neon_mint.png"),
    include_bytes!("../assets/logo_wordmark_electric_cyan.png"),
    include_bytes!("../assets/logo_wordmark_cinema_crimson.png"),
    include_bytes!("../assets/logo_wordmark_ultraviolet.png"),
];

/// The file of the current theme's full logo (written to the Temp folder like the theme marks, because images are drawn from a file).
pub fn wordmark_file() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("noomen-wordmark-{}.png", current().id))
}

/// The file of the current theme's logo (the window library draws images from a file, so they sit in the Temp folder).
pub fn logo_file() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("noomen-logo-{}.png", current().id))
}

/// Writes the five logos to the Temp folder (skips a file that is already there with the same size).
fn write_logos() {
    let dir = std::env::temp_dir();
    for (palette, bytes) in THEMES.iter().zip(LOGOS) {
        let path = dir.join(format!("noomen-logo-{}.png", palette.id));
        let same = std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64);
        if !same {
            let _ = std::fs::write(&path, bytes);
        }
    }
    for (palette, bytes) in THEMES.iter().zip(WORDMARKS) {
        let path = dir.join(format!("noomen-wordmark-{}.png", palette.id));
        if !std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) {
            let _ = std::fs::write(&path, bytes);
        }
    }
}

/// Reads the saved choice (Ember Black when there is none).
pub fn load() {
    write_logos();
    let saved = path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let found = THEMES.iter().position(|t| t.id == saved.trim());
    ACTIVE.store(found.unwrap_or(0), Ordering::Relaxed);
}

fn save(index: usize) {
    if let Some(p) = path() {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, THEMES[index].id);
    }
}

/// Puts the chosen theme's colours into the window theme.
pub fn apply(cx: &mut App) {
    let p = current();
    let border = mix(p.card, p.text, 0.12);
    let hover = mix(p.accent, 0xFFFFFF, 0.12);
    let pressed = mix(p.accent, 0x000000, 0.12);
    Theme::update(cx, |theme| {
        theme.font_family = p.body.into();
        let c = &mut theme.colors;
        c.background = color(p.bg);
        c.foreground = color(p.text);
        c.border = color(border);
        c.muted = color(p.card);
        c.muted_foreground = color(p.muted);
        c.primary = color(p.accent);
        c.primary_hover = color(hover);
        c.primary_active = color(pressed);
        c.primary_foreground = color(p.bg);
        c.ring = color(p.accent);
        c.danger = color(p.hot);
        c.danger_foreground = color(p.text);
        c.success = color(p.calm);
    });
}

/// Picks a theme, saves it and repaints.
pub fn choose(index: usize, cx: &mut App) {
    let index = index.min(THEMES.len() - 1);
    ACTIVE.store(index, Ordering::Relaxed);
    save(index);
    apply(cx);
}
