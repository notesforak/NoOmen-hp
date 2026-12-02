//! The Omen tab needs administrator rights. A manifest cannot be used (the window library already embeds its own, and two
//! manifests make the link fail: CVT1100), so the dashboard asks Windows itself at the very start: not an administrator ->
//! start a second copy with the "runas" verb (the UAC question) and let this one end. If the question is cancelled the
//! dashboard simply keeps running without administrator rights (the Omen tab then says it needs them).
//! `--no-elevate` on the command line skips this (for tests).

#[cfg(windows)]
mod imp {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn IsUserAnAdmin() -> i32;
        fn ShellExecuteW(hwnd: isize, verb: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// True when an elevated copy was started: the caller must end this process.
    pub fn relaunch_if_needed() -> bool {
        if std::env::args().any(|a| a == "--no-elevate") {
            return false;
        }
        if unsafe { IsUserAnAdmin() } != 0 {
            return false;
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let file = wide(&exe.to_string_lossy());
        let verb = wide("runas");
        let dir = exe.parent().map(|d| wide(&d.to_string_lossy()));
        let dir_ptr = dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
        // keep the flags (--hidden, --resume, --omen): the elevated copy must start the same way
        let params: Vec<String> = std::env::args().skip(1).map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a }).collect();
        let params_w = wide(&params.join(" "));
        let params_ptr = if params.is_empty() { std::ptr::null() } else { params_w.as_ptr() };
        let result = unsafe { ShellExecuteW(0, verb.as_ptr(), file.as_ptr(), params_ptr, dir_ptr, 1) };
        result > 32
    }
}

#[cfg(windows)]
pub fn relaunch_if_needed() -> bool {
    imp::relaunch_if_needed()
}

#[cfg(not(windows))]
pub fn relaunch_if_needed() -> bool {
    false
}
