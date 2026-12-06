//! QuickSwitch: tray app with a global freeze hotkey and a small window listing frozen games.
//!
//! `QuickSwitch.exe` opens the window. `QuickSwitch.exe --background` (used at sign-in and by
//! qs-launch) starts in the tray. A second copy just brings the first one's window forward.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod core;
#[cfg(windows)]
mod cover;
#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod notify;
#[cfg(windows)]
mod server;
#[cfg(windows)]
mod shots;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
fn main() {
    gui::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The QuickSwitch app is Windows-only for now; on Linux use the `qs` CLI.");
    std::process::exit(1);
}
