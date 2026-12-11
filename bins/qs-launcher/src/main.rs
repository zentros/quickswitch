//! QS Launcher: a full-screen, controller-first game library with Quick Resume, built on the
//! QuickSwitch engine. Runs instead of the QuickSwitch tray app (starting one hands the engine
//! over from the other; frozen games stay frozen).
//!
//! Guide button (or View + Menu held, or Alt+F5) over a game freezes it in place and opens a side
//! panel; Home takes you to the library. Alt+F6 resumes the last game.
#![cfg_attr(windows, windows_subsystem = "windows")]

/// A line in the session log, stamped with the time of day (hh:mm:ss.mmm), so it can be matched
/// with the engine's activity.log and the system journal.
macro_rules! log {
    ($($t:tt)*) => { crate::log_line(format_args!($($t)*)) };
}

#[cfg(any(windows, target_os = "linux"))]
fn log_line(msg: std::fmt::Arguments<'_>) {
    qs_engine::log_line("QS Launcher", msg);
}

#[cfg(any(windows, target_os = "linux"))]
mod art;
#[cfg(any(windows, target_os = "linux"))]
mod pad;
#[cfg(any(windows, target_os = "linux"))]
mod runner;
#[cfg(any(windows, target_os = "linux"))]
mod shell;
#[cfg(any(windows, target_os = "linux"))]
mod ui;

/// The platform layer: everything the launcher needs from the OS, with the same API on each
/// system, so the UI code is shared unchanged (docs/LINUX.md §2).
#[cfg(target_os = "linux")]
use qs_platform_linux as os;
#[cfg(windows)]
use qs_platform_windows as os;

#[cfg(any(windows, target_os = "linux"))]
fn main() {
    ui::run();
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    eprintln!("QS Launcher runs on Windows and Linux.");
    std::process::exit(1);
}
