//! Steam, through what it offers on purpose: its URL handler (`steam://`), its reaper's
//! command line (`SteamLaunch AppId=<id>`), and the launch wrapper in a game's launch options.
//! Nothing here edits Steam's files or calls undocumented interfaces.

use qs_platform::ProcessBackend;
use qs_platform_linux::LinuxBackend;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Asks the running Steam to show Big Picture (`-ifrunning`: never starts a new Steam).
/// Returns at once.
pub fn show_big_picture() {
    let spawned = Command::new("steam")
        .args(["-ifrunning", "steam://open/bigpicture"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = spawned {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// A Steam game started without `qs-wrap` (its window belongs to `pid`): moves the process tree
/// of its reaper (`reaper SteamLaunch AppId=<id>`) into a QuickSwitch scope. Best effort:
/// memory it allocated before the move stays counted elsewhere, and a child forked at the exact
/// moment of the move is caught by a second look (see `LinuxBackend::adopt`).
pub fn adopt_game(be: &LinuxBackend, pid: u32) -> Option<PathBuf> {
    let app = qs_platform_linux::x11::steam_app_of(pid)?;
    let reaper = reaper_of(app)?;
    let key = be.key_of(reaper).ok()?;
    match be.adopt(key) {
        Ok(g) => {
            crate::log!("adopted Steam app {app} (reaper pid {reaper}) started without qs-wrap");
            g.cgroup
        }
        Err(e) => {
            crate::log!("couldn't adopt Steam app {app}: {e}");
            None
        }
    }
}

/// The pid of Steam's reaper for `app`.
fn reaper_of(app: u32) -> Option<u32> {
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let cmd = std::fs::read(e.path().join("cmdline")).ok()?;
        (qs_platform_linux::x11::steam_launch_app(&cmd) == Some(app)).then_some(pid)
    })
}
