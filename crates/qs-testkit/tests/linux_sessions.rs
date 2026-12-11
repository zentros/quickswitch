//! Linux session reliability against the real kernel: adoption while a game forks, many fast
//! freeze/thaw cycles, cancellable eviction, the launch wrapper's scope, and recovery.
//!
//! Needs a systemd user session (the tests skip without one), like `freeze_thaw.rs`.
#![cfg(target_os = "linux")]

use qs_platform::{EvictOptions, FreezeJournal, ProcKey, ProcessBackend};
use qs_platform_linux::{LinuxBackend, cgroup_procs, kernel_frozen, procs, qs_scopes, thaw_cgroup};
use qs_store::Journal;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

fn no_session() -> bool {
    let missing = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none();
    if missing {
        eprintln!("skipped: no systemd user session");
    }
    missing
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        // Children were reparented; kill the whole process group we created.
        // SAFETY: plain syscall on a process group we own.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_in_own_group(script: &str) -> Kill {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new("sh");
    c.args(["-c", script]).process_group(0);
    Kill(c.spawn().expect("spawn sh"))
}

fn key(be: &LinuxBackend, pid: u32) -> ProcKey {
    let t0 = Instant::now();
    loop {
        if let Ok(k) = be.key_of(pid) {
            return k;
        }
        assert!(t0.elapsed() < Duration::from_secs(5));
        sleep(Duration::from_millis(10));
    }
}

/// A shell that forks a short-lived child every few milliseconds: adoption must not leave any
/// of them behind, and once frozen nothing new may appear.
#[test]
fn adoption_catches_children_forked_during_the_move() {
    if no_session() {
        return;
    }
    let be = LinuxBackend::new();
    let game = spawn_in_own_group("while :; do sleep 0.2 & sleep 0.003; done");
    let root = key(&be, game.0.id());
    sleep(Duration::from_millis(100));
    let group = be.adopt(root).unwrap();
    let cg = group.cgroup.clone().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::open_in(dir.path()).unwrap();
    be.freeze(&group, &mut journal).unwrap();
    assert_eq!(kernel_frozen(&cg), Some(true));

    // Everything in the tree is inside the scope.
    let in_scope = cgroup_procs(&cg);
    let tree: Vec<u32> = be.tree(root).unwrap().iter().map(|p| p.key.pid).collect();
    // Zombies (exited, not yet reaped) are dropped from cgroup.procs but still in the tree.
    let zombie = |p: &u32| {
        std::fs::read_to_string(format!("/proc/{p}/stat"))
            .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| r.trim_start().starts_with('Z')))
    };
    let outside: Vec<&u32> = tree.iter().filter(|p| !in_scope.contains(p) && !zombie(p)).collect();
    let why: Vec<String> = outside
        .iter()
        .map(|p| {
            let cg = std::fs::read_to_string(format!("/proc/{p}/cgroup")).unwrap_or_default();
            let st = std::fs::read_to_string(format!("/proc/{p}/stat")).unwrap_or_default();
            format!("{p}: cgroup {} stat {}", cg.trim(), st.trim())
        })
        .collect();
    assert!(outside.is_empty(), "left outside the scope: {why:?}");

    // Frozen means frozen: no new processes for a while.
    let before = cgroup_procs(&cg);
    sleep(Duration::from_millis(300));
    assert_eq!(cgroup_procs(&cg), before, "processes appeared in a frozen scope");

    for t in be.group_targets(&group) {
        assert!(be.thaw_target(&t).unwrap());
        journal.thawed(&t).unwrap();
    }
    assert_eq!(kernel_frozen(&cg), Some(false));
}

/// Fifty freeze/thaw cycles back to back, each verified by the kernel, with timings.
#[test]
fn many_fast_cycles_stay_consistent() {
    if no_session() {
        return;
    }
    let be = LinuxBackend::new();
    let game = spawn_in_own_group("while :; do :; done");
    let group = be.adopt(key(&be, game.0.id())).unwrap();
    let cg = group.cgroup.clone().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::open_in(dir.path()).unwrap();
    let (mut worst_freeze, mut worst_thaw) = (Duration::ZERO, Duration::ZERO);
    for _ in 0..50 {
        let t0 = Instant::now();
        be.freeze(&group, &mut journal).unwrap();
        worst_freeze = worst_freeze.max(t0.elapsed());
        assert_eq!(kernel_frozen(&cg), Some(true));
        let t0 = Instant::now();
        for t in be.group_targets(&group) {
            assert!(be.thaw_target(&t).unwrap());
            journal.thawed(&t).unwrap();
        }
        worst_thaw = worst_thaw.max(t0.elapsed());
        assert_eq!(kernel_frozen(&cg), Some(false));
    }
    eprintln!("50 cycles: worst freeze {worst_freeze:?}, worst thaw {worst_thaw:?}");
    assert!(journal.outstanding().unwrap().is_empty());
    assert!(worst_freeze < Duration::from_millis(500) && worst_thaw < Duration::from_millis(500));
}

/// Eviction stops promptly when asked to (a resume arrived), and says it stopped.
#[test]
fn eviction_can_be_cancelled() {
    if no_session() {
        return;
    }
    let be = LinuxBackend::new();
    // Holds 256 MiB of touched memory.
    let game = spawn_in_own_group("exec python3 -c 'b=bytearray(256<<20)\nfor i in range(0,len(b),4096): b[i]=1\nimport time\ntime.sleep(120)'");
    sleep(Duration::from_millis(800));
    let group = be.adopt(key(&be, game.0.id())).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::open_in(dir.path()).unwrap();
    be.freeze(&group, &mut journal).unwrap();

    let cancel = AtomicBool::new(true);
    let t0 = Instant::now();
    let r = be.evict_with(&group, &EvictOptions { cancel: Some(&cancel), ..Default::default() }).unwrap();
    assert!(r.cancelled, "{r:?}");
    assert!(t0.elapsed() < Duration::from_millis(200), "cancel took {:?}", t0.elapsed());

    cancel.store(false, Ordering::Relaxed);
    let r = be.evict_with(&group, &EvictOptions { cancel: Some(&cancel), ..Default::default() }).unwrap();
    eprintln!("evict: moved {} in {:?}; {:?}", r.moved(), r.elapsed, r.note);
    assert!(!r.cancelled);
    // Honest accounting: "mostly evicted" only when most of it really left RAM.
    assert_eq!(r.mostly_evicted(), r.after.resident <= r.before.resident / 4);

    for t in be.group_targets(&group) {
        be.thaw_target(&t).unwrap();
        journal.thawed(&t).unwrap();
    }
}

/// A process that enters its own scope before exec'ing (the Steam launch wrapper's trick) has
/// every child born inside it, and QuickSwitch finds that scope again by name.
#[test]
fn wrapper_scope_holds_everything_from_the_start() {
    if no_session() {
        return;
    }
    let unit = format!("qs-test-wrap-{}.scope", std::process::id());
    let game = spawn_in_own_group(&format!(
        "busctl --user call org.freedesktop.systemd1 /org/freedesktop/systemd1 org.freedesktop.systemd1.Manager \
         StartTransientUnit 'ssa(sv)a(sa(sv))' {unit} fail 1 PIDs au 1 $$ 0 >/dev/null && \
         sleep 0.2 & sleep 0.2 & wait; sleep 60"
    ));
    let t0 = Instant::now();
    let cg = loop {
        if let Some(cg) = qs_scopes().into_iter().find(|p| p.ends_with(&unit)) {
            break cg;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "scope {unit} never showed up");
        sleep(Duration::from_millis(20));
    };
    let group = qs_platform::Group { root: ProcKey { pid: game.0.id(), start_time: 0 }, members: vec![], cgroup: Some(cg.clone()) };
    // systemd creates the cgroup a moment before it moves the process in.
    let t0 = Instant::now();
    while !procs(&group).contains(&game.0.id()) {
        assert!(t0.elapsed() < Duration::from_secs(3), "the wrapper never landed in its scope");
        sleep(Duration::from_millis(5));
    }
    std::fs::write(cg.join("cgroup.freeze"), "1").unwrap();
    let t0 = Instant::now();
    while kernel_frozen(&cg) != Some(true) {
        assert!(t0.elapsed() < Duration::from_secs(3));
        sleep(Duration::from_millis(2));
    }
    // Recovery without any journal: thaw by scope alone.
    assert!(thaw_cgroup(&cg).unwrap());
    assert_eq!(kernel_frozen(&cg), Some(false));
}
