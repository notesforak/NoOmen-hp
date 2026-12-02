// SPDX-License-Identifier: GPL-3.0-or-later
// Port of the GPU half of Sensors.cs: NVML in process (loaded by full path, nvidia-smi as the fallback) and the dGPU's
// power state read from Windows' device record, which does not wake it. Owned and driven by the sensor worker thread.
//
// PORT-NOTE: the C# P/Invokes become small `extern "system"` declarations plus GetProcAddress, so no extra windows-crate
// features are needed. All pointers are handled in this file only.

use crate::log;
use crate::sensors::SensorSnapshot;
use crate::wmi::Namespace;
use std::ffi::c_void;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[repr(C)]
struct DevPropKey {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
    pid: u32,
}

#[link(name = "cfgmgr32")]
unsafe extern "system" {
    fn CM_Locate_DevNodeW(dndevinst: *mut u32, pdeviceid: *const u16, ulflags: u32) -> u32;
    fn CM_Get_DevNode_PropertyW(
        dndevinst: u32,
        propertykey: *const DevPropKey,
        propertytype: *mut u32,
        propertybuffer: *mut u8,
        propertybuffersize: *mut u32,
        ulflags: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[repr(C)]
#[derive(Default)]
struct NvmlUtil {
    gpu: u32,
    memory: u32,
}

type FnInit = unsafe extern "system" fn() -> i32;
type FnHandle = unsafe extern "system" fn(u32, *mut usize) -> i32;
type FnTemp = unsafe extern "system" fn(usize, i32, *mut u32) -> i32;
type FnUtil = unsafe extern "system" fn(usize, *mut NvmlUtil) -> i32;
type FnU32 = unsafe extern "system" fn(usize, *mut u32) -> i32;
type FnClock = unsafe extern "system" fn(usize, i32, *mut u32) -> i32;
type FnReasons = unsafe extern "system" fn(usize, *mut u64) -> i32;

#[derive(Clone, Copy)]
struct Nvml {
    init: FnInit,
    shutdown: FnInit,
    handle: FnHandle,
    temperature: FnTemp,
    utilization: FnUtil,
    power: FnU32,
    clock: FnClock,
    // What is holding the clock back. The current name exists from NVML 12.2; older drivers only have the old one.
    reasons_new: Option<FnReasons>,
    reasons_old: Option<FnReasons>,
}

unsafe fn sym<T: Copy>(module: *mut c_void, name: &str) -> Option<T> {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    let p = unsafe { GetProcAddress(module, n.as_ptr()) };
    if p.is_null() { None } else { Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) }) }
}

fn load_nvml(path: &str) -> Option<Nvml> {
    unsafe {
        let module = LoadLibraryW(wide(path).as_ptr());
        if module.is_null() {
            return None;
        }
        Some(Nvml {
            init: sym(module, "nvmlInit_v2")?,
            shutdown: sym(module, "nvmlShutdown")?,
            handle: sym(module, "nvmlDeviceGetHandleByIndex_v2")?,
            temperature: sym(module, "nvmlDeviceGetTemperature")?,
            utilization: sym(module, "nvmlDeviceGetUtilizationRates")?,
            power: sym(module, "nvmlDeviceGetPowerUsage")?,
            clock: sym(module, "nvmlDeviceGetClockInfo")?,
            reasons_new: sym(module, "nvmlDeviceGetCurrentClocksEventReasons"),
            reasons_old: sym(module, "nvmlDeviceGetCurrentClocksThrottleReasons"),
        })
    }
}

fn system_dir() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    PathBuf::from(root).join("System32")
}

pub struct GpuReader {
    nvsmi: Option<PathBuf>,
    nv_fail: i32,
    nv_device: Option<String>,
    nvml: Option<Nvml>,
    nvml_loaded: bool,
    nvml_gone: bool,
    nvml_open: bool,
    nvml_fail: i32,
    nvml_dev: usize,
    reasons_call: i32, // 0 = try the new name, 1 = the old one, 2 = neither exists
    last_good_watts: f64,
}

impl GpuReader {
    /// Finds nvidia-smi and the NVIDIA adapter's device id. Runs on the worker (the WMI lookup takes a moment).
    pub fn new() -> GpuReader {
        let mut g = GpuReader {
            nvsmi: None,
            nv_fail: 0,
            nv_device: None,
            nvml: None,
            nvml_loaded: false,
            nvml_gone: false,
            nvml_open: false,
            nvml_fail: 0,
            nvml_dev: 0,
            reasons_call: 0,
            last_good_watts: f64::NAN,
        };
        for p in [system_dir().join("nvidia-smi.exe"), PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe")] {
            if p.exists() {
                g.nvsmi = Some(p);
                break;
            }
        }
        if g.nvsmi.is_none() {
            log::write("nvidia-smi not found; GPU stats disabled");
        } else {
            match Namespace::connect(r"root\cimv2").and_then(|ns| ns.query("SELECT PNPDeviceID FROM Win32_VideoController")) {
                Ok(rows) => {
                    for row in rows {
                        let id = row.string("PNPDeviceID").unwrap_or_default();
                        if id.to_uppercase().contains("VEN_10DE") {
                            g.nv_device = Some(id);
                            break;
                        }
                    }
                }
                Err(e) => log::write(&format!("nvidia adapter lookup: {e}")),
            }
        }
        g
    }

    /// nvidia-smi exists and has not failed five times running.
    pub fn available(&self) -> bool {
        self.nvsmi.is_some() && self.nv_fail < 5
    }

    /// NVML is loaded and still trusted (the Bench pacing rule asks this).
    pub fn nvml_usable(&self) -> bool {
        self.nvml_loaded && !self.nvml_gone
    }

    /// True only when Windows says the NVIDIA adapter is in D3. Anything unreadable is "awake", so the worst this does
    /// is what it did before.
    pub fn asleep(&self) -> bool {
        let Some(id) = &self.nv_device else { return false };
        unsafe {
            let mut inst: u32 = 0;
            if CM_Locate_DevNodeW(&mut inst, wide(id).as_ptr(), 0) != 0 {
                return false;
            }
            // DEVPKEY_Device_PowerData
            let key = DevPropKey { data1: 0xa45c254e, data2: 0xdf1c, data3: 0x4efd, data4: [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0], pid: 32 };
            let mut buf = [0u8; 64];
            let mut ptype: u32 = 0;
            let mut size: u32 = buf.len() as u32;
            if CM_Get_DevNode_PropertyW(inst, &key, &mut ptype, buf.as_mut_ptr(), &mut size, 0) != 0 || size < 8 {
                return false;
            }
            // PD_MostRecentPowerState: 4 = D3
            i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) == 4
        }
    }

    pub fn read(&mut self, s: &mut SensorSnapshot) {
        if !self.nvml_gone && self.read_nvml(s) {
            return;
        }
        self.read_nvidia(s);
    }

    // ---- NVML in process: the numbers nvidia-smi prints, without starting a process and an NVML init for each.
    // Measured on 8C58: nvidia-smi takes ~650 ms a call, nearly all of it the NVML init; a held NVML session answers the
    // same questions in ~10 ms (#72). The session is held only while the GPU is busy, and shut as soon as it goes quiet
    // or to sleep, so it never keeps an idle dGPU out of D3. nvml.dll is loaded by FULL PATH so it cannot be hijacked by
    // a copy dropped beside the exe (this process runs as administrator).
    fn read_nvml(&mut self, s: &mut SensorSnapshot) -> bool {
        match self.read_nvml_inner(s) {
            Ok(done) => done,
            Err(msg) => {
                self.close_nvml();
                self.nvml_fail += 1;
                if self.nvml_fail >= 3 {
                    self.nvml_gone = true;
                    log::write(&format!("nvml off after {} failures ({msg}); GPU stats through nvidia-smi", self.nvml_fail));
                }
                false
            }
        }
    }

    fn read_nvml_inner(&mut self, s: &mut SensorSnapshot) -> Result<bool, String> {
        if !self.nvml_loaded {
            let mut dll: Option<PathBuf> = None;
            for p in [system_dir().join("nvml.dll"), PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll")] {
                if p.exists() {
                    dll = Some(p);
                    break;
                }
            }
            let loaded = dll.as_ref().and_then(|p| load_nvml(&p.to_string_lossy()).map(|n| (p.clone(), n)));
            let Some((path, nv)) = loaded else {
                self.nvml_gone = true;
                log::write("nvml not found; GPU stats through nvidia-smi");
                return Ok(false);
            };
            self.nvml = Some(nv);
            self.nvml_loaded = true;
            log::write(&format!("gpu stats: NVML in process ({})", path.display()));
        }
        let nv = self.nvml.ok_or_else(|| "nvml missing".to_string())?;
        unsafe {
            if !self.nvml_open {
                let rc = (nv.init)();
                if rc != 0 {
                    return Err(format!("init rc {rc}"));
                }
                self.nvml_open = true;
                let mut dev: usize = 0;
                let rc = (nv.handle)(0, &mut dev);
                if rc != 0 {
                    return Err(format!("device rc {rc}"));
                }
                self.nvml_dev = dev;
            }
            let dev = self.nvml_dev;
            let mut t: u32 = 0;
            let r = (nv.temperature)(dev, 0, &mut t); // 0 = NVML_TEMPERATURE_GPU
            if r != 0 {
                return Err(format!("temperature rc {r}"));
            }
            if t > 0 && t < 130 {
                s.gpu_temp = t as f64;
            }
            let mut u = NvmlUtil::default();
            if (nv.utilization)(dev, &mut u) == 0 && u.gpu <= 100 {
                s.gpu_load = u.gpu as f64;
            }
            // The driver hands back the odd impossible figure (365.89 W, or 1.2 W under full load, about a third of fast
            // reads on one RTX 4070 Laptop; nvidia-smi prints the same). Those keep the last good number.
            let mut mw: u32 = 0;
            if (nv.power)(dev, &mut mw) == 0 {
                let busy = !s.gpu_load.is_nan() && s.gpu_load > 30.0;
                if mw < 250000 && !(busy && mw < 3000) {
                    s.gpu_watts = mw as f64 / 1000.0;
                    self.last_good_watts = s.gpu_watts;
                } else {
                    s.gpu_watts = self.last_good_watts;
                }
            }
            if self.reasons_call < 2 {
                let mut why: u64 = 0;
                let mut rr = -1;
                let f = if self.reasons_call == 0 { nv.reasons_new } else { nv.reasons_old };
                match f {
                    Some(f) => rr = f(dev, &mut why),
                    None => self.reasons_call += 1,
                }
                if rr == 0 {
                    s.gpu_limits = why;
                }
            }
            let mut mhz: u32 = 0;
            if (nv.clock)(dev, 0, &mut mhz) == 0 && mhz >= 100 {
                s.gpu_mhz = mhz as f64; // 0 = graphics clock
            }
        }
        self.nvml_fail = 0;
        Ok(true)
    }

    pub fn close_nvml(&mut self) {
        self.last_good_watts = f64::NAN; // a figure from before the GPU went quiet is no stand-in for one after
        if !self.nvml_open {
            return;
        }
        self.nvml_open = false;
        if let Some(nv) = self.nvml {
            unsafe {
                let _ = (nv.shutdown)();
            }
        }
    }

    // ---- nvidia-smi fallback
    fn read_nvidia(&mut self, s: &mut SensorSnapshot) {
        let Some(exe) = self.nvsmi.clone() else { return };
        let spawned = Command::new(&exe)
            .args(["--query-gpu=temperature.gpu,utilization.gpu,power.draw,clocks.gr", "--format=csv,noheader,nounits"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.nv_fail += 1;
                if self.nv_fail == 5 {
                    log::write(&format!("nvidia-smi disabled: {e}"));
                }
                return;
            }
        };
        let mut out = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(o) = out.as_mut() {
                let _ = o.read_to_string(&mut text);
            }
            text
        });
        let deadline = Instant::now() + Duration::from_millis(2500);
        let mut finished = false;
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => {
                    finished = true;
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        if !finished {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            if self.nv_fail == 0 {
                log::write("nvidia-smi query timed out");
            }
            self.nv_fail += 1;
            return;
        }
        let text = reader.join().unwrap_or_default();
        let line = text.lines().next().unwrap_or("").to_string();
        if line.is_empty() {
            self.nv_fail += 1;
            return;
        }
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() != 4 {
            self.nv_fail += 1; // a dropped field would shift the columns
            return;
        }
        let num = |i: usize| parts[i].trim().parse::<f64>().ok();
        if let Some(v) = num(0) {
            if v > 0.0 && v < 130.0 {
                s.gpu_temp = v;
            }
        }
        if let Some(v) = num(1) {
            if (0.0..=100.0).contains(&v) {
                s.gpu_load = v;
            }
        }
        if let Some(v) = num(2) {
            if v >= 0.0 && v < 250.0 {
                s.gpu_watts = v;
            }
        }
        if let Some(v) = num(3) {
            if v >= 100.0 {
                s.gpu_mhz = v;
            }
        }
        self.nv_fail = 0;
    }
}
