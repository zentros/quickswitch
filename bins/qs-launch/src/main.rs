//! qs-launch: the target of QuickSwitch desktop shortcuts. Starts a game, or resumes it if frozen.
//!
//!   qs-launch.exe "C:\Games\Game\game.exe" [args]
//!
//! If QuickSwitch has the game frozen, it is resumed and focused. Otherwise the game is started
//! normally and registered with QuickSwitch. This process stays alive while the game is playing
//! and exits when the game exits or is frozen.
//!
//! Note: putting this in front of a launcher's command (e.g. a Steam launch option) does not make
//! the launcher see a frozen game as closed; Steam tracks the game's own process.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod launch {
    use qs_ipc::{Conn, Reply, Request, RoomOffer, pipe};
    use qs_platform::human_bytes;
    use qs_platform_windows::desktop;
    use std::fs::File;
    use std::path::PathBuf;
    use std::process::exit;
    use std::time::Duration;
    use windows_sys::Win32::System::Environment::GetCommandLineW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW,
    };

    fn message_box(msg: &str, style: MESSAGEBOX_STYLE) -> i32 {
        let text: Vec<u16> = msg.encode_utf16().chain(Some(0)).collect();
        let title: Vec<u16> = "QuickSwitch".encode_utf16().chain(Some(0)).collect();
        // SAFETY: both strings are NUL-terminated.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), style | MB_SETFOREGROUND) }
    }

    fn error_box(msg: &str) {
        message_box(msg, MB_OK | MB_ICONERROR);
    }

    /// Memory is nearly full: ask whether to close a frozen game before starting this one.
    fn offer_room(c: &mut Conn<File>, offer: &RoomOffer) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let mins = (now.as_millis() as u64).saturating_sub(offer.frozen_at_ms) / 60_000;
        let ago = if mins < 60 { format!("{mins} min") } else { format!("{} h {} min", mins / 60, mins % 60) };
        let msg = format!(
            "Your PC is almost out of memory.

Close {} (frozen for {ago}, using {}) before starting this game?

             Anything you haven't saved in {} will be lost. Choose No to start anyway.",
            offer.title,
            human_bytes(offer.bytes),
            offer.title
        );
        if message_box(&msg, MB_YESNO | MB_ICONWARNING) == IDYES && c.send(&Request::Quit { id: offer.id }).is_ok() {
            let _ = c.recv::<Reply>();
        }
    }

    /// Splits off the first token of a Windows command line (quoted or not).
    pub fn split_first(cmd: &str) -> (&str, &str) {
        let cmd = cmd.trim_start();
        if let Some(rest) = cmd.strip_prefix('"') {
            match rest.find('"') {
                Some(end) => (&rest[..end], rest[end + 1..].trim_start()),
                None => (rest, ""),
            }
        } else {
            match cmd.find(char::is_whitespace) {
                Some(end) => (&cmd[..end], cmd[end..].trim_start()),
                None => (cmd, ""),
            }
        }
    }

    /// This process's raw command line minus our own path: exactly what the caller asked to run.
    fn game_command_line() -> String {
        // SAFETY: GetCommandLineW returns a pointer to a NUL-terminated string owned by the process.
        let raw = unsafe {
            let p = GetCommandLineW();
            let len = (0..).take_while(|&i| *p.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
        };
        split_first(&raw).1.to_string()
    }

    fn connect() -> Option<Conn<File>> {
        let name = pipe::name();
        if let Ok(f) = pipe::connect(&name, Duration::from_millis(300)) {
            return Some(Conn::new(f));
        }
        // QuickSwitch isn't running: start it in the tray and try again.
        let app = std::env::current_exe().ok()?.parent()?.join("QuickSwitch.exe");
        std::process::Command::new(app).arg("--background").spawn().ok()?;
        pipe::connect(&name, Duration::from_secs(8)).ok().map(Conn::new)
    }

    /// Exits when the game exits (with its exit code) or when QuickSwitch says it was frozen.
    fn wait(mut conn: Option<Conn<File>>, pid: u32) -> ! {
        std::thread::spawn(move || {
            let code = desktop::wait_for_exit(pid).unwrap_or(0);
            exit(code as i32);
        });
        if let Some(c) = conn.as_mut() {
            while let Ok(Some(reply)) = c.recv::<Reply>() {
                if reply == Reply::Detach {
                    exit(0);
                }
            }
        }
        // QuickSwitch went away: keep standing in for the game until it exits.
        loop {
            std::thread::park();
        }
    }

    pub fn main() {
        let cmd = game_command_line();
        let (exe, _) = split_first(&cmd);
        if exe.is_empty() {
            error_box(concat!(
                "qs-launch starts or resumes a game.\n\n",
                "Usage: qs-launch.exe <game.exe> [arguments]"
            ));
            exit(2);
        }
        let exe = PathBuf::from(exe);
        // Let QuickSwitch bring the game to the front: we were started by the user, so we may.
        desktop::allow_any_foreground();

        let mut conn = connect();
        if let Some(c) = conn.as_mut()
            && c.send(&Request::Launch { exe: exe.clone() }).is_ok()
        {
            match c.recv::<Reply>() {
                Ok(Some(Reply::Resumed { pid })) => {
                    // We were started by the user (or by Steam on their click), so we may take the
                    // foreground; QuickSwitch may not. Give its window a moment to reappear first.
                    std::thread::sleep(Duration::from_millis(150));
                    desktop::focus_process(&[pid]);
                    wait(conn, pid)
                }
                Ok(Some(Reply::Error { message })) => {
                    error_box(&format!("Couldn't resume the game: {message}"));
                    exit(1);
                }
                Ok(Some(Reply::Spawn { make_room })) => {
                    if let Some(offer) = make_room {
                        offer_room(c, &offer);
                    }
                }
                _ => conn = None,
            }
        } else {
            conn = None;
        }

        let game = match desktop::spawn_suspended(&cmd) {
            Ok(g) => g,
            Err(e) => {
                error_box(&format!("Couldn't start {}:\n{e}", exe.display()));
                exit(1);
            }
        };
        if let Some(c) = conn.as_mut() {
            let ok = c.send(&Request::Register { pid: game.pid, exe }).is_ok()
                && matches!(c.recv::<Reply>(), Ok(Some(Reply::Ok)));
            if !ok {
                conn = None;
            }
        }
        game.resume();
        wait(conn, game.pid)
    }

    #[cfg(test)]
    mod tests {
        use super::split_first;

        #[test]
        fn splits_quoted_and_bare_tokens() {
            assert_eq!(
                split_first(r#""C:\Program Files\qs-launch.exe" "C:\G\g.exe" -x"#),
                (r"C:\Program Files\qs-launch.exe", r#""C:\G\g.exe" -x"#)
            );
            assert_eq!(split_first(r#""C:\G\g.exe" -x"#), (r"C:\G\g.exe", "-x"));
            assert_eq!(split_first(r"qs-launch.exe C:\G\g.exe"), ("qs-launch.exe", r"C:\G\g.exe"));
            assert_eq!(split_first(""), ("", ""));
        }
    }
}

#[cfg(windows)]
fn main() {
    launch::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("qs-launch is Windows-only for now.");
    std::process::exit(1);
}
