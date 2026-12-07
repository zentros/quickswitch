//! Notifications on Linux: `notify-send` on a desktop. Inside the gamescope session there is no
//! notification daemon, so the launcher shows its own toast (docs/LINUX.md §2); this is a no-op
//! there.

pub const APP_ID: &str = "QuickSwitch.App";

/// Nothing to register on Linux.
pub fn register(_icon_png: &std::path::Path) {}

/// Shows a notification without blocking the caller. Failures are ignored.
pub fn send(title: impl Into<String>, body: impl Into<String>) {
    let (title, body) = (title.into(), body.into());
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=QuickSwitch", &title, &body])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}
