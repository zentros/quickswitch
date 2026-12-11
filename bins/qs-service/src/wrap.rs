//! `qs-wrap`: put in a Steam game's launch options as `qs-wrap %command%`.
//!
//! Before the game starts, the wrapper moves itself into a new QuickSwitch scope
//! (`qs-steam-<appid>-<pid>.scope`) and then becomes the game (`exec`). Every process the game
//! ever starts is therefore born inside the scope: nothing to adopt later, nothing that can
//! escape the freezer, and all of its memory is charged to the scope.
//!
//! It also asks the QuickSwitch service whether video memory is short because a suspended game
//! holds it, and if so shows the overlay's "make room" screen (close it / start anyway / don't
//! start). Whatever fails here, the game still starts: the wrapper never stands between you and
//! playing.

#[cfg(target_os = "linux")]
fn main() {
    use std::os::unix::process::CommandExt;

    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--") {
        args.remove(0);
    }
    let Some((program, rest)) = args.split_first() else {
        eprintln!("usage: qs-wrap %command%   (in a Steam game's launch options)");
        std::process::exit(2);
    };
    let appid: Option<u32> = ["SteamAppId", "SteamGameId"]
        .iter()
        .find_map(|k| std::env::var(k).ok().and_then(|v| v.parse().ok()).filter(|v| *v != 0));
    let me = std::process::id();

    if !ask_service(appid) {
        eprintln!("qs-wrap: not starting the game (you chose not to)");
        std::process::exit(0);
    }

    let unit = match appid {
        Some(a) => format!("qs-steam-{a}-{me}.scope"),
        None => format!("qs-run-{me}.scope"),
    };
    let title = appid.map(|a| format!("Steam app {a}")).unwrap_or_else(|| program.to_string_lossy().into_owned());
    match qs_platform_linux::enter_new_scope(&unit, &title) {
        Ok(cg) => eprintln!("qs-wrap: running in {}", cg.display()),
        Err(e) => eprintln!("qs-wrap: couldn't create {unit} ({e}); starting the game without QuickSwitch"),
    }
    let err = std::process::Command::new(program).args(rest).exec();
    eprintln!("qs-wrap: couldn't start {}: {err}", program.to_string_lossy());
    std::process::exit(127);
}

/// Asks the service whether starting another game is risky now; on a warning, lets the player
/// choose in the overlay. True: go ahead.
#[cfg(target_os = "linux")]
fn ask_service(appid: Option<u32>) -> bool {
    use qs_ipc::service::{ServiceReply, ServiceRequest, client::Client};
    let Ok(mut c) = Client::connect() else { return true };
    let Ok(ServiceReply::Launch { warning: Some(warning), block, offer_close }) = c.call(&ServiceRequest::PreLaunch { appid })
    else {
        return true;
    };
    eprintln!("qs-wrap: {warning}");
    let overlay = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("qs-overlay")));
    let Some(overlay) = overlay.filter(|p| p.exists()) else { return true };
    let mut cmd = std::process::Command::new(overlay);
    cmd.arg("--make-room").arg(&warning);
    if let Some(id) = offer_close {
        cmd.arg("--offer").arg(id.to_string());
    }
    if block {
        cmd.arg("--block");
    }
    // Exit code 0: start the game (after closing the other one, if chosen). 1: don't.
    match cmd.status() {
        Ok(s) => s.code() != Some(1),
        Err(_) => true,
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("qs-wrap runs on Linux.");
    std::process::exit(1);
}
