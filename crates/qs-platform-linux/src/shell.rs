//! What a full-screen launcher needs from the session. Inside gamescope the launcher is the main
//! app and gamescope shows one window at a time, so "placing" the launcher means asking gamescope
//! to show it (see `x11.rs`); on a desktop the window manager places it.

use crate::desktop::{self, WindowId};
use crate::x11::x;
use std::path::{Path, PathBuf};

/// gamescope (or the desktop) places the launcher's window; it just asks for full screen.
pub const PLACES_WINDOW: bool = false;

/// Whether the launcher is the session (it runs inside gamescope): leaving it for the desktop
/// means ending the session.
pub fn owns_session() -> bool {
    x().is_some_and(|x| x.gamescope)
}

/// Shows the launcher.
pub fn place_full(w: WindowId, _topmost: bool) {
    desktop::focus(w);
}

pub fn drop_topmost(_w: WindowId) {}

/// The launcher stays behind `under`: gamescope falls back to it if the game's windows go away.
pub fn place_behind(w: WindowId, under: Option<WindowId>) {
    match under {
        Some(u) => {
            desktop::focus(u);
        }
        None => release(w),
    }
}

/// Lets another program's window come up (a store's dialog).
pub fn send_to_back(w: WindowId) {
    release(w);
}

pub fn fills_monitor(_w: WindowId) -> bool {
    true
}

/// Gets out of the way: gamescope shows the newest window instead (a game, a store's dialog).
pub fn hide(w: WindowId) {
    release(w);
}

fn release(launcher: WindowId) {
    if let Some(x) = x() {
        x.release_soon(launcher as u32);
    }
}

/// Opens a link (`steam://...`) with the program registered for it.
pub fn open_uri(uri: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open").arg(uri).spawn().map(drop).map_err(|e| format!("couldn't open it ({e})"))
}

/// Starts `path` with `args` (split on spaces; quotes group words) in `dir`, in its own systemd
/// scope (`qs-game-*.scope`) when the user's systemd is running: the game and everything it starts
/// are then frozen as one, and its memory is charged to the scope, so moving it out of RAM
/// reaches all of it (see the crate's docs).
pub fn start_exe(path: &Path, args: &str, dir: Option<&Path>) -> std::io::Result<()> {
    start_command(&[path.as_os_str().to_owned()], args, &[], dir)
}

/// Starts `argv` (then `args`, split like a command line) with extra environment variables, in
/// the game's own scope when there can be one.
pub fn start_command(
    argv: &[std::ffi::OsString],
    args: &str,
    env: &[(String, std::ffi::OsString)],
    dir: Option<&Path>,
) -> std::io::Result<()> {
    let Some((program, rest)) = argv.split_first() else {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "nothing to start"));
    };
    let mut cmd = match own_scope() {
        Some(unit) => {
            // `--scope` runs the command in place (same pid, environment and folder).
            let mut c = std::process::Command::new("systemd-run");
            c.args(["--user", "--scope", "--quiet", "--collect", &format!("--unit={unit}"), "--"]).arg(program);
            c
        }
        None => std::process::Command::new(program),
    };
    cmd.args(rest).args(split_args(args));
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    cmd.spawn().map(drop)
}

/// A fresh scope name, if games can be started in one (the user's systemd manager is running).
fn own_scope() -> Option<String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    if !Path::new(&runtime).join("systemd/private").exists() {
        return None;
    }
    let n = N.fetch_add(1, Ordering::Relaxed);
    Some(format!("qs-game-{}-{n}", std::process::id()))
}

fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The local time of day, hours and minutes.
pub fn local_time() -> (u8, u8) {
    // SAFETY: time() and localtime_r() fill local values.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return (0, 0);
        }
        (tm.tm_hour as u8, tm.tm_min as u8)
    }
}

/// Folders to look for the launcher's fonts in, most preferred first (docs/LINUX.md §1.2):
/// the launcher's own font folder, a Windows install on a mounted drive (dual boot), then the
/// user's and the system's font folders (Segoe in any of them is used as is).
pub fn font_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data =
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let user = std::env::var("USER").unwrap_or_default();
    let mut dirs = Vec::new();
    if let Some(d) = &data {
        dirs.push(d.join("qs-launcher/fonts"));
    }
    for mounts in ["/mnt".to_string(), format!("/media/{user}"), format!("/run/media/{user}"), "/media".into()] {
        dirs.extend(windows_fonts_under(Path::new(&mounts)));
    }
    if let Some(d) = &data {
        dirs.push(d.join("fonts"));
    }
    if let Some(h) = &home {
        dirs.push(h.join(".fonts"));
    }
    dirs.push("/usr/local/share/fonts".into());
    dirs.push("/usr/share/fonts".into());
    dirs
}

/// `<drive>/Windows/Fonts` for every drive mounted under `mounts`.
fn windows_fonts_under(mounts: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(mounts) else { return Vec::new() };
    entries
        .flatten()
        .flat_map(|e| ["Windows/Fonts", "WINDOWS/Fonts"].map(|f| e.path().join(f)))
        .filter(|p| p.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::split_args;

    #[test]
    fn args_split_on_spaces_and_keep_quoted_words() {
        assert_eq!(split_args(r#"-w 1920 "C:\My Game" """#), vec!["-w", "1920", r"C:\My Game", ""]);
        assert!(split_args("   ").is_empty());
    }
}
