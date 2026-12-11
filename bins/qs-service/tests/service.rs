//! The service end to end, with real processes and the real kernel: a "game" started through
//! `qs-wrap` is found, suspended and resumed over the socket, hammered with shortcut presses,
//! survives a service restart, is thawed when the service stops, and is closed on request.
//! Needs a systemd user session (skips without one).
#![cfg(target_os = "linux")]

use qs_ipc::service::{ServiceReply, ServiceRequest, SessionInfo, client::Client};
use qs_platform::state::SessionState;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Env {
    dir: tempfile::TempDir,
    sock: PathBuf,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        // No Big Picture popping up on the desktop running the tests, no pictures, and no "video
        // memory is short" prompt when the machine's own games fill the graphics card.
        std::fs::write(
            dir.path().join("config/config.toml"),
            "return_to_steam = false\npreviews = false\nmute_frozen = false\nmemory_mode = \"disabled\"\nvram_guard = \"off\"\n",
        )
        .unwrap();
        let sock = dir.path().join("svc.sock");
        Env { dir, sock }
    }

    fn cmd(&self, exe: &str) -> Command {
        let mut c = Command::new(exe);
        c.env("QS_STATE_DIR", self.dir.path().join("state"))
            .env("QS_CONFIG_DIR", self.dir.path().join("config"))
            .env("QS_SERVICE_SOCKET", &self.sock)
            .env("DISPLAY", "")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE");
        c
    }

    fn service(&self) -> Proc {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.path().join("service.log")).unwrap();
        let p = Proc(self.cmd(env!("CARGO_BIN_EXE_qs-service")).stderr(log).spawn().unwrap());
        let t0 = Instant::now();
        while Client::connect_to(&self.sock).is_err() {
            assert!(t0.elapsed() < Duration::from_secs(5), "service never came up");
            sleep(Duration::from_millis(20));
        }
        p
    }

    fn call(&self, r: ServiceRequest) -> ServiceReply {
        Client::connect_to(&self.sock).unwrap().call(&r).unwrap()
    }

    fn sessions(&self) -> Vec<SessionInfo> {
        match self.call(ServiceRequest::List) {
            ServiceReply::Sessions { sessions } => sessions,
            r => panic!("{r:?}"),
        }
    }

    fn wait_state(&self, id: u64, want: SessionState) -> Duration {
        let t0 = Instant::now();
        loop {
            if let ServiceReply::Session { session } = self.call(ServiceRequest::Status { id })
                && session.state == want
            {
                return t0.elapsed();
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "session {id} never became {want}: {:?}", self.sessions());
            sleep(Duration::from_millis(2));
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("service.log")).unwrap_or_default()
    }
}

fn frozen(cg: &Path) -> Option<bool> {
    qs_platform_linux::kernel_frozen(cg)
}

#[test]
fn service_end_to_end() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("skipped: no systemd user session");
        return;
    }
    let env = Env::new();
    let svc = env.service();

    // A "Steam game" (app 480) started through the wrapper, ticking a file.
    let tick = env.dir.path().join("tick");
    let _game = Proc(
        env.cmd(env!("CARGO_BIN_EXE_qs-wrap"))
            .env("SteamAppId", "480")
            .args(["sh", "-c", &format!("n=0; while :; do n=$((n+1)); echo $n > {}; sleep 0.01; done", tick.display())])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let t0 = Instant::now();
    let s = loop {
        if let Some(s) = env.sessions().into_iter().find(|s| s.appid == Some(480)) {
            break s;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "the wrapped game never showed up");
        sleep(Duration::from_millis(50));
    };
    assert!(s.cgroup.to_string_lossy().contains("qs-steam-480-"), "{s:?}");
    assert_eq!(s.state, SessionState::Running);
    let id = s.id;

    // Suspend over the socket: accepted at once, verified by the kernel shortly after.
    let t0 = Instant::now();
    let r = env.call(ServiceRequest::Suspend { id });
    let accepted = t0.elapsed();
    assert!(matches!(r, ServiceReply::Accepted { .. }), "{r:?}");
    env.wait_state(id, SessionState::Suspended);
    let suspended = t0.elapsed();
    assert_eq!(frozen(&s.cgroup), Some(true));
    let n = std::fs::read_to_string(&tick).unwrap();
    sleep(Duration::from_millis(200));
    assert_eq!(std::fs::read_to_string(&tick).unwrap(), n, "the game kept running while suspended");

    // Resume.
    let t0 = Instant::now();
    env.call(ServiceRequest::Resume { id });
    env.wait_state(id, SessionState::Running);
    let resumed = t0.elapsed();
    assert_eq!(frozen(&s.cgroup), Some(false));
    eprintln!("accept {accepted:?}, suspend verified {suspended:?}, resume verified {resumed:?}");
    assert!(accepted < Duration::from_millis(50), "accepting took {accepted:?}");

    // Ten shortcut presses as fast as possible (no display: the only running game is the
    // target). Each one is a request; the result must settle and stay settled.
    let replies: Vec<ServiceReply> = (0..10).map(|_| env.call(ServiceRequest::Toggle)).collect();
    let busy = replies.iter().filter(|r| matches!(r, ServiceReply::Busy { .. })).count();
    sleep(Duration::from_millis(300));
    let settled = env.sessions().into_iter().find(|x| x.id == id).unwrap().state;
    sleep(Duration::from_millis(500));
    let later = env.sessions().into_iter().find(|x| x.id == id).unwrap().state;
    eprintln!("10 rapid toggles: {busy} dropped as busy, settled at {settled}");
    assert_eq!(settled, later, "state kept changing after the presses stopped (replayed presses)");
    assert!(!settled.busy());
    assert_eq!(frozen(&s.cgroup), Some(settled == SessionState::Suspended));

    // Eight presses at the same instant from eight clients: at most one transition runs at a
    // time; the rest are answered "busy" or "already" and dropped, and nothing replays later.
    let sock = env.sock.clone();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let sock = sock.clone();
            std::thread::spawn(move || Client::connect_to(&sock).unwrap().call(&ServiceRequest::Toggle).unwrap())
        })
        .collect();
    let burst: Vec<ServiceReply> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let dropped = burst.iter().filter(|r| matches!(r, ServiceReply::Busy { .. })).count();
    sleep(Duration::from_millis(300));
    let a = env.sessions().into_iter().find(|x| x.id == id).unwrap().state;
    sleep(Duration::from_millis(500));
    let b = env.sessions().into_iter().find(|x| x.id == id).unwrap().state;
    eprintln!("8 simultaneous toggles: {dropped} dropped as busy, settled at {a}");
    assert_eq!(a, b, "state changed after the burst ended");
    assert_eq!(frozen(&s.cgroup), Some(a == SessionState::Suspended));
    let settled = a;

    // Suspend, then restart the service keeping games frozen (SIGUSR1): it finds it suspended.
    if settled == SessionState::Running {
        env.call(ServiceRequest::Suspend { id });
        env.wait_state(id, SessionState::Suspended);
    }
    // SAFETY: plain syscall to our own child.
    unsafe { libc::kill(svc.0.id() as i32, libc::SIGUSR1) };
    drop(svc);
    assert_eq!(frozen(&s.cgroup), Some(true), "a restart must keep the game suspended");
    let svc = env.service();
    let again = env.sessions().into_iter().find(|x| x.cgroup == s.cgroup).expect("found again after restart");
    assert_eq!(again.state, SessionState::Suspended);
    assert_eq!(again.id, id, "same id after a restart");
    assert_eq!(again.title, s.title);

    // Stopping the service (SIGTERM) thaws everything, verified.
    // SAFETY: as above.
    unsafe { libc::kill(svc.0.id() as i32, libc::SIGTERM) };
    let t0 = Instant::now();
    while frozen(&s.cgroup) != Some(false) {
        assert!(t0.elapsed() < Duration::from_secs(5), "stopping the service left the game frozen");
        sleep(Duration::from_millis(20));
    }
    drop(svc);

    // Close on request, while suspended: the scope goes away and so does the session.
    let _svc = env.service();
    env.call(ServiceRequest::Suspend { id });
    env.wait_state(id, SessionState::Suspended);
    assert_eq!(env.call(ServiceRequest::Terminate { id }), ServiceReply::Ok);
    let t0 = Instant::now();
    while env.sessions().iter().any(|x| x.id == id) {
        assert!(t0.elapsed() < Duration::from_secs(5), "closed game still listed");
        sleep(Duration::from_millis(50));
    }
    let log = env.log();
    assert!(log.contains("accepted"), "{log}");
}
