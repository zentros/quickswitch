//! `qs-overlay`: a small controller-first screen for the QuickSwitch service. Not a launcher:
//! Steam Big Picture stays the library; this only shows the games QuickSwitch holds and acts on
//! them. Open it from Steam (add it as a non-Steam game), with `qs-overlay` from a terminal, or
//! let `qs-wrap` open it in "make room" mode when video memory is short.
//!
//! Controller: up/down choose, A resume or suspend, X close (press twice), B leave.
//! Keyboard: arrows, Enter, Delete (twice), Escape.
//!
//! `--make-room <message> [--offer <id>] [--block]`: before a game starts. Exit code 0 starts
//! it (after closing the offered game, if chosen), 1 doesn't.

#[cfg(target_os = "linux")]
mod app;

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let room = args.iter().any(|a| a == "--make-room").then(|| app::MakeRoom {
        message: arg("--make-room").unwrap_or_default(),
        offer: arg("--offer").and_then(|v| v.parse().ok()),
        block: args.iter().any(|a| a == "--block"),
    });
    std::process::exit(app::run(room));
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("qs-overlay runs on Linux.");
    std::process::exit(1);
}
