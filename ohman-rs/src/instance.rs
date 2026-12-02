// SPDX-License-Identifier: GPL-3.0-or-later
// The single-instance guard of Program.cs Main (item 7a): the named mutex `<name>_SingleInstance`, the named auto-reset events
// `<name>_ShowPanel` and `<name>_Exit` (a second start sets ShowPanel and ends; `--exit` sets Exit), and the listener thread of
// Ui.cs StartShowListener. `<name>` is "Ohman", or "Ohman_Demo" for a simulated instance: a simulated instance is its own app, it can
// sit next to the real one, and --exit aimed at one never stops the other.
// Not ported on purpose: the `--updated` wait for the replaced build (self-update is not ported).
// Plain Win32 declared by hand (no extra windows-crate features).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "CreateMutexW"]
    fn CreateMutexInst(attrs: *const u8, initial_owner: i32, name: *const u16) -> isize;
    #[link_name = "CreateEventW"]
    fn CreateEventInst(attrs: *const u8, manual_reset: i32, initial: i32, name: *const u16) -> isize;
    #[link_name = "OpenEventW"]
    fn OpenEventInst(access: u32, inherit: i32, name: *const u16) -> isize;
    #[link_name = "SetEvent"]
    fn SetEventInst(h: isize) -> i32;
    #[link_name = "CloseHandle"]
    fn CloseHandleInst(h: isize) -> i32;
    #[link_name = "GetLastError"]
    fn GetLastErrorInst() -> u32;
    #[link_name = "WaitForMultipleObjects"]
    fn WaitManyInst(count: u32, handles: *const isize, wait_all: i32, ms: u32) -> u32;
}

const ERROR_ALREADY_EXISTS: u32 = 183;
const EVENT_MODIFY_STATE: u32 = 0x0002;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// What `acquire` found.
pub enum Start {
    /// We are the one instance. Keep the value alive for the whole run (it holds the mutex).
    First(Instance),
    /// Another instance runs; it has been asked to show its panel (or to exit, with `--exit`). Leave quietly.
    Running,
}

/// The handles of the running instance. Plain integers: they live as long as the process, like the C# statics.
#[derive(Clone, Copy)]
pub struct Instance {
    _mutex: isize,
    show: isize,
    exit: isize,
}

/// Program.cs: take the mutex or tell the one that has it. `demo` selects the separate "Ohman_Demo" instance; `want_exit` is `--exit`.
pub fn acquire(demo: bool, want_exit: bool) -> Start {
    let name = format!("{}{}", crate::meta::APP_NAME, if demo { "_Demo" } else { "" });
    let mutex_name = wide(&format!("{name}_SingleInstance"));
    let mutex = unsafe { CreateMutexInst(std::ptr::null(), 1, mutex_name.as_ptr()) };
    let existed = unsafe { GetLastErrorInst() } == ERROR_ALREADY_EXISTS;
    if mutex != 0 && existed {
        let ev = wide(&format!("{name}{}", if want_exit { "_Exit" } else { "_ShowPanel" }));
        unsafe {
            let h = OpenEventInst(EVENT_MODIFY_STATE, 0, ev.as_ptr());
            if h != 0 {
                SetEventInst(h);
                CloseHandleInst(h);
            }
        }
        return Start::Running;
    }
    // the first one: the two events other instances will set (auto-reset, created unsignalled)
    let show = unsafe { CreateEventInst(std::ptr::null(), 0, 0, wide(&format!("{name}_ShowPanel")).as_ptr()) };
    let exit = unsafe { CreateEventInst(std::ptr::null(), 0, 0, wide(&format!("{name}_Exit")).as_ptr()) };
    Start::First(Instance { _mutex: mutex, show, exit })
}

impl Instance {
    /// Ui.cs StartShowListener: a thread that waits on the two events (one second at a time, so it can stop). `on_show` runs when a
    /// second start asks for the panel, `on_exit` when `--exit` asks us to quit (then the thread ends). `stop` ends it quietly.
    pub fn listen(&self, stop: Arc<AtomicBool>, on_show: impl Fn() + Send + 'static, on_exit: impl Fn() + Send + 'static) {
        let handles: Vec<isize> = [self.show, self.exit].into_iter().filter(|h| *h != 0).collect();
        if handles.is_empty() {
            return;
        }
        let (show, exit) = (self.show, self.exit);
        let _ = std::thread::Builder::new().name("show-listener".into()).spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let r = unsafe { WaitManyInst(handles.len() as u32, handles.as_ptr(), 0, 1000) };
                if r == WAIT_TIMEOUT {
                    continue;
                }
                if r >= WAIT_OBJECT_0 + handles.len() as u32 {
                    break; // WAIT_FAILED or abandoned: stop listening, like the C# catch/break
                }
                if handles[(r - WAIT_OBJECT_0) as usize] == exit && exit != 0 {
                    crate::log::write("exit requested by another instance");
                    on_exit();
                    break;
                }
                let _ = show;
                on_show();
            }
        });
    }
}
