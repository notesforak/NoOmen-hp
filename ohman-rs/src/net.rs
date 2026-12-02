// SPDX-License-Identifier: GPL-3.0-or-later
// Replaces the two network helpers of Update.cs that the rest of Ohman uses (Update.cs itself is not ported): the newest GitHub
// release of a repository and the download of one release asset (PawnIO installer, PresentMon).
// PORT-NOTE: C# used HttpWebRequest. There is no HTTP crate in this project, so this runs `curl.exe` (part of Windows 10 1803+),
// hidden, HTTPS only. Same rules as the C#: GitHub's own hosts only, the exact declared length, one retry for a network hiccup.
// Nothing is sent but the requests themselves.

use crate::log;
use crate::meta;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;

/// The newest published release: the version, and where one asset is.
#[derive(Clone, Debug, Default)]
pub struct Release {
    pub tag: String,       // "1.0.6", never with the leading v
    pub asset_url: String, // browser_download_url of the asset, "" when the release has none of that name
    pub size: i64,         // its exact length, the one thing the download can be measured against; 0 = unknown
}

fn user_agent() -> String {
    format!("{}/{}", meta::APP_NAME, meta::VERSION) // GitHub rejects requests without one
}

/// Full path of a tool that ships in System32, falling back to the bare name. Windows looks in the application's own folder first
/// when it is given a bare name, and that folder is usually the user's Downloads: a `curl.exe` or `powershell.exe` planted beside
/// ohman.exe would run with its admin token, and the signature check below trusts what powershell.exe prints.
pub fn system32_tool(relative: &str, bare: &str) -> std::path::PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = std::path::PathBuf::from(root).join("System32").join(relative);
        if p.is_file() {
            return p;
        }
    }
    std::path::PathBuf::from(bare)
}

fn curl() -> Command {
    let mut c = Command::new(system32_tool("curl.exe", "curl.exe"));
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let ua = user_agent();
    c.args(["-sS", "-L", "--proto", "=https", "--proto-redir", "=https", "-A", ua.as_str()]);
    c
}

/// The string value of a JSON field at or after `from`.
fn field(json: &str, name: &str, from: usize) -> Option<String> {
    let key = format!("\"{name}\"");
    let mut i = from + json.get(from..)?.find(&key)?;
    i += json[i..].find(':')?;
    i += json[i..].find('"')?;
    let end = i + 1 + json[i + 1..].find('"')?;
    Some(json[i + 1..end].to_string())
}

/// The digits of an unquoted JSON number at or after `from`.
fn number(json: &str, name: &str, from: usize) -> Option<String> {
    let key = format!("\"{name}\"");
    let mut i = from + json.get(from..)?.find(&key)?;
    i += json[i..].find(':')?;
    let rest = json[i + 1..].trim_start_matches([' ', '\t', '\r', '\n']);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { Some(digits) }
}

/// The newest release of any GitHub repository, and where one named asset on it is. None when the check failed.
pub fn latest_of(repo: &str, asset_name: &str) -> Option<Release> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let out = match curl().args(["--max-time", "8", "-f", "-H", "Accept: application/vnd.github+json", url.as_str()]).output() {
        Ok(o) => o,
        Err(e) => {
            log::write(&format!("{repo} release check failed: {e}"));
            return None;
        }
    };
    if !out.status.success() {
        log::write(&format!("{repo} release check failed: curl exit {}", out.status.code().unwrap_or(-1)));
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout).to_string();
    let tag = field(&body, "tag_name", 0)?;
    let mut r = Release { tag: tag.trim_start_matches(['v', 'V']).to_string(), ..Default::default() };
    // The assets are a list of objects. Find ours by name and read the rest of that object forward: size and
    // browser_download_url both follow name inside it, and nothing nested in between carries either key.
    // (ASCII lowercase keeps every byte offset, so the position found in the lowered copy is valid in the original.)
    let needle = format!("\"name\":\"{}\"", asset_name.to_ascii_lowercase());
    if let Some(at) = body.to_ascii_lowercase().find(&needle) {
        r.asset_url = field(&body, "browser_download_url", at).unwrap_or_default();
        r.size = number(&body, "size", at).and_then(|n| n.parse().ok()).unwrap_or(0);
    }
    log::write(&format!("{repo}: latest release {}{}", r.tag, if r.asset_url.is_empty() { format!(" (no {asset_name} asset on it)") } else { String::new() }));
    Some(r)
}

fn host_of(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    (scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
}

/// A network hiccup worth one more try: curl's own codes for resolve, connect, timeout, TLS, and a dropped or stalled transfer.
fn transient(curl_code: i32) -> bool {
    matches!(curl_code, 6 | 7 | 28 | 35 | 52 | 55 | 56)
}

/// Fetch one GitHub release asset to a file. Only GitHub's own hosts may answer, the length must be the one the release declared,
/// and a failure leaves nothing behind. A network hiccup gets one more try, the whole fetch over again; a wrong host or a wrong
/// length is not a hiccup and is never retried.
pub fn download(url: &str, dest: &str, expected_size: i64) -> Result<(), String> {
    let mut attempt = 1;
    loop {
        match download_once(url, dest, expected_size, if attempt == 1 { 15 } else { 30 }) {
            Ok(()) => return Ok(()),
            Err((msg, curl_code)) => {
                let _ = std::fs::remove_file(dest);
                if attempt >= 2 || !transient(curl_code) {
                    return Err(msg);
                }
                log::write(&format!("download: {msg}; trying once more in 5 s"));
                std::thread::sleep(Duration::from_secs(5));
                attempt += 1;
            }
        }
    }
}

/// Err((message, curl exit code or 0)).
fn download_once(url: &str, dest: &str, expected_size: i64, connect_secs: u32) -> Result<(), (String, i32)> {
    let secs = connect_secs.to_string();
    let out = curl()
        .args(["--connect-timeout", secs.as_str(), "--max-time", "300", "-f", "-o", dest, "-w", "%{url_effective}", url])
        .output()
        .map_err(|e| (e.to_string(), 0))?;
    if !out.status.success() {
        let code = out.status.code().unwrap_or(-1);
        return Err((format!("curl exit {code}: {}", String::from_utf8_lossy(&out.stderr).trim()), code));
    }
    // GitHub hands release assets off to its own object store, so the URL we end on is not the one we asked for. Anywhere outside
    // those names and we are no longer talking to GitHub.
    let effective = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let (scheme, host) = host_of(&effective);
    let ok = scheme == "https" && (host == "github.com" || host.ends_with(".github.com") || host.ends_with(".githubusercontent.com"));
    if !ok {
        return Err((format!("redirected to {scheme}://{host}"), 0));
    }
    let len = std::fs::metadata(dest).map(|m| m.len() as i64).unwrap_or(-1);
    if expected_size > 0 && len != expected_size {
        return Err((format!("{len} bytes arrived, the release says {expected_size}"), 0));
    }
    Ok(())
}
