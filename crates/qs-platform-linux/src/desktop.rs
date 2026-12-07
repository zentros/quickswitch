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
pub fn exe_path(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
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
