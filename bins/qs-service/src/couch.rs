//! Couch mode (`qs-couch`, Hyprland): Steam's console interface in a full-screen gamescope
//! window on a workspace of its own. The service only switches to and from it on the couch
//! shortcut; the script does the work.

use std::process::{Command, Stdio};

/// Couch mode runs but is hidden behind the desktop: the service watches couch Steam
/// (`QS_COUCH` in its environment) and the window manager says couch mode isn't shown.
pub fn hidden() -> bool {
    std::env::var_os("QS_COUCH").is_some() && crate::wm::couch_shown() == Some(false)
}

/// `qs-couch toggle`: next to this program, else on PATH. Returns at once.
pub fn toggle() {
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("qs-couch")));
    let exe = exe.filter(|p| p.exists()).unwrap_or_else(|| "qs-couch".into());
    // The script talks to Hyprland: give it the signature even when the service now watches
    // a gamescope display.
    match Command::new(&exe).arg("toggle").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(child) => {
            std::thread::spawn(move || {
                if let Ok(out) = child.wait_with_output()
                    && !out.status.success()
                {
                    crate::log!("qs-couch: {}", String::from_utf8_lossy(&out.stderr).trim());
                }
            });
        }
        Err(e) => crate::log!("couldn't run {}: {e}", exe.display()),
    }
}
