//! End-to-end: freeze, evict, thaw and crash-recover a real process tree on the host OS.
//!
//! On Linux this needs a systemd user session, and the test itself must run inside it
//! (CI uses `systemd-run --user --scope`). Without one the Linux test is skipped.

use qs_platform::{FreezeJournal, ProcKey, ProcessBackend};
use qs_store::Journal;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn backend() -> Box<dyn ProcessBackend> {
    #[cfg(windows)]
    return Box::new(qs_platform_windows::WindowsBackend::new());
    #[cfg(target_os = "linux")]
    return Box::new(qs_platform_linux::LinuxBackend::new());
}

fn read_tick(p: &Path) -> u64 {
    std::fs::read_to_string(p).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

fn wait_for_ticks(p: &Path) {
    let t0 = Instant::now();
    while read_tick(p) < 5 {
        assert!(t0.elapsed() < Duration::from_secs(15), "fake-game never started ticking: {}", p.display());
        sleep(Duration::from_millis(20));
    }
}

/// True if the counter advances within `window`. The game rewrites the file 100 times a second,
/// so a read can catch it empty (0): keep looking until the window ends rather than trusting one
/// read. (A frozen game never writes, so its count always reads whole.)
fn is_running(p: &Path, window: Duration) -> bool {
    let a = read_tick(p);
    let deadline = Instant::now() + window;
    while Instant::now() < deadline {
        sleep(Duration::from_millis(20));
        if read_tick(p) > a {
            return true;
        }
    }
    false
}

struct Game {
    child: Child,
    ticks: Vec<PathBuf>,
}

impl Drop for Game {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn spawn_game(dir: &Path) -> Game {
    let tick = dir.join("tick");
    // On Linux, in its own scope from the start, as QS Launcher starts games: its memory is then
    // charged to that scope and can be moved out of RAM.
    let mut cmd = if cfg!(target_os = "linux") {
        let mut c = Command::new("systemd-run");
        let unit = format!("--unit=qs-test-{}", std::process::id());
        c.args(["--user", "--scope", "--quiet", "--collect", &unit, "--", env!("CARGO_BIN_EXE_fake-game")]);
        c
    } else {
        Command::new(env!("CARGO_BIN_EXE_fake-game"))
    };
    let child = cmd
        .args(["--mb", "128", "--children", "2", "--lifetime", "120", "--tick-file"])
        .arg(&tick)
        .spawn()
        .expect("spawn fake-game");
    let ticks = vec![tick.clone(), dir.join("tick.child0"), dir.join("tick.child1")];
    for t in &ticks {
        wait_for_ticks(t);
    }
    Game { child, ticks }
}

fn root_key(be: &dyn ProcessBackend, pid: u32) -> ProcKey {
    be.list().unwrap().into_iter().find(|p| p.key.pid == pid).expect("fake-game in process list").key
}

fn linux_session_missing() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
}

#[test]
fn freeze_evict_thaw_and_panic_recovery() {
    if linux_session_missing() {
        eprintln!("skipped: no systemd user session (DBUS_SESSION_BUS_ADDRESS unset)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let be = backend();
    let be = be.as_ref();
    let game = spawn_game(dir.path());
    let root = root_key(be, game.child.id());

    // Adopt finds the whole tree.
    let group = be.adopt(root).unwrap();
    assert!(group.members.len() >= 3, "expected root + 2 children, got {:?}", group.members);

    // Freeze: every counter stops.
    let mut journal = Journal::open_in(&dir.path().join("state")).unwrap();
    let report = be.freeze(&group, &mut journal).unwrap();
    assert!(report.skipped.is_empty(), "skipped: {:?}", report.skipped);
    assert!(report.elapsed < Duration::from_millis(500), "freeze took {:?}", report.elapsed);
    for t in &game.ticks {
        assert!(!is_running(t, Duration::from_millis(300)), "{} still ticking while frozen", t.display());
    }
    assert!(!journal.outstanding().unwrap().is_empty());

    // Evict: the resident set shrinks (on Linux it needs swap to go to).
    let ev = be.evict(&group).unwrap();
    eprintln!("evict: {:?} -> {:?} ({:?}) note={:?}", ev.before, ev.after, ev.elapsed, ev.note);
    let swap = std::fs::read_to_string("/proc/swaps").is_ok_and(|s| s.lines().count() > 1);
    if cfg!(windows) || swap {
        assert!(ev.before.resident > 100 << 20, "the game's memory wasn't counted: {ev:?}");
        assert!(ev.after.resident < ev.before.resident / 2, "working set barely moved: {ev:?}");
    }

    // Thaw (with prefetch): counters restart.
    let pf = be.prefetch(&group).unwrap();
    eprintln!("prefetch: {pf:?}");
    for t in be.group_targets(&group) {
        for _ in 0..journal.count_for(&t).unwrap() {
            assert!(be.thaw_target(&t).unwrap());
            journal.thawed(&t).unwrap();
        }
    }
    assert!(journal.outstanding().unwrap().is_empty());
    // Just evicted: without prefetch (Linux needs CAP_SYS_NICE for it) the game first pages its
    // memory back in, which on a slow CI disk can take well over the usual 300 ms.
    for t in &game.ticks {
        assert!(is_running(t, Duration::from_secs(3)), "{} did not resume", t.display());
    }

    // Crash recovery: freeze, "lose" the process state, recover purely from the journal file.
    let group = be.adopt(root).unwrap();
    be.freeze(&group, &mut journal).unwrap();
    drop(journal);
    let mut journal = Journal::open_in(&dir.path().join("state")).unwrap();
    let outstanding = journal.outstanding().unwrap();
    assert!(!outstanding.is_empty());
    for o in outstanding {
        for _ in 0..o.count {
            be.thaw_target(&o.target).unwrap();
            journal.thawed(&o.target).unwrap();
        }
    }
    for t in &game.ticks {
        assert!(is_running(t, Duration::from_millis(300)), "{} not recovered by journal replay", t.display());
    }
}

#[test]
fn refuses_protected_processes() {
    let be = backend();
    let all = be.list().unwrap();
    // QuickSwitch never freezes itself.
    let own = all.iter().find(|p| p.key.pid == std::process::id()).unwrap();
    assert!(matches!(be.adopt(own.key), Err(qs_platform::Error::Protected { .. })));
    // Nor desktop / system processes.
    let system = all.iter().find(|p| {
        ["explorer.exe", "dwm.exe", "systemd"].contains(&p.name.to_ascii_lowercase().as_str()) && p.key.pid > 4
    });
    if let Some(p) = system {
        assert!(matches!(
            be.adopt(p.key),
            Err(qs_platform::Error::Protected { .. } | qs_platform::Error::AccessDenied { .. })
        ));
    }
}
