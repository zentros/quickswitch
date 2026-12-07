//! Start at sign-in on Linux: an XDG autostart entry (`~/.config/autostart/quickswitch.desktop`).
//! In the gamescope session (docs/LINUX.md §3) the launcher *is* the session, so this only
//! matters on a regular desktop.

use std::path::PathBuf;

fn entry() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("autostart").join("quickswitch.desktop"))
}

/// The command to run at sign-in for these settings, or `None` when nothing should start.
pub fn command(settings: &qs_store::Settings) -> Option<String> {
    if !settings.start_with_windows {
        return None;
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(if settings.boot_into_launcher {
        format!("\"{}\"", dir.join("QSLauncher").display())
    } else {
        format!("\"{}\" --background", dir.join("quickswitch").display())
    })
}

/// Makes the autostart entry match the settings.
pub fn apply(settings: &qs_store::Settings) -> Result<(), String> {
    let Some(path) = entry() else { return Err("no home folder".into()) };
    match command(settings) {
        Some(cmd) => {
            let text = format!(
                "[Desktop Entry]\nType=Application\nName=QuickSwitch\nExec={cmd}\nX-GNOME-Autostart-enabled=true\n"
            );
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, text).map_err(|e| format!("couldn't set up start at sign-in ({e})"))
        }
        None => {
            let _ = std::fs::remove_file(&path);
            Ok(())
        }
    }
}
