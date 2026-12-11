//! The QuickSwitch engine, shared by the tray app (`QuickSwitch.exe`) and QS Launcher.
//!
//! Exactly one app runs the engine at a time (see [`instance`]): it freezes and resumes games,
//! owns the freeze shortcuts and serves the launcher-stub pipe. Starting the other app hands the
//! engine over; frozen games stay frozen across the handover because sessions are persisted.
#![cfg(any(windows, target_os = "linux"))]

/// The platform layer, with the same API on each system (docs/LINUX.md §2).
#[cfg(target_os = "linux")]
pub use qs_platform_linux as os;
#[cfg(windows)]
pub use qs_platform_windows as os;

// Windows-only pieces have a Linux file with the same API next to them.
#[cfg_attr(target_os = "linux", path = "linux/autostart.rs")]
pub mod autostart;
mod audio_queue;
pub mod core;
#[cfg_attr(target_os = "linux", path = "linux/cover.rs")]
pub mod cover;
pub mod icon;
#[cfg_attr(target_os = "linux", path = "linux/instance.rs")]
pub mod instance;
#[cfg_attr(target_os = "linux", path = "linux/notify.rs")]
pub mod notify;
pub mod server;
pub mod shots;

pub use core::{Core, Eviction, HIBERNATE_OFF, SessionView, VramWarning, Why, exe_id, gpu_memory, now_ms, run_eviction};

/// A line on stderr (QS Launcher's session log on Linux), stamped with the time of day to the
/// millisecond so it lines up with `activity.log` and the system journal.
pub fn log_line(who: &str, msg: std::fmt::Arguments<'_>) {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (h, m) = os::shell::local_time();
    let (s, ms) = (since.as_secs() % 60, since.subsec_millis());
    eprintln!("[{h:02}:{m:02}:{s:02}.{ms:03}] {who}: {msg}");
}

/// The app has no console, so panics go to `crash.log` in the state folder.
pub fn log_panics() {
    let path = qs_store::default_state_dir().join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let bt = std::backtrace::Backtrace::force_capture();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] {info}\n{bt}\n", now_ms());
        }
    }));
}

/// Writes the app icon where Windows notifications can read it, and registers the app for them.
pub fn setup_notifications() {
    let path = qs_store::default_state_dir().join("icon.png");
    if !path.exists() {
        let _ = std::fs::create_dir_all(qs_store::default_state_dir());
        if let Ok(f) = std::fs::File::create(&path) {
            let mut enc = png::Encoder::new(std::io::BufWriter::new(f), 64, 64);
            enc.set_color(png::ColorType::Rgba);
            if let Ok(mut w) = enc.write_header() {
                let _ = w.write_image_data(&icon::rgba(64));
            }
        }
    }
    notify::register(&path);
}

use os::system::{self, PowerEvent};
use std::sync::{Arc, Mutex};

/// Starts what every engine host runs in the background: sleep/wake handling, and a 3 s tick
/// that forgets closed games, refreshes memory numbers and runs the memory manager. `changed`
/// is called after each tick and power event (repaint the UI).
pub fn start_background(core: Arc<Mutex<Core>>, changed: impl Fn() + Send + Sync + 'static) {
    let changed = Arc::new(changed);
    let (c, ch) = (core.clone(), changed.clone());
    let watched = system::on_power_events(move |e| {
        let mut core = c.lock().unwrap();
        match e {
            PowerEvent::Suspend => core.on_sleep(),
            PowerEvent::Resume => core.on_wake(),
        }
        drop(core);
        ch();
    });
    if let Err(e) = watched {
        core.lock().unwrap().note(format!("Can't watch for sleep: {e}"));
    }
    std::thread::Builder::new()
        .name("tick".into())
        .spawn(move || {
            loop {
                {
                    let mut c = core.lock().unwrap();
                    c.prune();
                    c.tick();
                }
                changed();
                // Frozen games' memory to disk (Linux), with the engine unlocked meanwhile.
                loop {
                    let Some(job) = core.lock().unwrap().next_eviction() else { break };
                    let t0 = std::time::Instant::now();
                    let r = run_eviction(&job);
                    core.lock().unwrap().finish_eviction(job, r, t0.elapsed());
                    changed();
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
        })
        .expect("spawn tick thread");
}

/// "Power off and keep my games": freezes everything, hibernates, and returns once the PC is
/// back on. The core is unlocked while hibernating (the sleep handler needs it).
pub fn power_off(core: &Arc<Mutex<Core>>, before_hibernate: impl FnOnce()) -> Result<(), String> {
    core.lock().unwrap().prepare_power_off()?;
    before_hibernate();
    let result = system::hibernate();
    let mut c = core.lock().unwrap();
    match result {
        Ok(()) => {
            c.after_power_on();
            Ok(())
        }
        Err(e) => {
            let msg = format!("Couldn't hibernate: {e}. Your games are frozen; resume them from QuickSwitch.");
            c.note(msg.clone());
            Err(msg)
        }
    }
}
