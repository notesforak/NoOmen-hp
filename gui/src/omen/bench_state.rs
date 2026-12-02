//! Omen Benchmark page (stage S15), part 2: what the page remembers between frames and the things it does (runs list, the settings line,
//! CSV export, the share card: preview file, Copy, Save). After ohman-rs\src\ui\bench_page.rs (BenchPage struct and its non-drawing
//! methods), bench_runs.rs (export_csv) and bench_share.rs (copy_card, save_card). Plain data + Win32/std, nothing is drawn here.
//! The page state lives in one static (like the Fans page's `ED`), so GPUI listeners can change it.

use super::bench_ctl::{Ctl, Ev};
use ohman_rs::bench::store::{Civil, now_unix};
use ohman_rs::bench::{Bench, BenchRun, FrameStats, RunStore};
use ohman_rs::engine::Engine;
use ohman_rs::sensors::SensorSnapshot;
use ohman_rs::ui::bench_model::{self as model, GRAPH_NAMES};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) struct Pg {
    /// The graph on show; -1 = the state's own default.
    pub gi: i32,
    pub gi_for: String,
    /// A finished run on screen (the one just done, or one picked from Runs).
    pub shown: Option<BenchRun>,
    /// The newest stored run, dimmed behind Start.
    pub last_run: Option<BenchRun>,
    /// Every stored run, newest first; None = not read yet.
    pub runs: Option<Vec<BenchRun>>,
    /// Why the last run ended without a result, until the next one.
    pub note: String,
    pub ring: Vec<SensorSnapshot>,
    pub fan_ring: Vec<[i32; 2]>,
    pub fans: Option<[i32; 2]>,
    pub latest: Option<SensorSnapshot>,
    pub show_runs: bool,
    pub runs_game: Option<String>,
    /// Runs view: the run whose Delete button asks "sure?" (id, when armed).
    pub del_armed: Option<(String, Instant)>,
    pub share_open: bool,
    pub share_graph: usize,
    /// What the preview shows now (run|layout|graph|settings), the card as PNG bytes, and the file the preview reads.
    pub share_key: String,
    pub share_png: Option<Vec<u8>>,
    pub share_file: Option<PathBuf>,
    pub share_n: u32,
    /// The game's settings line while it is being typed.
    pub settings_edit: Option<String>,
    pub so_far: Option<FrameStats>,
    pub so_far_at: Option<Instant>,
}

static PG: Mutex<Pg> = Mutex::new(Pg::new());

pub(super) fn pg() -> MutexGuard<'static, Pg> {
    PG.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the run's controller queued since the last frame goes into the page state.
pub(super) fn sync(c: &Ctl) {
    let d = c.drain();
    let mut p = pg();
    for s in d.sens {
        p.latest = Some(s.clone());
        p.ring.push(s);
        if p.ring.len() > 100 {
            p.ring.remove(0);
        }
    }
    for f in d.fans {
        p.fans = Some(f);
        p.fan_ring.push(f);
        if p.fan_ring.len() > 100 {
            p.fan_ring.remove(0);
        }
    }
    for ev in d.evs {
        match ev {
            Ev::Started => p.run_started(),
            Ev::Finished(r) => p.finished(r),
            Ev::Ended(why) => p.ended_early(&why),
        }
    }
}

impl Pg {
    pub(super) const fn new() -> Pg {
        Pg {
            gi: -1,
            gi_for: String::new(),
            shown: None,
            last_run: None,
            runs: None,
            note: String::new(),
            ring: Vec::new(),
            fan_ring: Vec::new(),
            fans: None,
            latest: None,
            show_runs: false,
            runs_game: None,
            del_armed: None,
            share_open: false,
            share_graph: 0,
            share_key: String::new(),
            share_png: None,
            share_file: None,
            share_n: 0,
            settings_edit: None,
            so_far: None,
            so_far_at: None,
        }
    }

    /// Left / Right arrow: another graph.
    pub fn flip(&mut self, d: i32) {
        if self.show_runs {
            return;
        }
        let n = GRAPH_NAMES.len() as i32;
        if self.share_open {
            self.share_graph = ((self.share_graph as i32 + d).rem_euclid(n)) as usize;
            return;
        }
        self.commit_settings(None);
        self.gi = (self.cur() + d).rem_euclid(n);
    }

    pub fn finished(&mut self, r: BenchRun) {
        self.shown = Some(r.clone());
        self.last_run = Some(r);
        self.runs = None;
        self.note.clear();
        self.gi = -1;
        self.show_runs = false;
        self.share_open = false;
    }

    /// A run has started (page, Run again or the hotkey): whatever was open belongs to before.
    pub fn run_started(&mut self) {
        self.commit_settings(None);
        self.shown = None;
        self.show_runs = false;
        self.share_open = false;
        self.note.clear();
    }

    pub fn ended_early(&mut self, why: &str) {
        self.note = if why == "stopped" { String::new() } else { why.to_string() };
    }

    pub fn runs(&mut self) -> &Vec<BenchRun> {
        if self.runs.is_none() {
            self.runs = Some(RunStore::list());
        }
        self.runs.as_ref().unwrap()
    }

    pub fn last_run(&mut self) -> Option<BenchRun> {
        if self.last_run.is_none() {
            self.last_run = self.runs().first().cloned();
        }
        self.last_run.clone()
    }

    pub fn cur(&self) -> i32 {
        if self.gi < 0 { 0 } else { self.gi }
    }

    pub fn is_latest(&mut self, r: &BenchRun) -> bool {
        self.last_run().is_some_and(|l| l.id == r.id)
    }

    /// The run's numbers so far, at most once every 0.8 s.
    pub fn so_far(&mut self, bench: &Bench) -> Option<FrameStats> {
        let fresh = self.so_far_at.is_some_and(|t| t.elapsed() < Duration::from_millis(800));
        if !fresh {
            self.so_far_at = Some(Instant::now());
            let ft = bench.frame_times();
            self.so_far = if ft.len() >= 30 { Some(FrameStats::of(&ft)) } else { None };
        }
        self.so_far.clone()
    }

    /// The game settings line of the result: written to the run's file and remembered per game.
    pub fn commit_settings(&mut self, engine: Option<&Arc<Engine>>) {
        let Some(text) = self.settings_edit.take() else { return };
        let Some(shown) = self.shown.as_mut() else { return };
        let t = text.replace(['\r', '\n'], " ").trim().to_string();
        if t == shown.settings {
            return;
        }
        shown.settings = t.clone();
        let mut full = RunStore::full(shown);
        full.settings = t.clone();
        if full.has_samples {
            if let Err(e) = RunStore::save(&mut full) {
                ohman_rs::log::write(&format!("run settings: {e}"));
            }
        } else {
            ohman_rs::log::write(&format!("run settings: {} could not be read in full; the file is left as it was", shown.id));
        }
        if let Some(e) = engine {
            let mut sg = e.sg();
            sg.set_game_line(&shown.exe, &t);
            sg.save();
        }
        self.runs = None;
    }

    // ---------------------------------------------------------------- Runs

    /// BenchUi.cs ExportCsv: every run as a spreadsheet in Documents\Ohman.
    pub fn export_csv(&mut self, engine: &Arc<Engine>) {
        let all = self.runs().clone();
        let res: Result<PathBuf, String> = (|| {
            let home = std::env::var("USERPROFILE").map_err(|_| "Windows did not say where that folder is".to_string())?;
            let dir = std::path::Path::new(&home).join("Documents").join("NoOmen");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let c = Civil::local(now_unix());
            let mut path = dir.join(format!("runs {:04}-{:02}-{:02} {:02}{:02}.csv", c.year, c.month, c.day, c.hour, c.minute));
            let mut n = 2;
            while path.exists() {
                path = dir.join(format!("runs {:04}-{:02}-{:02} {:02}{:02} ({}).csv", c.year, c.month, c.day, c.hour, c.minute, n));
                n += 1;
            }
            let mut data = vec![0xEF, 0xBB, 0xBF];
            data.extend_from_slice(RunStore::csv(&all, false).as_bytes());
            std::fs::write(&path, data).map_err(|e| e.to_string())?;
            Ok(path)
        })();
        match res {
            Ok(path) => {
                let _ = std::process::Command::new("explorer.exe").arg(format!("/select,\"{}\"", path.display())).spawn();
                engine.fire_toast(&format!("{} runs saved to Documents\\NoOmen", all.len()), false);
            }
            Err(e) => engine.fire_toast(&format!("Export failed: {e}"), true),
        }
    }

    /// Delete one run (the second click of the bin).
    pub fn delete_run(&mut self, r: &BenchRun, engine: &Arc<Engine>) {
        if RunStore::delete(r) {
            if self.shown.as_ref().is_some_and(|s| s.id == r.id) {
                self.shown = None;
            }
            if self.last_run.as_ref().is_some_and(|s| s.id == r.id) {
                self.last_run = None;
            }
            self.runs = None;
            self.del_armed = None;
            engine.fire_toast("Run deleted", false);
        } else {
            engine.fire_toast("Could not delete this run", true);
        }
    }

    // ---------------------------------------------------------------- Share

    /// The card as it will be, remade only when something it shows changed (C# shareKey). The preview reads a PNG file in the temp folder
    /// (a new name each time, so the image cache never shows an old card).
    pub fn share_render(&mut self, layout: usize) {
        let Some(shown) = self.shown.clone() else {
            self.share_open = false;
            return;
        };
        self.share_graph = self.share_graph.min(GRAPH_NAMES.len() - 1);
        let key = format!("{}|{}|{}|{}", shown.id, layout, self.share_graph, shown.settings);
        if key == self.share_key {
            return;
        }
        let full = RunStore::full(&shown);
        let all = self.runs().clone();
        let prev = model::previous(&full, &all).cloned();
        if let Some(old) = self.share_file.take() {
            let _ = std::fs::remove_file(old);
        }
        self.share_png = None;
        match ohman_rs::ui::card::render(&full, prev.as_ref(), layout, self.share_graph) {
            Some(cv) => match cv.png() {
                Ok(png) => {
                    self.share_n += 1;
                    let path = std::env::temp_dir().join(format!("omen-card-{}-{}.png", std::process::id(), self.share_n));
                    match std::fs::write(&path, &png) {
                        Ok(()) => self.share_file = Some(path),
                        Err(e) => ohman_rs::log::write(&format!("share preview: {e}")),
                    }
                    self.share_png = Some(png);
                }
                Err(e) => ohman_rs::log::write(&format!("share preview: {e}")),
            },
            None => ohman_rs::log::write("share preview: the card could not be drawn"),
        }
        self.share_key = key; // also after a failure: it is not retried every frame
    }

    /// BenchUi.cs CopyCard: the picture goes to the clipboard (Windows' own clipboard through PowerShell, hidden).
    pub fn copy_card(&self, engine: &Arc<Engine>) {
        let Some(path) = self.share_file.clone() else { return };
        let engine = engine.clone();
        let _ = std::thread::Builder::new().name("omen-copy-card".into()).spawn(move || {
            let p = path.display().to_string().replace('\'', "''");
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $i=[System.Drawing.Image]::FromFile('{p}'); [System.Windows.Forms.Clipboard]::SetImage($i); $i.Dispose()"
            );
            let r = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
            match r {
                Ok(s) if s.success() => engine.fire_toast("Copied: paste it anywhere", false),
                _ => engine.fire_toast("Could not copy the card", true),
            }
        });
    }

    /// BenchUi.cs SaveCard: Pictures\Ohman\<game> <date time>.png, never over an existing file, then selected in Explorer.
    pub fn save_card(&self, engine: &Arc<Engine>) {
        let (Some(png), Some(shown)) = (self.share_png.as_ref(), self.shown.as_ref()) else { return };
        let res: Result<PathBuf, String> = (|| {
            use std::io::Write;
            let home = std::env::var("USERPROFILE").map_err(|_| "Windows did not say where that folder is".to_string())?;
            if home.is_empty() || !std::path::Path::new(&home).is_absolute() {
                return Err("Windows did not say where that folder is".to_string());
            }
            let dir = std::path::Path::new(&home).join("Pictures").join("NoOmen");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let l = shown.local();
            let base = format!("{} {:04}-{:02}-{:02} {:02}{:02}", clean_name(&shown.game), l.year, l.month, l.day, l.hour, l.minute);
            let mut n = 1;
            loop {
                let name = if n == 1 { format!("{base}.png") } else { format!("{base} ({n}).png") };
                let path = dir.join(name);
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                    Ok(mut f) => {
                        f.write_all(png).map_err(|e| e.to_string())?;
                        return Ok(path);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 200 => n += 1,
                    Err(e) => return Err(e.to_string()),
                }
            }
        })();
        match res {
            Ok(path) => {
                ohman_rs::log::write(&format!("share card saved: {}", path.display()));
                let _ = std::process::Command::new("explorer.exe").arg(format!("/select,\"{}\"", path.display())).spawn();
                engine.fire_toast("Saved to Pictures\\NoOmen", false);
            }
            Err(e) => {
                ohman_rs::log::write(&format!("share: {e}"));
                engine.fire_toast(&format!("Could not save: {e}"), true);
            }
        }
    }
}

/// BenchUi.cs Clean: a name that is safe as a file name.
fn clean_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let t = t.trim().to_string();
    if t.is_empty() { "run".to_string() } else { t }
}

/// 12345 -> "12,345" (C# "N0", invariant).
pub(super) fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
