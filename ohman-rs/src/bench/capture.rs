// SPDX-License-Identifier: GPL-3.0-or-later
// Port of Bench.cs part 3 (lines 33-290): the PresentMon tool (fetch, check, run), the ETW session stop, the kill-on-exit job, the
// frame sources (PresentMon and the simulated one) and the QPC clock.
//
// Frames come from Intel PresentMon's console exe (MIT), fetched on first use and checked before every start; Ohman only reads what
// it prints.
//
// PORT-NOTE: C# raised an `event Action<FrameRow> Row` on the source's own thread. Here the source takes a `Sink` (a shared closure)
// when it is made and calls it from its own thread; `detach()` makes it stop calling, which is what `s.Row -= OnRow` did.
// PORT-NOTE: no hashing crate, so `sha256` is written here (round constants computed from the primes, as the standard defines them,
// instead of typed in). The pinned-hash check fails safe: a wrong hash can only make a good file look bad, never the reverse.

use super::model::{FrameRow, PresentMonCsv};
use crate::log;
use std::ffi::c_void;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Where a source delivers its rows (called on the source's own thread).
pub type Sink = Arc<dyn Fn(FrameRow) + Send + Sync>;

// ------------------------------------------------------------------ the QPC clock
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(v: *mut i64) -> i32;
    fn QueryPerformanceFrequency(v: *mut i64) -> i32;
    fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, len: u32) -> i32;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    fn CloseHandle(h: *mut c_void) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ControlTraceW(handle: u64, name: *const u16, props: *mut c_void, code: u32) -> u32;
}

/// QPC ticks now: the clock PresentMon's TimeInQPC column is on (Stopwatch.GetTimestamp in C#).
pub fn qpc() -> i64 {
    let mut v = 0i64;
    unsafe { QueryPerformanceCounter(&mut v) };
    v
}

/// QPC ticks a second.
pub fn qpc_freq() -> i64 {
    let mut v = 0i64;
    unsafe { QueryPerformanceFrequency(&mut v) };
    v.max(1)
}

/// Seconds on QPC: a clock change (daylight saving, a time sync) must not stretch or skip a phase.
pub fn mono() -> f64 {
    qpc() as f64 / qpc_freq() as f64
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ------------------------------------------------------------------ SHA-256
fn sha256(data: &[u8]) -> [u8; 32] {
    // the first 64 primes
    let mut primes = [0u32; 64];
    let (mut found, mut c) = (0usize, 2u32);
    while found < 64 {
        if (2..c).take_while(|d| d * d <= c).all(|d| c % d != 0) {
            primes[found] = c;
            found += 1;
        }
        c += 1;
    }
    // K = first 32 bits of the fractional part of the cube roots, H = of the square roots of the first eight
    let frac32 = |x: f64| ((x - x.floor()) * 4294967296.0) as u32;
    let k: Vec<u32> = primes.iter().map(|p| frac32((*p as f64).cbrt())).collect();
    let mut h: [u32; 8] = [0; 8];
    for i in 0..8 {
        h[i] = frac32((primes[i] as f64).sqrt());
    }
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(k[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v[7] = v[6];
            v[6] = v[5];
            v[5] = v[4];
            v[4] = v[3].wrapping_add(t1);
            v[3] = v[2];
            v[2] = v[1];
            v[1] = v[0];
            v[0] = t1.wrapping_add(t2);
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    sha256(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sha256_abc() {
        assert_eq!(super::sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}

// ================================================================== the tool ==================================
pub struct PresentMon;

impl PresentMon {
    pub const VERSION: &'static str = "2.6.0";
    const URL: &'static str = "https://github.com/GameTechDev/PresentMon/releases/download/v2.6.0/PresentMon-2.6.0-x64.exe";
    pub const SIZE: u64 = 980320;
    const SHA256: &'static str = "b2a706bc6ad475749e3b7e3409263aa1e6906d45bdcf993f6dbc0f660188f1af";
    const SIGNER: &'static str = "Intel Corporation";
    /// Our ETW session's name. --stop_existing_session takes back one a crash left running.
    pub const SESSION: &'static str = "OhmanBench";

    pub fn dir() -> PathBuf {
        crate::meta::exe_dir().join("bench")
    }
    pub fn exe() -> PathBuf {
        Self::dir().join(format!("PresentMon-{}-x64.exe", Self::VERSION))
    }
    /// The file is there at the pinned length. The full check runs before every start.
    pub fn downloaded() -> bool {
        std::fs::metadata(Self::exe()).map(|m| m.is_file() && m.len() == Self::SIZE).unwrap_or(false)
    }

    /// Download the pinned build next to Ohman. Err with a short reason on any failure and leaves nothing behind; the file only takes
    /// its real name once it has passed every check.
    pub fn fetch() -> Result<(), String> {
        std::fs::create_dir_all(Self::dir()).map_err(|e| e.to_string())?;
        let exe = Self::exe();
        let part = PathBuf::from(format!("{}.part", exe.display()));
        let result = (|| -> Result<(), String> {
            crate::net::download(Self::URL, &part.to_string_lossy(), Self::SIZE as i64)?;
            {
                let mut f = File::options().read(true).share_mode(1).open(&part).map_err(|e| e.to_string())?;
                Self::check(&mut f, &part.to_string_lossy())?;
            }
            let _ = std::fs::remove_file(&exe);
            std::fs::rename(&part, &exe).map_err(|e| e.to_string())?;
            log::write(&format!("PresentMon {} downloaded and verified", Self::VERSION));
            Ok(())
        })();
        let _ = std::fs::remove_file(&part);
        result
    }

    /// Open the exe and check it through that handle: length, SHA-256 and Intel's signature. The handle stays open while PresentMon
    /// runs, and its share mode (read only) lets nobody write, rename or delete the file in the meantime, so the file that was
    /// checked is the file that runs with Ohman's token.
    pub fn open_checked() -> Result<File, String> {
        let exe = Self::exe();
        let mut f = File::options().read(true).share_mode(1).open(&exe).map_err(|e| {
            log::write(&format!("PresentMon check failed: {e}"));
            e.to_string()
        })?;
        match Self::check(&mut f, &exe.to_string_lossy()) {
            Ok(()) => Ok(f),
            Err(e) => {
                drop(f);
                // Not the pinned build (patched by an antivirus, damaged on disk): remove it, so the page goes back to offering the
                // download instead of a Start that can never work.
                let _ = std::fs::remove_file(&exe);
                log::write(&format!("PresentMon check failed: {e}"));
                Err(e)
            }
        }
    }

    fn check(f: &mut File, path: &str) -> Result<(), String> {
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        if len != Self::SIZE {
            return Err(format!("PresentMon is {len} bytes, expected {}", Self::SIZE));
        }
        f.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut data = Vec::with_capacity(len as usize);
        f.read_to_end(&mut data).map_err(|e| e.to_string())?;
        if sha256_hex(&data) != Self::SHA256 {
            return Err("PresentMon does not match the pinned build".to_string());
        }
        let (ok, signer) = crate::driver::signed(path, Self::SIGNER);
        if !ok {
            return Err(format!("PresentMon is not signed by {}{}", Self::SIGNER, signer.map(|s| format!(" ({s})")).unwrap_or_default()));
        }
        Ok(())
    }
}

// ================================================================== ETW =======================================
/// Our ETW session by name. Stopping it is what PresentMon's own --terminate_existing_session does (ControlTrace,
/// EVENT_TRACE_CONTROL_STOP), done here without starting another process: the PresentMon reading it then exits by itself.
/// True when a session of that name was running and is now stopped.
pub fn etw_stop(name: &str, quiet: bool) -> bool {
    const PROPS_SIZE: usize = 120; // sizeof(EVENT_TRACE_PROPERTIES) on x64, then room for the name
    const NAME_CHARS: usize = 1024;
    let size = PROPS_SIZE + NAME_CHARS * 2;
    // u64 cells so the buffer is 8-aligned, as the structure wants
    let mut buf = vec![0u64; size / 8 + 1];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, size) };
    bytes[0..4].copy_from_slice(&(size as u32).to_le_bytes()); // Wnode.BufferSize
    bytes[116..120].copy_from_slice(&(PROPS_SIZE as u32).to_le_bytes()); // LoggerNameOffset
    let w = wide(name);
    let rc = unsafe { ControlTraceW(0, w.as_ptr(), buf.as_mut_ptr() as *mut c_void, 1) }; // EVENT_TRACE_CONTROL_STOP
    if rc == 0 {
        log::write(&format!("ETW session {name} stopped"));
        return true;
    }
    if rc != 4201 && !quiet {
        log::write(&format!("ETW session {name}: stop returned {rc}")); // 4201 = not running
    }
    false
}

// ================================================================== kill on exit ==============================
#[repr(C)]
struct JobBasic {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}
#[repr(C)]
struct JobIo {
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    e: u64,
    f: u64,
}
#[repr(C)]
struct JobExtended {
    basic: JobBasic,
    io: JobIo,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

static JOB: Mutex<isize> = Mutex::new(0);

/// A job that ends its processes when Ohman ends, however it ends: a crash or End task must not leave an elevated PresentMon tracing
/// behind it.
pub fn kill_on_exit_add(child: &Child) {
    let mut j = JOB.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if *j == 0 {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let mut info: JobExtended = std::mem::zeroed();
            info.basic.limit_flags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            if !h.is_null() && SetInformationJobObject(h, 9, &info as *const JobExtended as *const c_void, std::mem::size_of::<JobExtended>() as u32) != 0 {
                *j = h as isize; // JobObjectExtendedLimitInformation
            } else {
                log::write(&format!("job object: {}", std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
        }
        if *j != 0 && AssignProcessToJobObject(*j as *mut c_void, child.as_raw_handle() as *mut c_void) == 0 {
            log::write(&format!("job object assign: {}", std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
        }
    }
}

// ================================================================== frame sources =============================
pub trait FrameSource: Send {
    /// True once the source has stopped by itself (PresentMon exited).
    fn ended(&self) -> bool;
    /// How it ended.
    fn why(&self) -> String;
    /// Stop calling the sink (what `Row -= handler` did).
    fn detach(&self);
    fn stop(&mut self);
}

fn wait_exit(child: &Mutex<Child>, ms: u64) -> bool {
    let t = Instant::now();
    loop {
        if let Ok(mut c) = child.lock() {
            if matches!(c.try_wait(), Ok(Some(_))) {
                return true;
            }
        }
        if t.elapsed() >= Duration::from_millis(ms) {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// A PresentMon process streaming CSV into Ohman. Rows are read by column name: the column set changes with the flags, and the header
/// is the only thing that says which is which.
pub struct PresentMonSource {
    child: Arc<Mutex<Child>>,
    hold: Option<File>,
    ended: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    detached: Arc<AtomicBool>,
    stopped: AtomicBool,
    why: Arc<Mutex<String>>,
    reader: Option<thread::JoinHandle<()>>,
}

impl PresentMonSource {
    /// pid > 0: only that process (and PresentMon ends with it); 0: every process.
    pub fn start(pid: i32, sink: Sink) -> Result<PresentMonSource, String> {
        let hold = PresentMon::open_checked()?;
        // No --v1/--v2: only the default set has both MsBetweenPresents and MsBetweenDisplayChange. --qpc_time puts QPC ticks in
        // TimeInQPC, the same clock as our own. No --track_frame_type: it is a beta option that adds rows of its own. Input tracking
        // is the one thing we never read.
        let mut args: Vec<String> =
            ["--output_stdout", "--no_console_stats", "--no_track_input", "--qpc_time", "--stop_existing_session", "--session_name", PresentMon::SESSION].iter().map(|s| s.to_string()).collect();
        if pid > 0 {
            args.push("--process_id".to_string());
            args.push(pid.to_string());
            args.push("--terminate_on_proc_exit".to_string());
        }
        let mut child = Command::new(PresentMon::exe())
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map_err(|e| format!("could not start PresentMon: {e}"))?;
        kill_on_exit_add(&child);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let err_text = Arc::new(Mutex::new(String::new()));
        // stderr is drained on its own: left unread it fills the pipe and PresentMon stops writing rows
        if let Some(se) = stderr {
            let t = err_text.clone();
            thread::spawn(move || {
                let mut r = BufReader::new(se);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match r.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let s = String::from_utf8_lossy(&buf).trim().to_string();
                            if let Ok(mut g) = t.lock() {
                                if g.len() < 2000 {
                                    g.push_str(&s);
                                    g.push(' ');
                                }
                            }
                        }
                    }
                }
            });
        }
        let child = Arc::new(Mutex::new(child));
        let ended = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let detached = Arc::new(AtomicBool::new(false));
        let why = Arc::new(Mutex::new(String::new()));
        let reader = {
            let (child, ended, stopping, detached, why, err_text) = (child.clone(), ended.clone(), stopping.clone(), detached.clone(), why.clone(), err_text.clone());
            thread::Builder::new()
                .name("presentmon".to_string())
                .spawn(move || {
                    let set_why = |s: String| {
                        if let Ok(mut g) = why.lock() {
                            *g = s;
                        }
                    };
                    if let Some(so) = stdout {
                        let mut r = BufReader::new(so);
                        let mut csv: Option<PresentMonCsv> = None;
                        let mut skipped = 0;
                        let mut buf = Vec::new();
                        loop {
                            buf.clear();
                            match r.read_until(b'\n', &mut buf) {
                                Ok(0) => break,
                                Err(e) => {
                                    if !stopping.load(Ordering::SeqCst) {
                                        set_why(format!("reading PresentMon: {e}"));
                                    }
                                    break;
                                }
                                Ok(_) => {}
                            }
                            let line = String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string();
                            let Some(c) = &csv else {
                                csv = PresentMonCsv::header(&line);
                                if csv.is_none() {
                                    skipped += 1;
                                    if skipped > 20 {
                                        let m = "PresentMon printed no CSV header".to_string();
                                        log::write(&format!("{m}: {line}"));
                                        set_why(m);
                                        break;
                                    }
                                }
                                continue;
                            };
                            if let Some(row) = c.row(&line) {
                                if !detached.load(Ordering::SeqCst) {
                                    sink(row);
                                }
                            }
                        }
                    }
                    if !stopping.load(Ordering::SeqCst) {
                        let mut code = -1;
                        if wait_exit(&child, 2000) {
                            if let Ok(mut c) = child.lock() {
                                if let Ok(Some(st)) = c.try_wait() {
                                    code = st.code().unwrap_or(-1);
                                }
                            }
                        }
                        let e2 = err_text.lock().map(|g| g.trim().to_string()).unwrap_or_default();
                        let empty = why.lock().map(|g| g.is_empty()).unwrap_or(true);
                        if empty {
                            set_why(format!("PresentMon exited ({code}){}", if e2.is_empty() { String::new() } else { format!(": {e2}") }));
                        }
                        log::write(&why.lock().map(|g| g.clone()).unwrap_or_default());
                    }
                    ended.store(true, Ordering::SeqCst);
                })
                .map_err(|e| e.to_string())?
        };
        log::write(&format!("PresentMon started{}", if pid > 0 { format!(" for pid {pid}") } else { " for every process".to_string() }));
        Ok(PresentMonSource { child, hold: Some(hold), ended, stopping, detached, stopped: AtomicBool::new(false), why, reader: Some(reader) })
    }
}

impl FrameSource for PresentMonSource {
    fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }
    fn why(&self) -> String {
        self.why.lock().map(|g| g.clone()).unwrap_or_default()
    }
    fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
    }
    /// Stop the session the way PresentMon's own tooling does, by name, and PresentMon ends with it. A kill is the fallback, and the
    /// session is stopped again after it, since a killed PresentMon leaves it running. Bounded: at most a few seconds, at exit included.
    fn stop(&mut self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stopping.store(true, Ordering::SeqCst);
        let exited = self.child.lock().map(|mut c| matches!(c.try_wait(), Ok(Some(_)))).unwrap_or(true);
        if !exited {
            etw_stop(PresentMon::SESSION, false);
            if !wait_exit(&self.child, 2500) {
                if let Ok(mut c) = self.child.lock() {
                    let _ = c.kill();
                }
                wait_exit(&self.child, 1500);
                etw_stop(PresentMon::SESSION, true);
                log::write("PresentMon did not stop on request; killed");
            }
        } else {
            etw_stop(PresentMon::SESSION, true); // it ended by itself (a crash, an antivirus, End task): its session may still be tracing
        }
        // the reader ends when the pipe closes; wait for it, but not for long
        let t = Instant::now();
        while !self.ended.load(Ordering::SeqCst) && t.elapsed() < Duration::from_millis(2000) {
            thread::sleep(Duration::from_millis(25));
        }
        self.reader.take();
        self.hold.take(); // releases the file: it can be replaced or deleted again
    }
}

impl Drop for PresentMonSource {
    fn drop(&mut self) {
        FrameSource::stop(self);
    }
}

/// Frames without PresentMon, for the simulated build: a game at about 87 fps with the odd hitch, so every screen can be seen and
/// checked without administrator rights or a game.
pub struct SimSource {
    stop: Arc<AtomicBool>,
    detached: Arc<AtomicBool>,
}

impl SimSource {
    pub fn new(pid: i32, sink: Sink) -> SimSource {
        let stop = Arc::new(AtomicBool::new(false));
        let detached = Arc::new(AtomicBool::new(false));
        let (s2, d2) = (stop.clone(), detached.clone());
        thread::Builder::new()
            .name("sim-frames".to_string())
            .spawn(move || {
                // xorshift64, seeded 7 like the C# `new Random(7)`: the same frames are not promised, only the same kind
                let mut x: u64 = 0x9E37_79B9_7F4A_7C15 ^ 7;
                let mut next = move || {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 11) as f64 / (1u64 << 53) as f64
                };
                while !s2.load(Ordering::SeqCst) {
                    let spike = if next() < 0.004 { 30.0 } else { 0.0 };
                    let ms = 11.5 + (next() + next() + next() - 1.5) * 1.6 + spike; // a peak, like a game
                    thread::sleep(Duration::from_millis(ms as u64));
                    if !d2.load(Ordering::SeqCst) {
                        sink(FrameRow { pid, qpc: qpc(), ms, displayed: true, display_ms: ms, swap: 1, mode: 2 });
                    }
                }
            })
            .ok();
        SimSource { stop, detached }
    }
}

impl FrameSource for SimSource {
    fn ended(&self) -> bool {
        false
    }
    fn why(&self) -> String {
        String::new()
    }
    fn detach(&self) {
        self.detached.store(true, Ordering::SeqCst);
    }
    fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for SimSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
