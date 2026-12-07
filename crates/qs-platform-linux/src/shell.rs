//! What a full-screen launcher needs from the session. Inside gamescope (phase 4) the launcher
//! is the main app and gamescope decides what is shown, so placement is mostly focus; on a
//! regular desktop these do nothing yet.

use crate::desktop::WindowId;
use std::path::{Path, PathBuf};

pub fn place_full(_w: WindowId, _topmost: bool) {}

pub fn drop_topmost(_w: WindowId) {}

pub fn place_behind(_w: WindowId, _under: Option<WindowId>) {}

pub fn send_to_back(_w: WindowId) {}

pub fn fills_monitor(_w: WindowId) -> bool {
    true
}

pub fn hide(_w: WindowId) {}

/// Opens a link (`steam://...`) with the program registered for it.
pub fn open_uri(uri: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open").arg(uri).spawn().map(drop).map_err(|e| format!("couldn't open it ({e})"))
}

/// Starts `path` with `args` (split on spaces; quotes group words) in `dir`.
pub fn start_exe(path: &Path, args: &str, dir: Option<&Path>) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(path);
    cmd.args(split_args(args));
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    cmd.spawn().map(drop)
}

fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The local time of day, hours and minutes.
pub fn local_time() -> (u8, u8) {
    // SAFETY: time() and localtime_r() fill local values.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return (0, 0);
        }
        (tm.tm_hour as u8, tm.tm_min as u8)
    }
}

/// Folders to look for the launcher's fonts in, most preferred first (docs/LINUX.md §1.2):
/// the launcher's own font folder, then a Windows install on another drive.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    if let Some(d) = data {
        dirs.push(d.join("qs-launcher/fonts"));
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::split_args;

    #[test]
    fn args_split_on_spaces_and_keep_quoted_words() {
        assert_eq!(split_args(r#"-w 1920 "C:\My Game" """#), vec!["-w", "1920", r"C:\My Game", ""]);
        assert!(split_args("   ").is_empty());
    }
}
