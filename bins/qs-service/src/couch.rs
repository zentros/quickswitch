//! Couch mode (`qs-couch`): Steam's console interface in a full-screen gamescope window on the
//! desktop. The service switches to and from it on the couch shortcut (the script does the
//! work), and turns Steam's own way out of Big Picture into "back to the desktop".

use std::process::{Command, Stdio};

/// `qs-couch toggle`: next to this program, else on PATH. Returns at once.
pub fn toggle() {
    run("toggle");
}

fn run(what: &'static str) {
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("qs-couch")));
    let exe = exe.filter(|p| p.exists()).unwrap_or_else(|| "qs-couch".into());
    // The script talks to Hyprland: give it the signature even when the service now watches
    // a gamescope display.
    match Command::new(&exe).arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn() {
        Ok(child) => {
            std::thread::spawn(move || {
                if let Ok(out) = child.wait_with_output()
                    && !out.status.success()
                {
                    crate::log!("qs-couch: {}", String::from_utf8_lossy(&out.stderr).trim());
                }
            });
        }
        Err(e) => crate::log!("couldn't run {}: {e}", exe.display()),
    }
}

/// Steam's app id for its own windows (Big Picture, the main window, the overlay).
const STEAM_UI: u32 = 769;
/// Steam's main (desktop) window; Big Picture's title is something else.
const MAIN_WINDOW: &str = "Steam";

/// The service watches couch mode's gamescope (Steam runs there with `QS_COUCH=1`).
pub fn watching_couch() -> bool {
    std::env::var_os("QS_COUCH").is_some() && crate::focus::in_gamescope()
}

/// Steam's power menu has no "back to the desktop" that keeps Steam running in SteamOS mode
/// (it starts a logout and waits for it), so couch Steam runs without it, and the entry that
/// leaves Big Picture is the way out. When gamescope goes from showing Big Picture to showing
/// Steam's main window, that was chosen: the desktop is shown, and Big Picture is opened again
/// behind it (Steam's own `steam://open/bigpicture`), ready for the way back.
pub fn watch_big_picture_exit() {
    std::thread::Builder::new()
        .name("couch".into())
        .spawn(|| {
            let mut in_big_picture = false;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(250));
                let Some(x) = qs_platform_linux::x11::x() else { continue };
                let Some(w) = x.focused() else { continue };
                let wins = x.windows();
                let Some(&(_, app, _)) = wins.iter().find(|t| t.0 == w) else { continue };
                if app != STEAM_UI {
                    continue; // a game in front: neither
                }
                let main = x.title(w) == MAIN_WINDOW;
                if !main {
                    in_big_picture = true;
                } else if in_big_picture {
                    in_big_picture = false;
                    crate::log!("Steam left Big Picture: showing the desktop, Big Picture reopened behind it");
                    run("desktop");
                    let _ = Command::new("steam")
                        .args(["-ifrunning", "steam://open/bigpicture"])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|mut c| std::thread::spawn(move || c.wait()));
                }
            }
        })
        .expect("spawn couch thread");
}
