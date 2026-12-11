//! The window in front: watched so a suspended game that Steam brings back is resumed, and
//! used to bring a resumed game forward. Works with gamescope (Steam's session, or QS
//! Launcher's) and with an X11 or Xwayland desktop; without a display it does nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// The process owning the window in front, if there is a display.
pub fn front_pid() -> Option<u32> {
    qs_platform_linux::desktop::foreground().map(|f| f.0)
}

/// Calls the manager whenever the window in front changes, forever.
pub fn watch(m: Arc<crate::manager::Manager>) {
    let mut last = None;
    loop {
        let now = qs_platform_linux::desktop::foreground().map(|f| (f.0, f.1));
        if now != last {
            if let Some((pid, _)) = now {
                m.focus_changed(pid);
            }
            last = now;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Puts one of `pids`' windows in front and waits, up to `wait`, until the display says it is
/// (the nearest thing to "presented" that X11 and gamescope offer). False if it never was.
pub fn bring_forward(pids: &[u32], wait: Duration) -> bool {
    if std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty()) {
        return false;
    }
    let deadline = Instant::now() + wait;
    let mut asked = false;
    loop {
        let wins = qs_platform_linux::desktop::visible_windows(pids);
        if let Some(&w) = wins.first() {
            if qs_platform_linux::desktop::foreground().is_some_and(|f| f.1 == w || pids.contains(&f.0)) {
                return true;
            }
            if !asked {
                asked = qs_platform_linux::desktop::focus(w);
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}
