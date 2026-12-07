//! Windows, focus and process groups on Linux. Window management happens inside gamescope
//! through X11 properties (docs/LINUX.md §3, phase 4); until then these report no windows, and
//! everything else works per process.

use qs_platform::{Error, ProcKey, Result};
use std::path::PathBuf;
use std::time::Duration;

/// An X11 window id, stored as an integer like a Windows HWND.
pub type WindowId = isize;

/// The window in front: (pid, window, title). Phase 4.
pub fn foreground() -> Option<(u32, WindowId, String)> {
    None
}

pub fn window_title(_w: WindowId) -> String {
    String::new()
}

pub fn window_pid(_w: WindowId) -> Option<u32> {
    None
}

pub fn is_window(_w: WindowId) -> bool {
    false
}

pub fn is_visible(_w: WindowId) -> bool {
    false
}

/// Visible top-level windows of `pids`, front first. Phase 4.
pub fn visible_windows(_pids: &[u32]) -> Vec<WindowId> {
    Vec::new()
}

/// There is no taskbar in the gamescope session.
pub fn set_taskbar_visible(_show: bool) {}

/// Top-level windows with their pids, front first. Phase 4.
pub fn top_windows() -> Vec<(WindowId, u32)> {
    Vec::new()
}

pub fn hide_windows(_pids: &[u32], _timeout: Duration) -> Vec<WindowId> {
    Vec::new()
}

pub fn show_windows(_windows: &[WindowId]) {}

pub fn focus(_w: WindowId) -> bool {
    false
}

pub fn allow_any_foreground() {}

pub fn focus_process(_pids: &[u32]) -> bool {
    false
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
