// SPDX-License-Identifier: GPL-3.0-or-later
// The UI (items 7a-7d, 8b). Everything below is written and BUILT (CHECK_GUI.bat / BUILD.bat). theme.rs, curve.rs, controls.rs, icons.rs,
// keyboard.rs, morph.rs, home.rs, mark.rs, bench_ink.rs and bench_model.rs are plain Rust (no egui), so they also build with the CLI; the
// rest is behind `feature = "gui"`. Each file's own header says which C# file it ports.

pub mod bench_ink;
pub mod bench_model;
pub mod controls;
pub mod curve;
pub mod flash;
pub mod home;
pub mod icons;
pub mod keyboard;
pub mod mark;
pub mod morph;
pub mod theme;

#[cfg(feature = "gui")]
pub mod app;
#[cfg(feature = "gui")]
pub mod bench_ctl;
#[cfg(feature = "gui")]
pub mod bench_page;
#[cfg(feature = "gui")]
pub mod bench_paint;
// OMEN-TAB: card, card_canvas and bench_pill are also built with `--features card` (no egui needed for them)
#[cfg(any(feature = "gui", feature = "card"))]
pub mod bench_pill;
#[cfg(any(feature = "gui", feature = "card"))]
pub mod card;
#[cfg(any(feature = "gui", feature = "card"))]
pub mod card_canvas;
#[cfg(feature = "gui")]
pub mod controls_paint;
#[cfg(feature = "gui")]
pub mod curve_paint;
#[cfg(feature = "gui")]
pub mod fans_page;
#[cfg(feature = "gui")]
pub mod keyboard_page;
#[cfg(feature = "gui")]
pub mod keyboard_paint;
#[cfg(feature = "gui")]
pub mod keys;
#[cfg(feature = "gui")]
pub mod rail;
#[cfg(feature = "gui")]
pub mod settings_page;
#[cfg(feature = "gui")]
pub mod skin;
#[cfg(feature = "gui")]
pub mod tray;
#[cfg(feature = "gui")]
pub mod widgets;
