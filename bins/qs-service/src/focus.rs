//! The window in front: watched so a suspended game that Steam brings back is resumed, and
//! used to bring a resumed game forward. Works with gamescope (Steam's session, or QS
//! Launcher's), an X11 or Xwayland desktop, and Hyprland (native Wayland windows too); without
//! a display it does nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

/// The process owning the window in front, if there is a display.
pub fn front_pid() -> Option<u32> {
    // gamescope (Steam's session, or one in a window): what it shows. Its games are all its own.
    if in_gamescope() {
        return qs_platform_linux::desktop::foreground().map(|f| f.0);
    }
    // Hyprland or Sway know X11 and Wayland windows alike; X11 can't see Wayland ones (and may
    // keep naming the last X11 window, Big Picture, while a Wayland game is in front).
    if crate::wm::available() {
        return crate::wm::active_pid();
    }
    qs_platform_linux::desktop::foreground().map(|f| f.0)
}

/// The display watched is a gamescope's.
pub fn in_gamescope() -> bool {
    qs_platform_linux::x11::x().is_some_and(|x| x.gamescope)
}

/// Calls the manager whenever the window in front changes, forever.
pub fn watch(m: Arc<crate::manager::Manager>) {
    let mut last = None;
    loop {
        let now = front_pid();
        if now != last {
            if let Some(pid) = now {
                m.focus_changed(pid);
            }
            last = now;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Puts one of `pids`' windows in front and waits, up to `wait`, until the display says it is
/// (the nearest thing to "presented" that X11 and gamescope offer). False if it never was.
pub fn bring_forward(pids: &[u32], appid: Option<u32>, wait: Duration) -> bool {
    if in_gamescope() {
        // Steam decides what gamescope shows (the service never touches gamescope's focus).
        // When Steam's interface is in front, the game is asked for through Steam, as its
        // Resume button does; then wait for it to show.
        let deadline = Instant::now() + wait;
        if !front_pid().is_some_and(|p| pids.contains(&p))
            && let Some(app) = appid
        {
            crate::steam::show_game(app);
        }
        loop {
            if front_pid().is_some_and(|p| pids.contains(&p)) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    if crate::wm::available() {
        // Hyprland or Sway: their own window list (Wine's helper processes own hidden X11 windows, which
        // X11 would offer instead of the game's).
        let deadline = Instant::now() + wait;
        let mut asked = false;
        loop {
            if crate::wm::active_pid().is_some_and(|p| pids.contains(&p)) {
                return true;
            }
            if !asked {
                asked = crate::wm::focus_any(pids);
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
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
