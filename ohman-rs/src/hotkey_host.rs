// SPDX-License-Identifier: GPL-3.0-or-later
// Global hotkeys (Ui.cs RegisterHotkeys / UnregisterHotkeys / Hook WM_HOTKEY / PassAltGr), item 7a.
//
// PORT-NOTE: the C# registered the keys on the WPF window and read WM_HOTKEY in its hook. egui owns no window procedure we can hook, and
// a hidden window may not run frames at all, so the keys live on a thread of their own: RegisterHotKey with a NULL window delivers
// WM_HOTKEY to the registering thread's queue, and this thread runs a plain GetMessage loop. Everything else is as in the C#:
//  * id = action + 1, MOD_NOREPEAT on every registration (holding the keys a moment too long sent a toggle twice: Max fan went off
//    and straight back on and read as stuck on);
//  * a binding Windows refuses (another program holds it) is remembered in `busy` and logged, so the panel can say so;
//  * AltGr: Windows reports AltGr as Ctrl+Alt. With the right Alt held and a layout that types a character on that key, the hotkey steps
//    aside, the key is sent again to the window that has the focus, and the hotkey comes back 200 ms later.
// Plain Win32 declared by hand (no extra windows-crate features). The table is read from the engine's Settings exactly like the Settings
// page does (`hotkey_text`: None = default, empty = none, text = parsed).

use crate::engine::Engine;
use crate::hotkeys::{Hotkey, HotkeyTable};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "RegisterHotKey"]
    fn RegisterHotKeyHost(hwnd: isize, id: i32, mods: u32, vk: u32) -> i32;
    #[link_name = "UnregisterHotKey"]
    fn UnregisterHotKeyHost(hwnd: isize, id: i32) -> i32;
    #[link_name = "GetMessageW"]
    fn GetMessageHost(msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    #[link_name = "PeekMessageW"]
    fn PeekMessageHost(msg: *mut Msg, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
    #[link_name = "PostThreadMessageW"]
    fn PostThreadMessageHost(tid: u32, msg: u32, w: usize, l: isize) -> i32;
    #[link_name = "GetAsyncKeyState"]
    fn GetAsyncKeyStateHost(vk: i32) -> i16;
    #[link_name = "GetKeyboardLayout"]
    fn GetKeyboardLayoutHost(thread: u32) -> isize;
    #[link_name = "GetWindowThreadProcessId"]
    fn GetWindowThreadProcessIdHost(hwnd: isize, pid: *mut u32) -> u32;
    #[link_name = "GetForegroundWindow"]
    fn GetForegroundWindowHost() -> isize;
    #[link_name = "MapVirtualKeyW"]
    fn MapVirtualKeyHost(code: u32, map_type: u32) -> u32;
    #[link_name = "keybd_event"]
    fn KeybdEventHost(vk: u8, scan: u8, flags: u32, extra: usize);
}
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "GetCurrentThreadId"]
    fn GetCurrentThreadIdHost() -> u32;
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
    private: u32,
}

const WM_HOTKEY: u32 = 0x0312;
const WM_APP: u32 = 0x8000;
const M_APPLY: u32 = WM_APP + 1; // (re)register everything per the current settings
const M_BACK: u32 = WM_APP + 2; // wparam = action id: the AltGr pass-through is over, register it again
const M_QUIT: u32 = WM_APP + 3;
const MOD_NOREPEAT: u32 = 0x4000;
const VK_RMENU: i32 = 0xA5;
const KEYEVENTF_KEYUP: u32 = 2;

struct State {
    registered: bool,
    paused: bool, // a key capture is running: the keys being typed must reach the window, not fire what they are bound to
    busy: Vec<bool>,
    lease: u64,          // bumped by every pause call; a lease thread only lifts the pause if its number is still the latest
    lease_until: Instant, // when the current `pause_for` lease runs out
}

pub struct HotkeyHost {
    tid: u32,
    state: Arc<Mutex<State>>,
}

static HOST: OnceLock<Arc<HotkeyHost>> = OnceLock::new();

// OMEN-TAB ADDITION (limiter copy only): the combined app builds a NEW Engine after Take control and after the kill switch, but this host
// thread starts only once. So the thread reads the engine from here each time (falling back on the one it was started with), and
// the keys are registered only while ENABLED (the app switches them off when Omen is off or read-only: nothing may write then).
static ENG: Mutex<Option<Arc<Engine>>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(true);

fn cur(first: &Arc<Engine>) -> Arc<Engine> {
    ENG.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| first.clone())
}

/// The engine the hotkeys act on from now on (None = none).
pub fn set_engine(e: Option<Arc<Engine>>) {
    *ENG.lock().unwrap_or_else(|x| x.into_inner()) = e;
}

/// Hotkeys allowed at all (the app's Omen state). Re-registers right away.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
    if let Some(h) = HOST.get() {
        h.apply();
    }
}

/// The Omen tab's own clash rule: the limiter's tray owns Alt+Plus (main row and numpad), so Omen never registers those.
fn taken_by_limiter(k: &Hotkey) -> bool {
    k.mods == crate::hotkeys::ALT && (k.vk == 0xBB || k.vk == 0x6B)
}

/// The running host, if `start` was called (the Settings page uses it to re-register after an edit and to pause during a capture).
pub fn global() -> Option<Arc<HotkeyHost>> {
    HOST.get().cloned()
}

/// Engine.GetHotkeys: every binding, defaults where the settings say nothing.
pub fn table(engine: &Engine) -> Vec<Hotkey> {
    let d = HotkeyTable::defaults();
    let s = engine.sg();
    (0..HotkeyTable::COUNT)
        .map(|i| match s.hotkey_text.get(i).cloned().flatten() {
            None => d[i],
            Some(t) if t.is_empty() => Hotkey::NONE,
            Some(t) => Hotkey::try_parse(&t).unwrap_or(d[i]),
        })
        .collect()
}

fn register_all(engine: &Engine, st: &mut State) {
    let b = table(engine);
    for (i, k) in b.iter().enumerate() {
        st.busy[i] = false;
        if k.is_empty() {
            continue;
        }
        if taken_by_limiter(k) {
            st.busy[i] = true;
            crate::log::write(&format!("hotkey {} ({}) skipped: the HP Charge Limit tray uses Alt+Plus", k.parts().join("+"), HotkeyTable::NAMES[i]));
            continue;
        }
        if unsafe { RegisterHotKeyHost(0, i as i32 + 1, k.mods | MOD_NOREPEAT, k.vk) } == 0 {
            st.busy[i] = true;
            crate::log::write(&format!("hotkey {} ({}) not available: another program has it", k.parts().join("+"), HotkeyTable::NAMES[i]));
        }
    }
    st.registered = true;
}

fn unregister_all(st: &mut State) {
    if !st.registered {
        return;
    }
    for i in 1..=HotkeyTable::COUNT {
        unsafe {
            UnregisterHotKeyHost(0, i as i32);
        }
    }
    for b in st.busy.iter_mut() {
        *b = false; // nothing is registered, so nothing is refused
    }
    st.registered = false;
}

/// Ui.cs PassAltGr. True when the key went back to the focused window instead of switching something.
fn pass_altgr(engine: &Engine, st: &Arc<Mutex<State>>, tid: u32, id: usize) -> bool {
    let _ = &engine;
    if (unsafe { GetAsyncKeyStateHost(VK_RMENU) } as u16 & 0x8000) == 0 {
        return false; // right Alt not held: Ctrl+Alt on purpose
    }
    let k = table(engine)[id];
    let layout = unsafe { GetKeyboardLayoutHost(GetWindowThreadProcessIdHost(GetForegroundWindowHost(), std::ptr::null_mut())) };
    if !k.types_character(layout) {
        return false;
    }
    unsafe {
        UnregisterHotKeyHost(0, id as i32 + 1);
        let scan = MapVirtualKeyHost(k.vk, 0) as u8;
        KeybdEventHost(k.vk as u8, scan, 0, 0);
        KeybdEventHost(k.vk as u8, scan, KEYEVENTF_KEYUP, 0);
    }
    let _ = st;
    let _ = std::thread::Builder::new().name("altgr-back".into()).spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        unsafe {
            PostThreadMessageHost(tid, M_BACK, id, 0);
        }
    });
    true
}

impl HotkeyHost {
    /// Start the thread. `on_action(id)` runs on it for every hotkey that fires (id = HotkeyAction as usize): keep it short, hand the
    /// work to the engine's queue. The keys are registered only while `Settings.hotkeys` is on (`apply` reads it).
    pub fn start(engine: Arc<Engine>, on_action: impl Fn(usize) + Send + Sync + 'static) -> Option<Arc<HotkeyHost>> {
        if let Some(h) = HOST.get() {
            return Some(h.clone());
        }
        let state = Arc::new(Mutex::new(State { registered: false, paused: false, busy: vec![false; HotkeyTable::COUNT], lease: 0, lease_until: Instant::now() }));
        let (tx, rx) = mpsc::channel::<u32>();
        let st = state.clone();
        let spawned = std::thread::Builder::new().name("hotkeys".into()).spawn(move || {
            let mut msg = Msg::default();
            unsafe {
                PeekMessageHost(&mut msg, 0, 0x0400, 0x0400, 0); // PM_NOREMOVE: makes sure this thread has a message queue
            }
            let tid = unsafe { GetCurrentThreadIdHost() };
            let _ = tx.send(tid);
            loop {
                let r = unsafe { GetMessageHost(&mut msg, 0, 0, 0) };
                if r <= 0 {
                    break;
                }
                match msg.message {
                    WM_HOTKEY => {
                        let id = msg.wparam.wrapping_sub(1);
                        if id < HotkeyTable::COUNT && ENABLED.load(Ordering::SeqCst) && !pass_altgr(&cur(&engine), &st, tid, id) {
                            on_action(id);
                        }
                    }
                    M_APPLY => {
                        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                        unregister_all(&mut s);
                        let on = cur(&engine).sg().hotkeys && ENABLED.load(Ordering::SeqCst);
                        if on && !s.paused {
                            register_all(&cur(&engine), &mut s);
                        }
                    }
                    M_BACK => {
                        // Only if nothing re-registered or switched the hotkeys off in the meantime.
                        let id = msg.wparam;
                        let s = st.lock().unwrap_or_else(|e| e.into_inner());
                        if s.registered && id < HotkeyTable::COUNT {
                            let k = table(&cur(&engine))[id];
                            if !k.is_empty() && ENABLED.load(Ordering::SeqCst) {
                                unsafe {
                                    RegisterHotKeyHost(0, id as i32 + 1, k.mods | MOD_NOREPEAT, k.vk);
                                }
                            }
                        }
                    }
                    M_QUIT => break,
                    _ => {}
                }
            }
            let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
            unregister_all(&mut s);
        });
        if spawned.is_err() {
            return None;
        }
        let tid = rx.recv_timeout(Duration::from_secs(5)).ok()?;
        let host = Arc::new(HotkeyHost { tid, state });
        let _ = HOST.set(host.clone());
        host.apply();
        Some(host)
    }

    /// RegisterHotkeys / UnregisterHotkeys by the current settings (call after the switch or a binding changed).
    pub fn apply(&self) {
        unsafe {
            PostThreadMessageHost(self.tid, M_APPLY, 0, 0);
        }
    }

    /// StartListening / StopListening: while a key capture runs the global keys are off.
    pub fn pause(&self, on: bool) {
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.paused = on;
            s.lease += 1; // any lease thread still waiting must not undo this
        }
        self.apply();
    }

    /// A key capture is running: keep the global keys off for the next `ms` ms. The Settings page calls this every frame while it waits
    /// for a key (it only does real work when the lease is half used up). When the calls stop, because the page was left or the window
    /// was hidden with a capture open, the keys come back by themselves, so a forgotten capture can never leave them dead.
    pub fn pause_for(&self, ms: u64) {
        let (lease_no, start) = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if s.paused && s.lease_until.saturating_duration_since(now) > Duration::from_millis(ms / 2) {
                return; // lease still fresh
            }
            let start = !s.paused;
            s.paused = true;
            s.lease += 1;
            s.lease_until = now + Duration::from_millis(ms);
            (s.lease, start)
        };
        if start {
            self.apply();
        }
        let (st, tid) = (self.state.clone(), self.tid);
        let _ = std::thread::Builder::new().name("hotkeys-lease".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
            if s.lease == lease_no && s.paused {
                s.paused = false;
                drop(s);
                unsafe {
                    PostThreadMessageHost(tid, M_APPLY, 0, 0);
                }
            }
        });
    }

    /// Windows refused this binding (another program has it). Valid after `apply` has run.
    pub fn busy(&self, idx: usize) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).busy.get(idx).copied().unwrap_or(false)
    }

    /// ExitApp: unregister and end the thread.
    pub fn stop(&self) {
        unsafe {
            PostThreadMessageHost(self.tid, M_QUIT, 0, 0);
        }
    }
}
