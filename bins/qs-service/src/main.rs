//! `qs-service`: QuickSwitch in the background, next to Steam Big Picture.
//!
//! Steam stays the interface (library, launching, store, Steam Input). The service tracks
//! every game that runs in a QuickSwitch scope (started through `qs-wrap %command%` in its
//! Steam launch options), suspends and resumes it on a controller shortcut, resumes it when
//! Steam brings it back, keeps memory and video memory in check, and answers
//! `qs sessions|suspend|resume|close|recover` and the overlay on a socket. See
//! docs/FUNCTIONALITY-ONLY.md.

#[cfg(target_os = "linux")]
mod audio;
#[cfg(target_os = "linux")]
mod couch;
#[cfg(target_os = "linux")]
mod display;
#[cfg(target_os = "linux")]
mod focus;
#[cfg(target_os = "linux")]
mod wm;
#[cfg(target_os = "linux")]
mod input;
#[cfg(target_os = "linux")]
mod ipc;
#[cfg(target_os = "linux")]
mod manager;
#[cfg(target_os = "linux")]
mod preview;
#[cfg(target_os = "linux")]
mod steam;

/// A line in the service's log (stderr: the journal when run by systemd), with the time of day
/// to the millisecond.
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::log_line(format_args!($($t)*)) };
}

pub fn log_line(msg: std::fmt::Arguments<'_>) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let ms = t.as_millis() % 86_400_000;
    eprintln!("[{:02}:{:02}:{:02}.{:03} UTC] {msg}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
}

#[cfg(target_os = "linux")]
fn main() {
    use qs_platform::state::{Op, SessionState};
    use std::time::Duration;

    // Which display to watch, decided first, while this is the only thread (setting variables
    // isn't thread-safe): Steam's if it runs (display.rs), else the user manager's when systemd
    // started us before the graphical session exported its variables.
    if std::env::var_os("QS_SERVICE_SOCKET").is_none() {
        let from = display::steams().or_else(|| {
            std::env::var_os("DISPLAY").is_none().then(|| session_environment().into_iter().collect())
        });
        if let Some(env) = from {
            for k in display::KEYS {
                match env.get(k) {
                    // SAFETY: no other thread exists yet.
                    Some(v) => unsafe { std::env::set_var(k, v) },
                    // SAFETY: as above.
                    None => unsafe { std::env::remove_var(k) },
                }
            }
        }
    }
    // Next to Steam: watch gamescope, never steer it or tag its windows.
    qs_platform_linux::x11::set_passive();

    // `qs-service --probe`: what the service sees here (troubleshooting); changes nothing.
    if std::env::args().nth(1).as_deref() == Some("--probe") {
        qs_platform_linux::x11::set_passive();
        println!("display:        {}", display::describe(&display::current()));
        println!("Steam's:        {}", display::steams().map_or("Steam isn't running".into(), |e| display::describe(&e)));
        println!("window manager: {}", wm::detect().map_or("none we can ask (X11/gamescope only)".into(), |w| format!("{w:?}")));
        println!("gamescope:      {}", focus::in_gamescope());
        let front = focus::front_pid();
        let comm = |p: u32| std::fs::read_to_string(format!("/proc/{p}/comm")).unwrap_or_default().trim().to_string();
        println!("in front:       {}", front.map_or("unknown".into(), |p| format!("pid {p} ({})", comm(p))));
        println!("game scope:     {}", front.and_then(qs_platform_linux::game_scope_of).map_or("none".into(), |c| c.display().to_string()));
        return;
    }

    // Signals are taken by one thread (below), so block them everywhere first.
    // SAFETY: plain libc calls on a local signal set, before any other thread exists.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };

    let listener = match ipc::bind() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("qs-service: {e}");
            // 3: already running (the unit doesn't restart on it).
            std::process::exit(if e.kind() == std::io::ErrorKind::AddrInUse { 3 } else { 1 });
        }
    };
    let settings = qs_store::Settings::load();
    log!(
        "QuickSwitch service starting on {}: memory {:?}, VRAM guard {:?}, shortcut {} ({} ms)",
        display::describe(&display::current()),
        settings.memory_mode,
        settings.vram_guard,
        settings.controller_shortcut,
        settings.controller_hold_ms
    );
    let display = std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) || wm::available();
    if !display {
        log!("no DISPLAY: focus following and Big Picture return are off; the shortcut suspends the only running game");
    }
    let m = match manager::Manager::new(settings) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("qs-service: {e}");
            std::process::exit(1);
        }
    };
    ipc::serve(listener, m.clone());
    if std::env::var_os("QS_SERVICE_SOCKET").is_none() || std::env::var_os("QS_FOLLOW_PID").is_some() {
        display::follow();
    }
    input::spawn(m.clone());
    if display {
        let mm = m.clone();
        std::thread::Builder::new().name("focus".into()).spawn(move || focus::watch(mm)).expect("spawn focus thread");
    }
    if m.follows_steam() {
        let mm = m.clone();
        log!("Steam's Guide button suspends a game, Resume resumes it (freeze_with_steam)");
        std::thread::Builder::new()
            .name("steam choice".into())
            .spawn(move || focus::watch_steam_choice(mm))
            .expect("spawn steam choice thread");
    }

    // Discovery every second; memory numbers and policy every three.
    let mm = m.clone();
    std::thread::Builder::new()
        .name("monitor".into())
        .spawn(move || {
            let mut n = 0u64;
            loop {
                mm.refresh();
                if n % 3 == 0 {
                    mm.monitor();
                }
                n += 1;
                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .expect("spawn monitor thread");

    // Sleep: suspend what runs before the PC sleeps (logind waits for us), resume it on wake.
    if m.settings.freeze_on_sleep {
        let mm = m.clone();
        let slept = std::sync::Mutex::new(Vec::new());
        let r = qs_platform_linux::system::on_power_events(move |e| match e {
            qs_platform_linux::system::PowerEvent::Suspend => {
                let ids = mm.ids_in(SessionState::Running);
                for &id in &ids {
                    mm.request_and_wait(id, Op::Suspend, "the PC is going to sleep", Duration::from_secs(3));
                }
                log!("going to sleep: suspended {} game(s)", ids.len());
                *slept.lock().unwrap() = ids;
            }
            qs_platform_linux::system::PowerEvent::Resume => {
                let ids = std::mem::take(&mut *slept.lock().unwrap());
                for id in ids {
                    mm.request(id, Op::Resume, "the PC woke up", std::time::Instant::now());
                }
            }
        });
        if let Err(e) = r {
            log!("can't watch for sleep: {e}");
        }
    }

    // Wait for SIGTERM / SIGINT (stop: thaw everything first, if so configured) or SIGUSR1
    // (restart: exit leaving suspended games suspended; the next start finds them again).
    let mut sig: libc::c_int = 0;
    // SAFETY: set holds the signals blocked above; sig is a valid out pointer.
    unsafe { libc::sigwait(&set, &mut sig) };
    log!("stopping (signal {sig})");
    if sig == libc::SIGUSR1 {
        log!("restarting: suspended games stay suspended");
    } else if m.settings.thaw_on_exit {
        // Stopping the service on purpose must never leave a game frozen.
        let r = m.recover();
        log!("thawed before exit: {r:?}");
    }
    let _ = std::fs::remove_file(qs_ipc::service::socket_path());
}

/// DISPLAY, XAUTHORITY and WAYLAND_DISPLAY from `systemctl --user show-environment`.
#[cfg(target_os = "linux")]
fn session_environment() -> Vec<(String, String)> {
    let Ok(out) = std::process::Command::new("systemctl").args(["--user", "show-environment"]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| display::KEYS.contains(k))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("qs-service runs on Linux.");
    std::process::exit(1);
}
