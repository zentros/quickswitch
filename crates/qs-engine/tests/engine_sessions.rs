//! The engine end to end on Linux, against the real kernel: a game in its own scope is frozen,
//! asked again and again, thawed behind the engine's back, resumed, and recovered after a
//! "crash" (a second engine started on the same state). Needs a systemd user session.
#![cfg(target_os = "linux")]

use qs_engine::{Core, Why};
use qs_platform::state::SessionState;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

struct Game(Child);

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn state(core: &Core, id: u64) -> SessionState {
    core.views().into_iter().find(|v| v.id == id).map(|v| v.state).unwrap_or(SessionState::Exited)
}

fn frozen_cgroup(core: &Core, id: u64) -> std::path::PathBuf {
    core.sessions.iter().find(|s| s.rec.id == id).and_then(|s| s.rec.cgroup.clone()).expect("session has a cgroup")
}

#[test]
fn freeze_resume_and_recover_through_the_engine() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("skipped: no systemd user session");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: this is the only test in this binary, so no other thread reads the environment.
    unsafe {
        std::env::set_var("QS_STATE_DIR", dir.path().join("state"));
        std::env::set_var("QS_CONFIG_DIR", dir.path().join("config"));
    }
    // A "game" started straight into its own scope, as QS Launcher and the Steam wrapper do.
    let unit = format!("qs-game-test-{}", std::process::id());
    let game = Game(
        Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--collect", &format!("--unit={unit}"), "--", "sh", "-c", "while :; do sleep 0.01; done"])
            .spawn()
            .unwrap(),
    );
    sleep(Duration::from_millis(300));
    let pid = game.0.id();

    let mut core = Core::new().unwrap();
    let id = core.track(pid, "Test Game".into(), None).unwrap();
    assert_eq!(state(&core, id), SessionState::Running);

    // Freeze: accepted, verified by the kernel, fast.
    let t0 = Instant::now();
    core.freeze_session(id, Why::Home).unwrap();
    let took = t0.elapsed();
    eprintln!("freeze through the engine: {took:?}");
    assert_eq!(state(&core, id), SessionState::Suspended);
    let cg = frozen_cgroup(&core, id);
    assert_eq!(qs_platform_linux::kernel_frozen(&cg), Some(true));

    // Five more presses: refused, nothing queued, still frozen once.
    for _ in 0..5 {
        assert!(core.freeze_session(id, Why::Home).is_err());
    }
    assert_eq!(state(&core, id), SessionState::Suspended);

    // Thawed behind the engine's back (`qs panic`): the next tick believes the kernel.
    qs_platform_linux::thaw_cgroup(&cg).unwrap();
    core.tick();
    assert_eq!(state(&core, id), SessionState::Running);
    assert!(core.views().iter().all(|v| v.frozen_at_ms.is_none()));

    // Freeze and resume again, both verified.
    core.freeze_session(id, Why::Home).unwrap();
    let t0 = Instant::now();
    core.resume(id).unwrap();
    eprintln!("resume through the engine: {:?}", t0.elapsed());
    assert_eq!(state(&core, id), SessionState::Running);
    assert_eq!(qs_platform_linux::kernel_frozen(&cg), Some(false));
    // Resuming a running game is a no-op, not an error.
    core.resume(id).unwrap();

    // Crash while frozen: a new engine on the same state finds it frozen and can resume it.
    core.freeze_session(id, Why::Home).unwrap();
    drop(core);
    let mut core = Core::new().unwrap();
    assert_eq!(state(&core, id), SessionState::Suspended, "the frozen session survives a restart");
    core.resume(id).unwrap();
    assert_eq!(qs_platform_linux::kernel_frozen(&cg), Some(false));

    // An orphan: frozen scope whose session record is gone (state wiped). A new engine thaws it.
    core.freeze_session(id, Why::Home).unwrap();
    drop(core);
    std::fs::remove_dir_all(dir.path().join("state")).unwrap();
    let _core = Core::new().unwrap();
    assert_eq!(qs_platform_linux::kernel_frozen(&cg), Some(false), "QuickSwitch left a game frozen");
}
