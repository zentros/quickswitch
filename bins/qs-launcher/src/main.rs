//! QS Launcher: a full-screen, controller-first game library with Quick Resume, built on the
//! QuickSwitch engine. Runs instead of the QuickSwitch tray app (starting one hands the engine
//! over from the other; frozen games stay frozen).
//!
//! Guide button (or View + Menu held, or Alt+F5) over a game freezes it in place and opens a side
//! panel; Home takes you to the library. Alt+F6 resumes the last game.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod art;
#[cfg(windows)]
mod pad;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    ui::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("QS Launcher is Windows-only for now.");
    std::process::exit(1);
}
