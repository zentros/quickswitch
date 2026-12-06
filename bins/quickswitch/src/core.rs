//! Session logic: freeze the foreground game, resume it, and answer the launcher stub.
//!
//! All state lives in one `Core` behind a mutex. Operations are short (well under a second) and
//! run on worker threads; the window only ever `try_lock`s it, so the UI never stalls.

use qs_ipc::{Conn, Reply};
use qs_platform::{FreezeJournal, Group, ProcInfo, ProcKey, ProcessBackend, human_bytes};
use qs_platform_windows::WindowsBackend;
use qs_platform_windows::desktop::{self, Job, WindowId};
use qs_store::{Journal, SessionRecord, SessionStore, Settings};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HIDE_TIMEOUT: Duration = Duration::from_millis(500);

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Case- and slash-insensitive executable path for matching relaunches to sessions.
pub fn exe_id(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
}

pub struct Session {
    pub rec: SessionRecord,
    /// Tracks every process the game starts (only for games started through qs-launch).
    job: Option<Job>,
    /// Open connections from qs-launch stubs waiting on this game.
    stubs: Vec<Conn<File>>,
}

impl Session {
    pub fn frozen(&self) -> bool {
        self.rec.frozen_at_ms.is_some()
    }
}

/// What the window shows for one game.
#[derive(Clone, Debug)]
pub struct SessionView {
    pub id: u64,
    pub title: String,
    pub exe: PathBuf,
    pub frozen_at_ms: Option<u64>,
    pub evicted: bool,
    pub bytes_evicted: u64,
}

pub struct Core {
    be: WindowsBackend,
    journal: Journal,
    store: SessionStore,
    pub settings: Settings,
    pub sessions: Vec<Session>,
    next_id: u64,
    /// Last thing that happened, shown at the bottom of the window.
    pub status: String,
}

type Res<T> = Result<T, String>;

fn s<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Core {
    pub fn new() -> Res<Self> {
        let mut core = Core {
            be: WindowsBackend::new(),
            journal: Journal::open_default().map_err(s)?,
            store: SessionStore::open_default(),
            settings: Settings::load(),
            sessions: Vec::new(),
            next_id: 1,
            status: String::new(),
        };
        core.reconcile();
        Ok(core)
    }

    /// Restores sessions from the last run and thaws anything frozen that no session owns.
    fn reconcile(&mut self) {
        for rec in self.store.load() {
            let alive = self.be.alive(rec.root) || rec.members.iter().any(|m| self.be.alive(*m));
            if alive {
                self.next_id = self.next_id.max(rec.id + 1);
                self.sessions.push(Session { rec, job: None, stubs: Vec::new() });
            }
        }
        let owned: Vec<ProcKey> =
            self.sessions.iter().filter(|s| s.frozen()).flat_map(|s| s.rec.members.clone()).collect();
        if let Ok(outstanding) = self.journal.outstanding() {
            for o in outstanding {
                let mine = matches!(&o.target, qs_platform::FreezeTarget::Process { key, .. } if owned.contains(key));
                if !mine {
                    for _ in 0..o.count {
                        let _ = self.be.thaw_target(&o.target);
                        let _ = self.journal.thawed(&o.target);
                    }
                }
            }
        }
        let _ = self.journal.compact_if_idle();
        self.save();
    }

    /// Records a user-visible event: shown in the window and appended to `activity.log`.
    pub fn note(&mut self, msg: impl Into<String>) {
        use std::io::Write;
        let msg = msg.into();
        let path = qs_store::default_state_dir().join("activity.log");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "[{}] {msg}", now_ms());
        }
        self.status = msg;
    }

    fn save(&mut self) {
        let recs: Vec<SessionRecord> = self.sessions.iter().map(|s| s.rec.clone()).collect();
        if let Err(e) = self.store.save(&recs) {
            self.note(format!("Couldn't save session list: {e}"));
        }
    }

    pub fn views(&self) -> Vec<SessionView> {
        self.sessions
            .iter()
            .map(|s| SessionView {
                id: s.rec.id,
                title: s.rec.title.clone(),
                exe: s.rec.exe.clone(),
                frozen_at_ms: s.rec.frozen_at_ms,
                evicted: s.rec.evicted,
                bytes_evicted: s.rec.bytes_evicted,
            })
            .collect()
    }

    fn index_of(&self, id: u64) -> Res<usize> {
        self.sessions.iter().position(|s| s.rec.id == id).ok_or_else(|| "That game is no longer tracked".to_string())
    }

    /// The session a live process belongs to, if any.
    fn session_for(&self, pid: u32) -> Option<usize> {
        let key = self.be.key_of(pid).ok()?;
        self.sessions.iter().position(|s| {
            s.rec.root == key || s.rec.members.contains(&key) || s.job.as_ref().is_some_and(|j| j.pids().contains(&pid))
        })
    }

    fn group_of(&self, idx: usize) -> Group {
        let rec = &self.sessions[idx].rec;
        let members = rec.members.iter().map(|&key| ProcInfo { key, ppid: 0, name: rec.title.clone() }).collect();
        Group { root: rec.root, members, cgroup: None }
    }

    /// Freezes the game that owns the foreground window. Errors are user-facing sentences.
    pub fn freeze_foreground(&mut self, pid: u32, window: WindowId, title: String) -> Res<String> {
        let existing = self.session_for(pid);
        if let Some(i) = existing
            && self.sessions[i].frozen()
        {
            return Err(format!("{} is already frozen", self.sessions[i].rec.title));
        }

        // Root: the session's original process if it still runs (a launcher may have exited).
        let fg_key = self.be.key_of(pid).map_err(s)?;
        let (root, extra) = match existing {
            Some(i) => {
                let sess = &self.sessions[i];
                let mut extra: Vec<u32> = sess.job.as_ref().map(Job::pids).unwrap_or_default();
                extra.push(pid);
                let root = if self.be.alive(sess.rec.root) { sess.rec.root } else { fg_key };
                (root, extra)
            }
            None => (fg_key, vec![]),
        };
        let group = self.be.group_with(root, &extra).map_err(|e| match e {
            qs_platform::Error::Protected { name, .. } => format!("{name} isn't a game, so it wasn't frozen"),
            other => other.to_string(),
        })?;
        let pids: Vec<u32> = group.members.iter().map(|m| m.key.pid).collect();

        let windows =
            if self.settings.hide_frozen_windows { desktop::hide_windows(&pids, HIDE_TIMEOUT) } else { vec![] };
        let report = match self.be.freeze(&group, &mut self.journal) {
            Ok(r) => r,
            Err(e) => {
                desktop::show_windows(&windows);
                return Err(format!("Couldn't freeze: {e}"));
            }
        };
        let frozen_keys: Vec<ProcKey> = report
            .frozen
            .iter()
            .filter_map(|t| match t {
                qs_platform::FreezeTarget::Process { key, .. } => Some(*key),
                _ => None,
            })
            .collect();

        let idx = match existing {
            Some(i) => i,
            None => {
                let exe = desktop::exe_path(root.pid).unwrap_or_default();
                let id = self.next_id;
                self.next_id += 1;
                self.sessions.push(Session {
                    rec: SessionRecord {
                        id,
                        title: String::new(),
                        exe,
                        root,
                        members: vec![],
                        windows: vec![],
                        frozen_at_ms: None,
                        evicted: false,
                        bytes_evicted: 0,
                    },
                    job: None,
                    stubs: Vec::new(),
                });
                self.sessions.len() - 1
            }
        };
        let sess = &mut self.sessions[idx];
        let fallback = sess.rec.exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        sess.rec.title = if title.trim().is_empty() { fallback } else { title };
        sess.rec.root = root;
        sess.rec.members = frozen_keys;
        sess.rec.windows = if windows.is_empty() { vec![window] } else { windows };
        sess.rec.frozen_at_ms = Some(now_ms());
        // Launchers waiting on the game (Steam) now see it as closed.
        for mut stub in sess.stubs.drain(..) {
            let _ = stub.send(&Reply::Detach);
        }

        let mut msg = format!("Froze {} in {} ms", sess.rec.title, report.elapsed.as_millis());
        if self.settings.evict_on_freeze {
            match self.be.evict(&group) {
                Ok(ev) => {
                    let moved = ev.before.resident.saturating_sub(ev.after.resident);
                    let sess = &mut self.sessions[idx];
                    sess.rec.evicted = true;
                    sess.rec.bytes_evicted = moved;
                    msg.push_str(&format!(", moved {} to disk", human_bytes(moved)));
                }
                Err(e) => msg.push_str(&format!(" (memory stayed in RAM: {e})")),
            }
        }
        self.note(msg.clone());
        self.save();
        Ok(msg)
    }

    /// Thaws a session and brings its window back. Returns a live PID of the game.
    pub fn resume(&mut self, id: u64) -> Res<u32> {
        let idx = self.index_of(id)?;
        let group = self.group_of(idx);
        if self.sessions[idx].frozen() {
            if self.sessions[idx].rec.evicted {
                let _ = self.be.prefetch(&group);
            }
            for t in self.be.group_targets(&group) {
                let owed = self.journal.count_for(&t).map_err(s)?;
                for _ in 0..owed.max(1) {
                    self.be.thaw_target(&t).map_err(|e| format!("Couldn't resume: {e}"))?;
                }
                for _ in 0..owed {
                    self.journal.thawed(&t).map_err(s)?;
                }
            }
            let _ = self.journal.compact_if_idle();
        }
        let sess = &mut self.sessions[idx];
        let windows = std::mem::take(&mut sess.rec.windows);
        desktop::show_windows(&windows);
        let pids: Vec<u32> = sess.rec.members.iter().map(|m| m.pid).collect();
        let target = windows.first().copied().or_else(|| desktop::visible_windows(&pids).first().copied());
        if let Some(w) = target {
            std::thread::sleep(Duration::from_millis(50)); // let the async show land first
            desktop::focus(w);
        }
        sess.rec.frozen_at_ms = None;
        sess.rec.evicted = false;
        sess.rec.bytes_evicted = 0;
        let title = sess.rec.title.clone();
        let pid = sess.rec.members.iter().find(|m| self.be.alive(**m)).map(|m| m.pid).unwrap_or(sess.rec.root.pid);
        self.note(format!("Resumed {title}"));
        self.save();
        Ok(pid)
    }

    pub fn resume_all(&mut self) {
        let ids: Vec<u64> = self.sessions.iter().filter(|s| s.frozen()).map(|s| s.rec.id).collect();
        for id in ids {
            let _ = self.resume(id);
        }
    }

    /// Ends a game for good (the user confirmed). Unsaved progress is lost.
    pub fn quit_game(&mut self, id: u64) -> Res<()> {
        let idx = self.index_of(id)?;
        let group = self.group_of(idx);
        for m in &group.members {
            let _ = desktop::terminate(m.key);
        }
        for t in self.be.group_targets(&group) {
            for _ in 0..self.journal.count_for(&t).unwrap_or(0) {
                let _ = self.journal.thawed(&t);
            }
        }
        let _ = self.journal.compact_if_idle();
        let sess = self.sessions.remove(idx);
        self.note(format!("Closed {}", sess.rec.title));
        self.save();
        Ok(())
    }

    /// qs-launch asks to start `exe`: resume it if we have it, otherwise tell the stub to start it.
    pub fn launch(&mut self, exe: &Path, stub: Conn<File>) -> Option<Conn<File>> {
        let want = exe_id(exe);
        let found = self.sessions.iter().position(|s| exe_id(&s.rec.exe) == want);
        let Some(idx) = found else {
            let mut stub = stub;
            let _ = stub.send(&Reply::Spawn);
            return Some(stub); // the stub will send Register on this connection
        };
        let id = self.sessions[idx].rec.id;
        let mut stub = stub;
        match self.resume(id) {
            Ok(pid) => {
                if stub.send(&Reply::Resumed { pid }).is_ok() {
                    self.sessions[idx].stubs.push(stub);
                }
            }
            Err(e) => {
                let _ = stub.send(&Reply::Error { message: e });
            }
        }
        None
    }

    /// The stub started `exe` suspended as `pid`: track it in a Job so every child is ours.
    pub fn register(&mut self, pid: u32, exe: PathBuf, mut stub: Conn<File>) {
        let job = Job::new().ok();
        if let Some(j) = &job
            && let Err(e) = j.assign(pid)
        {
            self.note(format!("Tracking only the main process of {}: {e}", exe.display()));
        }
        let Ok(root) = self.be.key_of(pid) else {
            let _ = stub.send(&Reply::Error { message: "game exited before it started".into() });
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        let title = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = stub.send(&Reply::Ok);
        self.sessions.push(Session {
            rec: SessionRecord {
                id,
                title,
                exe,
                root,
                members: vec![root],
                windows: vec![],
                frozen_at_ms: None,
                evicted: false,
                bytes_evicted: 0,
            },
            job,
            stubs: vec![stub],
        });
        self.save();
    }

    /// Drops sessions whose game has exited.
    pub fn prune(&mut self) -> bool {
        let before = self.sessions.len();
        let be = &self.be;
        self.sessions.retain(|s| {
            be.alive(s.rec.root)
                || s.rec.members.iter().any(|m| be.alive(*m))
                || s.job.as_ref().is_some_and(|j| !j.pids().is_empty())
        });
        let changed = self.sessions.len() != before;
        if changed {
            self.save();
        }
        changed
    }
}
