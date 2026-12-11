//! Hyprland, through its IPC socket (`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/
//! .socket.sock`): the window in front and focusing a window, for native Wayland games (Proton
//! with `PROTON_ENABLE_WAYLAND=1`, native ports), which X11 can't see. One short request per
//! connection, answered in well under a millisecond.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

fn socket() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let run = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(run).join("hypr").join(sig).join(".socket.sock"))
}

pub fn available() -> bool {
    socket().is_some_and(|p| p.exists())
}

fn request(cmd: &str) -> Option<String> {
    let mut s = UnixStream::connect(socket()?).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    s.write_all(cmd.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

/// The pid owning the focused window.
pub fn active_pid() -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(&request("j/activewindow")?).ok()?;
    v.get("pid")?.as_i64().filter(|&p| p > 0).map(|p| p as u32)
}

/// Focuses the first window owned by one of `pids`. False if there is none.
pub fn focus_any(pids: &[u32]) -> bool {
    let Some(clients) = request("j/clients").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else {
        return false;
    };
    let address = clients.as_array().into_iter().flatten().find_map(|c| {
        let pid = c.get("pid")?.as_i64()?;
        (pid > 0 && pids.contains(&(pid as u32))).then(|| c.get("address")?.as_str().map(str::to_string))?
    });
    match address {
        Some(a) => request(&format!("dispatch focuswindow address:{a}")).is_some_and(|r| r.trim() == "ok"),
        None => false,
    }
}
