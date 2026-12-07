//! Windows, focus and process groups on Linux. Windows and focus go through X11: gamescope's
//! focus properties inside the gamescope session, the window manager's on a desktop (see
//! `x11.rs`). Without an X server there are no windows, and everything else works per process.

use crate::x11::x;
use qs_platform::{Error, ProcKey, Result};
use std::path::PathBuf;
use std::time::Duration;

/// An X11 window id, stored as an integer like a Windows HWND.
pub type WindowId = isize;

fn xid(w: WindowId) -> u32 {
    w as u32
}

/// The window in front: (pid, window, title).
pub fn foreground() -> Option<(u32, WindowId, String)> {
    let x = x()?;
    let w = x.focused()?;
    Some((x.pid(w)?, w as WindowId, x.title(w)))
}

pub fn window_title(w: WindowId) -> String {
    x().map(|x| x.title(xid(w))).unwrap_or_default()
}

pub fn window_pid(w: WindowId) -> Option<u32> {
    x()?.pid(xid(w))
}

pub fn is_window(w: WindowId) -> bool {
    x().and_then(|x| x.mapped(xid(w))).is_some()
}

pub fn is_visible(w: WindowId) -> bool {
    x().and_then(|x| x.mapped(xid(w))).unwrap_or(false)
}

/// Visible top-level windows of `pids`, front first.
pub fn visible_windows(pids: &[u32]) -> Vec<WindowId> {
    let Some(x) = x() else { return Vec::new() };
    x.windows().into_iter().filter(|w| pids.contains(&w.2)).map(|w| w.0 as WindowId).collect()
}

/// There is no taskbar in the gamescope session.
pub fn set_taskbar_visible(_show: bool) {}

/// Top-level windows with their pids, front first.
pub fn top_windows() -> Vec<(WindowId, u32)> {
    let Some(x) = x() else { return Vec::new() };
    x.windows().into_iter().filter(|w| w.2 != 0).map(|w| (w.0 as WindowId, w.2)).collect()
}

/// Whether Steam is still starting (or running) the game with Steam app id `app`: its reaper,
/// `reaper SteamLaunch AppId=<app>`, lives from the launch until the game exits. Steam can spend
/// minutes on that before the game opens a window (processing shaders, the game's own launcher).
pub fn steam_launching(app: u32) -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())))
        .any(|e| std::fs::read(e.path().join("cmdline")).is_ok_and(|c| crate::x11::steam_launch_app(&c) == Some(app)))
}

/// gamescope shows one window at a time, so a game's windows never need hiding.
pub fn hide_windows(_pids: &[u32], _timeout: Duration) -> Vec<WindowId> {
    Vec::new()
}

pub fn show_windows(_windows: &[WindowId]) {}

/// Puts a window on screen (gamescope) or in front (desktop).
pub fn focus(w: WindowId) -> bool {
    x().is_some_and(|x| x.focus(xid(w)))
}

pub fn allow_any_foreground() {}

pub fn focus_process(pids: &[u32]) -> bool {
    visible_windows(pids).first().is_some_and(|w| focus(*w))
}

/// The program a process runs.
/// A process's program. Under Wine or Proton that is the Windows program it runs (its Unix
/// path), not Wine's loader, so games are found by their install folder either way.
pub fn exe_path(pid: u32) -> Option<PathBuf> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let loader = exe.file_name().is_some_and(|n| n.to_string_lossy().starts_with("wine"));
    if loader && let Some(win) = wine_exe(pid) {
        return Some(win);
    }
    Some(exe)
}

/// The Windows program a Wine process runs: Wine puts its path in argv[0] (`C:\...\game.exe`),
/// mapped back through the prefix's drive links.
fn wine_exe(pid: u32) -> Option<PathBuf> {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> =
        cmdline.split(|b| *b == 0).take(3).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let var = |k: &str| {
        environ.split(|b| *b == 0).find_map(|e| {
            let e = String::from_utf8_lossy(e);
            e.strip_prefix(k).and_then(|r| r.strip_prefix('=')).map(PathBuf::from)
        })
    };
    let prefix = var("WINEPREFIX").or_else(|| var("HOME").map(|h| h.join(".wine")))?;
    // Wine builds differ: the program is argv[0] (as a Windows path) after the preloader, or
    // an argument after the loader (as given: a Unix path, or a Windows one).
    args.iter().find_map(|a| {
        let exe = a.rsplit(['/', '\\']).next().is_some_and(|n| n.to_ascii_lowercase().ends_with(".exe"));
        if !exe {
            return None;
        }
        if a.starts_with('/') {
            return Some(PathBuf::from(a));
        }
        wine_to_unix(a, &prefix)
    })
}

/// `C:\Games\x.exe` → the file under the prefix's `dosdevices/c:` link.
pub fn wine_to_unix(win: &str, prefix: &std::path::Path) -> Option<PathBuf> {
    let b = win.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return None;
    }
    let drive = prefix.join("dosdevices").join(format!("{}:", (b[0] as char).to_ascii_lowercase()));
    let root = std::fs::canonicalize(drive).ok()?;
    Some(win[3..].split('\\').filter(|p| !p.is_empty()).fold(root, |p, part| p.join(part)))
}

/// Everything a game started. On Windows this is a Job Object; on Linux the game's systemd scope
/// already holds every child (phase 5 starts games straight into one), so this tracks nothing yet.
pub struct Job(());

impl Job {
    pub fn new() -> Result<Self> {
        Err(Error::Unsupported("process groups come from systemd scopes on Linux".into()))
    }

    pub fn assign(&self, _pid: u32) -> Result<()> {
        Ok(())
    }

    pub fn pids(&self) -> Vec<u32> {
        Vec::new()
    }
}

/// Ends a process immediately (works on frozen processes), if it is still the same process.
pub fn terminate(key: ProcKey) -> Result<()> {
    if crate::read_stat(key.pid).map(|p| p.key) != Some(key) {
        return Err(Error::NotFound(format!("pid {}", key.pid)));
    }
    // SAFETY: plain syscall.
    if unsafe { libc::kill(key.pid as i32, libc::SIGKILL) } != 0 {
        return Err(Error::os("kill", std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn wine_paths_map_through_the_drive_links() {
        let t = tempfile::tempdir().unwrap();
        let prefix = t.path().join("pfx");
        let games = t.path().join("games");
        std::fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        std::fs::create_dir_all(prefix.join("drive_c")).unwrap();
        std::fs::create_dir_all(&games).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
        std::os::unix::fs::symlink(&games, prefix.join("dosdevices/z:")).unwrap();
        let c = std::fs::canonicalize(prefix.join("drive_c")).unwrap();
        assert_eq!(super::wine_to_unix(r"C:\Games\X\x.exe", &prefix), Some(c.join("Games/X/x.exe")));
        let z = std::fs::canonicalize(&games).unwrap();
        assert_eq!(super::wine_to_unix(r"z:\a\\b.exe", &prefix), Some(z.join("a/b.exe")));
        assert_eq!(super::wine_to_unix("/usr/bin/x", &prefix), None);
        assert_eq!(super::wine_to_unix(r"Q:\x.exe", &prefix), None);
    }
}
