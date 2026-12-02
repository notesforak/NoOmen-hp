//! Starts a program that asks for administrator rights (the dashboard, since the Omen tab needs them) from the normal tray.
//! A normal program cannot start such an exe with `Command::spawn` (Windows error 740), so this asks Windows to do it with the
//! "runas" verb: the usual UAC question appears, and the process handle comes back so the tray can still tell if it is running.

use std::ffi::c_void;
use std::path::Path;

/// Windows error: the exe needs elevation.
pub const ERROR_ELEVATION_REQUIRED: i32 = 740;
const ERROR_CANCELLED: i32 = 1223;
const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
const SW_SHOWNORMAL: i32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;

#[repr(C)]
struct ShellExecuteInfoW {
    cb_size: u32,
    f_mask: u32,
    hwnd: isize,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    inst_app: isize,
    id_list: *mut c_void,
    class: *const u16,
    hkey_class: isize,
    hot_key: u32,
    icon_or_monitor: isize,
    process: isize,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Starts `path` with the "runas" verb. Returns the process handle (0 when Windows gave none).
pub fn launch(path: &Path) -> Result<isize, String> {
    let file = wide(&path.to_string_lossy());
    let verb = wide("runas");
    let directory = path.parent().map(|dir| wide(&dir.to_string_lossy()));
    let mut info = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: 0,
        verb: verb.as_ptr(),
        file: file.as_ptr(),
        parameters: std::ptr::null(),
        directory: directory.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
        show: SW_SHOWNORMAL,
        inst_app: 0,
        id_list: std::ptr::null_mut(),
        class: std::ptr::null(),
        hkey_class: 0,
        hot_key: 0,
        icon_or_monitor: 0,
        process: 0,
    };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        let error = std::io::Error::last_os_error();
        return Err(if error.raw_os_error() == Some(ERROR_CANCELLED) {
            "Administrator permission was cancelled, so the dashboard did not start".to_string()
        } else {
            format!("Could not start {} as administrator: {error}", path.display())
        });
    }
    Ok(info.process)
}

/// True while the process behind the handle is still running.
pub fn is_running(handle: isize) -> bool {
    handle != 0 && unsafe { WaitForSingleObject(handle, 0) } == WAIT_TIMEOUT
}

pub fn close(handle: isize) {
    if handle != 0 {
        unsafe {
            CloseHandle(handle);
        }
    }
}
