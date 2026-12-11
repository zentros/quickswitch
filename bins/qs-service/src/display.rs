//! Which display to watch: the one Steam runs on. That is your desktop's (Hyprland, KDE...),
//! the gamescope of Steam's own session, or a gamescope running as a window on the desktop:
//! the service follows Steam between them. Steam's environment says which (`DISPLAY`, and
//! `GAMESCOPE_WAYLAND_DISPLAY` inside gamescope). When it changes, the service restarts itself
//! in place (`exec`) with the new values: the environment can't be changed safely while
//! threads run. Suspended games stay suspended across that: their state is the kernel's.

use std::collections::BTreeMap;
use std::time::Duration;

/// The variables that say where the display is.
/// `QS_COUCH`: Steam runs in couch mode (qs-couch sets it).
pub const KEYS: [&str; 7] = [
    "DISPLAY",
    "XAUTHORITY",
    "WAYLAND_DISPLAY",
    "GAMESCOPE_WAYLAND_DISPLAY",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "QS_COUCH",
];

fn pick(env: impl Iterator<Item = (String, String)>) -> BTreeMap<String, String> {
    env.filter(|(k, v)| KEYS.contains(&k.as_str()) && !v.is_empty()).collect()
}

/// This process's values.
pub fn current() -> BTreeMap<String, String> {
    pick(std::env::vars())
}

/// The Steam client's values (`QS_FOLLOW_PID` names another process, for tests). None if Steam
/// isn't running.
pub fn steams() -> Option<BTreeMap<String, String>> {
    let pid = match std::env::var("QS_FOLLOW_PID").ok().and_then(|p| p.parse::<u32>().ok()) {
        Some(p) => p,
        None => steam_pid()?,
    };
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let env = raw.split(|b| *b == 0).filter_map(|e| {
        let (k, v) = std::str::from_utf8(e).ok()?.split_once('=')?;
        Some((k.to_string(), v.to_string()))
    });
    let m = pick(env);
    // Not started from a display at all (a headless Steam): nothing to follow.
    (m.contains_key("DISPLAY") || m.contains_key("WAYLAND_DISPLAY")).then_some(m)
}

/// The Steam client: a process of ours named `steam` running Steam's own binary.
fn steam_pid() -> Option<u32> {
    let uid = unsafe_uid();
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        if std::fs::read_to_string(e.path().join("comm")).ok()?.trim() != "steam" {
            return None;
        }
        let exe = std::fs::read_link(e.path().join("exe")).ok()?;
        let exe = exe.to_string_lossy();
        if !(exe.ends_with("/steamrt64/steam") || exe.ends_with("/ubuntu12_32/steam")) {
            return None;
        }
        let status = std::fs::read_to_string(e.path().join("status")).ok()?;
        let owner: u32 = status.lines().find(|l| l.starts_with("Uid:"))?.split_whitespace().nth(1)?.parse().ok()?;
        (owner == uid).then_some(pid)
    })
}

fn unsafe_uid() -> u32 {
    // SAFETY: getuid can't fail and has no preconditions.
    unsafe { libc::getuid() }
}

/// Restarts the service in place with Steam's display. Only returns if that fails.
fn reexec(target: &BTreeMap<String, String>) {
    use std::os::unix::process::CommandExt;
    let Ok(me) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(me);
    cmd.args(std::env::args_os().skip(1));
    for k in KEYS {
        match target.get(k) {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    let err = cmd.exec();
    crate::log!("couldn't restart with Steam's display: {err}");
}

/// Watches Steam's display every two seconds, forever; restarts the service when Steam is on
/// another one than ours. Steam not running: nothing changes.
pub fn follow() {
    std::thread::Builder::new()
        .name("display".into())
        .spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(target) = steams() else { continue };
                let now = current();
                if target != now {
                    crate::log!(
                        "Steam is on another display ({}); restarting the service on it (suspended games stay suspended)",
                        describe(&target)
                    );
                    reexec(&target);
                }
            }
        })
        .expect("spawn display thread");
}

/// "gamescope :1", "Hyprland :0", "X11 :0"...
pub fn describe(env: &BTreeMap<String, String>) -> String {
    let display = env.get("DISPLAY").map(String::as_str).unwrap_or("no X11");
    if env.contains_key("QS_COUCH") {
        format!("couch mode (gamescope {display})")
    } else if env.contains_key("GAMESCOPE_WAYLAND_DISPLAY") {
        format!("gamescope {display}")
    } else if env.contains_key("HYPRLAND_INSTANCE_SIGNATURE") {
        format!("Hyprland {display}")
    } else if env.contains_key("SWAYSOCK") {
        format!("Sway {display}")
    } else {
        format!("desktop {display}")
    }
}
