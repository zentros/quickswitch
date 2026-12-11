//! The desktop's window manager, asked (never configured) at run time: which window is in front,
//! and putting a game's window in front. Only what the running compositor offers through its own
//! IPC is used; nothing in its settings is changed.
//!
//! - Hyprland: its socket. Commands are sent in the syntax this Hyprland understands: the Lua
//!   one (`hl.dsp.focus({...})`, 0.57 and later) or the classic one (`focuswindow ...`), found out
//!   once with a command that does nothing.
//! - Sway: `swaymsg`.
//! - Anything else: none (X11 and gamescope are read directly, see focus.rs).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wm {
    Hyprland { lua: bool },
    Sway,
}

/// The window manager in use, if it is one we can ask.
pub fn detect() -> Option<Wm> {
    static WM: OnceLock<Option<Wm>> = OnceLock::new();
    *WM.get_or_init(|| {
        if hypr_socket().is_some_and(|p| p.exists()) {
            // A no-op in the Lua syntax: "ok" there, an unknown dispatcher in the classic one.
            let lua = hypr("dispatch hl.dsp.no_op()").is_some_and(|r| r.trim() == "ok");
            return Some(Wm::Hyprland { lua });
        }
        if std::env::var_os("SWAYSOCK").is_some() && swaymsg(&["-t", "get_version"]).is_some() {
            return Some(Wm::Sway);
        }
        None
    })
}

pub fn available() -> bool {
    detect().is_some()
}

/// The pid owning the focused window.
pub fn active_pid() -> Option<u32> {
    match detect()? {
        Wm::Hyprland { .. } => {
            let v: serde_json::Value = serde_json::from_str(&hypr("j/activewindow")?).ok()?;
            v.get("pid")?.as_i64().filter(|&p| p > 0).map(|p| p as u32)
        }
        Wm::Sway => {
            let tree: serde_json::Value = serde_json::from_str(&swaymsg(&["-t", "get_tree", "-r"])?).ok()?;
            focused_pid(&tree)
        }
    }
}

/// Couch mode (qs-couch) is on screen: Hyprland shows its special workspace "couch", Sway has
/// its workspace "couch" visible. None when the window manager can't say.
pub fn couch_shown() -> Option<bool> {
    match detect()? {
        Wm::Hyprland { .. } => {
            let v: serde_json::Value = serde_json::from_str(&hypr("j/monitors")?).ok()?;
            Some(v.as_array()?.iter().any(|m| {
                m.pointer("/specialWorkspace/name").and_then(|n| n.as_str()) == Some("special:couch")
            }))
        }
        Wm::Sway => {
            let v: serde_json::Value = serde_json::from_str(&swaymsg(&["-t", "get_workspaces", "-r"])?).ok()?;
            Some(v.as_array()?.iter().any(|w| {
                w.get("name").and_then(|n| n.as_str()) == Some("couch")
                    && w.get("visible").and_then(|b| b.as_bool()) == Some(true)
            }))
        }
    }
}

/// Focuses a window of one of `pids`. False if there is none, or the window manager refused.
pub fn focus_any(pids: &[u32]) -> bool {
    match detect() {
        Some(Wm::Hyprland { lua }) => {
            let Some(clients) = hypr("j/clients").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            else {
                return false;
            };
            let address = clients.as_array().into_iter().flatten().find_map(|c| {
                let pid = c.get("pid")?.as_i64()?;
                (pid > 0 && pids.contains(&(pid as u32))).then(|| c.get("address")?.as_str().map(str::to_string))?
            });
            let Some(a) = address else { return false };
            let cmd = if lua {
                format!("dispatch hl.dsp.focus({{ window = \"address:{a}\" }})")
            } else {
                format!("dispatch focuswindow address:{a}")
            };
            hypr(&cmd).is_some_and(|r| r.trim() == "ok")
        }
        Some(Wm::Sway) => pids.iter().any(|p| swaymsg(&[&format!("[pid={p}] focus")]).is_some_and(|r| r.contains("true"))),
        None => false,
    }
}

// ---- Hyprland ----

fn hypr_socket() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let run = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(run).join("hypr").join(sig).join(".socket.sock"))
}

/// One request on Hyprland's socket (one per connection), answered in well under a millisecond.
fn hypr(cmd: &str) -> Option<String> {
    let mut s = UnixStream::connect(hypr_socket()?).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    s.write_all(cmd.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    Some(out)
}

// ---- Sway ----

fn swaymsg(args: &[&str]) -> Option<String> {
    let out = Command::new("swaymsg").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The focused node's pid in a `get_tree` answer.
fn focused_pid(node: &serde_json::Value) -> Option<u32> {
    if node.get("focused").and_then(serde_json::Value::as_bool) == Some(true) {
        return node.get("pid")?.as_u64().map(|p| p as u32);
    }
    ["nodes", "floating_nodes"]
        .iter()
        .filter_map(|k| node.get(k)?.as_array())
        .flatten()
        .find_map(focused_pid)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sway_focus_is_found_anywhere_in_the_tree() {
        let tree = serde_json::json!({
            "focused": false,
            "nodes": [{ "focused": false, "nodes": [{ "focused": false, "pid": 1 }],
                        "floating_nodes": [{ "focused": true, "pid": 42 }] }]
        });
        assert_eq!(super::focused_pid(&tree), Some(42));
    }
}
