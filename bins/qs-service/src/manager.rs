//! Sessions: one per QuickSwitch cgroup scope, each with its own state machine.
//!
//! Locking: `inner` guards only bookkeeping and is held for microseconds. Nothing slow happens
//! under it: no kernel waits, no subprocesses, no file reads of other processes. A transition is
//! *accepted* under the lock (the state machine hands out a ticket), *performed* on a worker
//! thread, and *recorded* under the lock again with that ticket. A result whose ticket is stale
//! (the game exited, or was recovered meanwhile) is ignored.
//!
//! The kernel's `cgroup.events` is the truth: discovery and every refresh read it.

use crate::log;
use qs_ipc::service::{MemoryInfo, ServiceReply, SessionInfo};
use qs_platform::state::{Decision, Finish, Machine, Op, Outcome, SessionState};
use qs_platform::{EvictOptions, FreezeJournal, FreezeTarget, Group, ProcKey, ProcessBackend};
use qs_platform_linux::{LinuxBackend, cgroup_procs, game_scopes, kernel_frozen, thaw_cgroup};
use qs_store::{Journal, MemoryMode, Settings, VramGuard};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// RAM use at which the Balanced preset starts moving suspended games to swap.
const RAM_HIGH_PCT: u32 = 85;
/// After a suspend, focus landing on the frozen game is not a request to resume it (gamescope
/// keeps showing it until Steam takes over).
const FOCUS_QUIET: Duration = Duration::from_millis(1500);
/// How long a resume waits for the game's window to be shown again before it calls it done.
const PRESENT_WAIT: Duration = Duration::from_millis(1500);
const EVICT_BUDGET: Duration = Duration::from_secs(20);

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What survives a service restart besides the kernel's own state: names and times.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Meta {
    id: u64,
    title: String,
    appid: Option<u32>,
    suspended_at_ms: Option<u64>,
    muted: bool,
    evicted: bool,
}

struct Sess {
    meta: Meta,
    cgroup: PathBuf,
    machine: Machine,
    last_error: Option<String>,
    /// Set to stop this session's eviction in progress.
    evict_cancel: Option<Arc<AtomicBool>>,
    /// Refreshed by the monitor thread (reading other processes is too slow for the lock).
    stats: Stats,
}

#[derive(Debug, Clone, Copy, Default)]
struct Stats {
    resident: u64,
    swapped: u64,
    vram: Option<u64>,
    processes: usize,
}

struct Inner {
    sessions: Vec<Sess>,
    next_id: u64,
    /// Focus-driven resume is ignored until then (just suspended).
    focus_quiet_until: Instant,
    memory: MemoryInfo,
}

pub struct Manager {
    inner: Mutex<Inner>,
    /// Signalled whenever a transition finishes (for callers that wait, like sleep).
    changed: Condvar,
    journal: Mutex<Journal>,
    pub settings: Settings,
    be: LinuxBackend,
    audio: crate::audio::AudioQueue,
    state_file: PathBuf,
}

impl Manager {
    pub fn new(settings: Settings) -> Result<Arc<Self>, String> {
        let dir = qs_store::default_state_dir();
        let journal = Journal::open_in(&dir.join("service")).map_err(|e| e.to_string())?;
        let m = Arc::new(Manager {
            inner: Mutex::new(Inner {
                sessions: Vec::new(),
                next_id: 1,
                focus_quiet_until: Instant::now(),
                memory: memory_info(),
            }),
            changed: Condvar::new(),
            journal: Mutex::new(journal),
            settings,
            be: LinuxBackend::new(),
            audio: crate::audio::AudioQueue::new(),
            state_file: dir.join("service").join("sessions.json"),
        });
        m.refresh();
        let n = m.inner.lock().unwrap().sessions.len();
        log!("found {n} session(s) at start; frozen ones stay suspended until resumed");
        Ok(m)
    }

    // ---- Discovery ----

    /// Finds new scopes and drops exited ones. Cheap enough to run every second.
    pub fn refresh(&self) {
        let scopes = game_scopes();
        let saved = self.load_meta();
        // Who is new: decided under the lock, looked up (file reads) without it.
        let known: Vec<PathBuf> = self.inner.lock().unwrap().sessions.iter().map(|s| s.cgroup.clone()).collect();
        let mut fresh = Vec::new();
        for cg in scopes.iter().filter(|c| !known.contains(c)) {
            let procs = cgroup_procs(cg);
            if procs.is_empty() {
                continue;
            }
            let unit = cg.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            let appid = appid_of(&unit).or_else(|| procs.iter().find_map(|p| qs_platform_linux::x11::steam_app_of(*p)));
            let title = saved
                .get(&unit)
                .map(|m| m.title.clone())
                .filter(|t| !t.is_empty())
                .or_else(|| appid.and_then(steam_title))
                .unwrap_or_else(|| comm(procs[0]));
            fresh.push((cg.clone(), unit, appid, title, kernel_frozen(cg), procs.len()));
        }
        // What the kernel says about the known ones, also read before taking the lock.
        let kernel: HashMap<PathBuf, (bool, Option<bool>)> = known
            .iter()
            .map(|cg| (cg.clone(), (scopes.contains(cg) && !cgroup_procs(cg).is_empty(), kernel_frozen(cg))))
            .collect();
        let mut inner = self.inner.lock().unwrap();
        let mut changed = false;
        // Gone: the scope disappeared, or nothing runs in it any more.
        let mut i = 0;
        while i < inner.sessions.len() {
            let s = &inner.sessions[i];
            let gone = kernel.get(&s.cgroup).is_some_and(|(alive, _)| !alive);
            if gone {
                let mut s = inner.sessions.remove(i);
                s.machine.exited();
                if let Some(c) = &s.evict_cancel {
                    c.store(true, Ordering::Relaxed);
                }
                log!("{} exited", s.meta.title);
                changed = true;
            } else {
                i += 1;
            }
        }
        for (cg, unit, appid, title, frozen, n) in fresh {
            let state = if frozen == Some(true) { SessionState::Suspended } else { SessionState::Running };
            let old = saved.get(&unit).cloned().unwrap_or_default();
            let id = if old.id != 0 && !inner.sessions.iter().any(|s| s.meta.id == old.id) { old.id } else { inner.next_id };
            inner.next_id = inner.next_id.max(id + 1);
            let meta = Meta {
                id,
                title,
                appid,
                suspended_at_ms: (state == SessionState::Suspended).then(|| old.suspended_at_ms.unwrap_or_else(now_ms)),
                muted: old.muted && state == SessionState::Suspended,
                evicted: old.evicted && state == SessionState::Suspended,
            };
            log!("session {id}: {} ({unit}, {n} processes, {state})", meta.title);
            inner.sessions.push(Sess {
                meta,
                cgroup: cg,
                machine: Machine::new(state),
                last_error: None,
                evict_cancel: None,
                stats: Stats { processes: n, ..Default::default() },
            });
            changed = true;
        }
        // The kernel decides, outside transitions (thawed by `qs recover`, frozen by hand).
        for s in inner.sessions.iter_mut() {
            let Some(&(_, frozen)) = kernel.get(&s.cgroup) else { continue };
            if s.machine.observe(frozen) {
                s.meta.suspended_at_ms = (s.machine.state() == SessionState::Suspended).then(now_ms);
                log!("{} is {} (as the kernel reports)", s.meta.title, s.machine.state());
                changed = true;
            }
        }
        if changed {
            self.save(&inner);
            self.changed.notify_all();
        }
    }

    // ---- Requests ----

    /// Accepts or refuses a suspend/resume, then performs it on a worker thread. Returns at
    /// once: one request is one operation, and a refused one is gone (never queued).
    pub fn request(self: &Arc<Self>, id: u64, op: Op, why: &'static str, received: Instant) -> ServiceReply {
        let accepted_at = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        let lock_wait = accepted_at.elapsed();
        let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == id) else {
            return ServiceReply::Error { message: format!("no session {id}") };
        };
        let ticket = match s.machine.request(op) {
            Decision::Start(t) => t,
            Decision::Already => return ServiceReply::Accepted { id, state: s.machine.state() },
            Decision::Busy => {
                log!("{op:?} {}: dropped, it is {} ({why})", s.meta.title, s.machine.state());
                return ServiceReply::Busy { id, state: s.machine.state() };
            }
            Decision::Invalid(st) => {
                return ServiceReply::Error { message: format!("{} can't be {op:?}d: it is {st}", s.meta.title) };
            }
        };
        if op == Op::Resume
            && let Some(c) = s.evict_cancel.take()
        {
            c.store(true, Ordering::Relaxed);
        }
        let job = Job {
            id,
            op,
            ticket,
            cgroup: s.cgroup.clone(),
            title: s.meta.title.clone(),
            muted: s.meta.muted,
            evicted: s.meta.evicted,
            appid: s.meta.appid,
            received,
        };
        let state = s.machine.state();
        drop(inner);
        log!(
            "{op:?} {} accepted ({why}): {} ms after the input, lock {} us",
            job.title,
            received.elapsed().as_millis(),
            lock_wait.as_micros()
        );
        let me = self.clone();
        std::thread::Builder::new()
            .name(format!("{op:?} {id}"))
            .spawn(move || me.perform(job))
            .expect("spawn transition thread");
        ServiceReply::Accepted { id, state }
    }

    /// Like [`Manager::request`], then waits (bounded) for the transition to finish.
    pub fn request_and_wait(self: &Arc<Self>, id: u64, op: Op, why: &'static str, timeout: Duration) -> SessionState {
        self.request(id, op, why, Instant::now());
        let deadline = Instant::now() + timeout;
        let mut inner = self.inner.lock().unwrap();
        loop {
            let st = inner.sessions.iter().find(|s| s.meta.id == id).map_or(SessionState::Exited, |s| s.machine.state());
            if !st.busy() {
                return st;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return st;
            }
            inner = self.changed.wait_timeout(inner, left).unwrap().0;
        }
    }

    fn perform(self: Arc<Self>, job: Job) {
        match job.op {
            Op::Suspend => self.suspend_now(job),
            Op::Resume => self.resume_now(job),
        }
    }

    fn suspend_now(self: Arc<Self>, job: Job) {
        let t0 = Instant::now();
        let group = Group { root: ProcKey { pid: 0, start_time: 0 }, members: vec![], cgroup: Some(job.cgroup.clone()) };
        let r = {
            let mut j = self.journal.lock().unwrap();
            self.be.freeze(&group, &mut *j)
        };
        let t_kernel = t0.elapsed();
        let outcome = match (&r, kernel_frozen(&job.cgroup)) {
            (Ok(_), Some(true)) => Outcome::Done,
            (Ok(_), _) => Outcome::Failed,
            (Err(_), Some(false)) => Outcome::RolledBack,
            (Err(_), _) => Outcome::Failed,
        };
        let pids = cgroup_procs(&job.cgroup);
        // Not muted: PipeWire plays silence for a frozen game by itself, and a mute sent after
        // the freeze only went through once the game was thawed (5 and 16 s on the test
        // machine), holding up every later audio change.
        let mute = false;
        let evict_now = outcome == Outcome::Done && self.settings.memory_mode == MemoryMode::Aggressive;
        {
            let mut inner = self.inner.lock().unwrap();
            if outcome == Outcome::Done {
                inner.focus_quiet_until = Instant::now() + FOCUS_QUIET;
            }
            if let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == job.id) {
                match s.machine.finish(job.ticket, outcome) {
                    Finish::Now(st) => {
                        s.last_error = r.as_ref().err().map(|e| e.to_string());
                        if st == SessionState::Suspended {
                            s.meta.suspended_at_ms = Some(now_ms());
                            s.meta.muted = mute;
                        }
                    }
                    Finish::Stale => log!("suspend {}: result ignored, the session changed meanwhile", job.title),
                }
            }
            self.save(&inner);
        }
        self.changed.notify_all();
        log!(
            "suspend {}: {outcome:?}, kernel {} ms, {} ms after the input{}",
            job.title,
            t_kernel.as_millis(),
            job.received.elapsed().as_millis(),
            r.err().map(|e| format!(" ({e})")).unwrap_or_default()
        );
        if outcome != Outcome::Done {
            return;
        }
        if mute {
            self.audio.set(pids.clone(), true, &job.title);
        }
        // The state is recorded; what's left is presentation. The picture first (it is of
        // the screen under gamescope), then Steam in front.
        if self.settings.previews {
            crate::preview::save(job.id, &pids);
        }
        // Steam may already be in front: it is what suspended the game (freeze_with_steam).
        if self.settings.return_to_steam && !job.appid.is_some_and(crate::steam::ui_in_front) {
            crate::steam::show_steam();
        }
        if evict_now {
            self.clone().evict(job.id, true);
        }
    }

    fn resume_now(self: Arc<Self>, job: Job) {
        let t0 = Instant::now();
        let target = FreezeTarget::Cgroup { path: job.cgroup.clone() };
        let r = self.be.thaw_target(&target);
        let t_kernel = t0.elapsed();
        let outcome = match (&r, kernel_frozen(&job.cgroup)) {
            (Ok(_), Some(false)) => Outcome::Done,
            (Ok(false), None) => Outcome::Done, // the game is gone; the next refresh drops it
            (Ok(_), _) => Outcome::Failed,
            (Err(_), Some(true)) => Outcome::RolledBack,
            (Err(_), _) => Outcome::Failed,
        };
        if outcome == Outcome::Done {
            // Only a confirmed thaw clears the journal.
            let mut j = self.journal.lock().unwrap();
            for _ in 0..j.count_for(&target).unwrap_or(0) {
                let _ = j.thawed(&target);
            }
            let _ = j.compact_if_idle();
        }
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == job.id) {
                match s.machine.finish(job.ticket, outcome) {
                    Finish::Now(SessionState::Running) => {
                        s.meta.suspended_at_ms = None;
                        s.meta.muted = false;
                        s.meta.evicted = false;
                        s.last_error = None;
                    }
                    Finish::Now(_) => s.last_error = r.as_ref().err().map(|e| e.to_string()),
                    Finish::Stale => log!("resume {}: result ignored, the session changed meanwhile", job.title),
                }
            }
            self.save(&inner);
        }
        self.changed.notify_all();
        let pids = cgroup_procs(&job.cgroup);
        if outcome == Outcome::Done {
            if job.muted {
                self.audio.set(pids.clone(), false, &job.title);
            }
            if job.evicted {
                let group = Group { root: ProcKey { pid: 0, start_time: 0 }, members: vec![], cgroup: Some(job.cgroup.clone()) };
                let title = job.title.clone();
                std::thread::spawn(move || {
                    if let Ok(p) = LinuxBackend::new().prefetch(&group) {
                        log!("prefetch {title}: {} MiB in {} ms", p.bytes_requested >> 20, p.elapsed.as_millis());
                    }
                });
            }
        }
        // Back in front, and wait (bounded) until the display really shows it.
        let shown = outcome == Outcome::Done && crate::focus::bring_forward(&pids, job.appid, PRESENT_WAIT);
        log!(
            "resume {}: {outcome:?}, kernel {} ms, {}, {} ms after the input{}",
            job.title,
            t_kernel.as_millis(),
            if shown { "window in front" } else { "window not confirmed in front (Steam may show it)" },
            job.received.elapsed().as_millis(),
            r.err().map(|e| format!(" ({e})")).unwrap_or_default()
        );
    }

    /// The controller shortcut: suspend the game in front; or, with no running game in front,
    /// resume the frozen game in front or the most recently suspended one.
    pub fn toggle(self: &Arc<Self>, received: Instant) -> ServiceReply {
        let front = crate::focus::front_pid();
        let front_scope = front.and_then(qs_platform_linux::game_scope_of);
        let mut target = {
            let inner = self.inner.lock().unwrap();
            let in_front = front_scope.as_ref().and_then(|cg| inner.sessions.iter().find(|s| &s.cgroup == cg));
            let running: Vec<&Sess> = inner.sessions.iter().filter(|s| s.machine.state() == SessionState::Running).collect();
            match in_front {
                Some(s) if s.machine.state() == SessionState::Running => Some((s.meta.id, Op::Suspend)),
                Some(s) if s.machine.state() == SessionState::Suspended => Some((s.meta.id, Op::Resume)),
                Some(s) => return ServiceReply::Busy { id: s.meta.id, state: s.machine.state() },
                None => {
                    // A press while a game is mid-way through a transition is that game's
                    // business: answered busy and dropped.
                    if let Some(s) = inner.sessions.iter().find(|s| s.machine.state().busy()) {
                        return ServiceReply::Busy { id: s.meta.id, state: s.machine.state() };
                    }
                    // Without a display (or with Steam in front): the only running game, else
                    // the most recently suspended one.
                    if front.is_none() && running.len() == 1 {
                        Some((running[0].meta.id, Op::Suspend))
                    } else {
                        inner
                            .sessions
                            .iter()
                            .filter(|s| s.machine.state() == SessionState::Suspended)
                            .max_by_key(|s| s.meta.suspended_at_ms)
                            .map(|s| (s.meta.id, Op::Resume))
                    }
                }
            }
        };
        // A Steam game started without the wrapper: take it in now (best effort).
        if target.is_none()
            && self.settings.adopt_unwrapped
            && let Some(pid) = front
            && let Some(cg) = crate::steam::adopt_game(&self.be, pid)
        {
            self.refresh();
            let inner = self.inner.lock().unwrap();
            target = inner.sessions.iter().find(|s| s.cgroup == cg).map(|s| (s.meta.id, Op::Suspend));
        }
        match target {
            Some((id, op)) => self.request(id, op, "shortcut", received),
            None => ServiceReply::Error { message: "no game to suspend or resume".into() },
        }
    }

    /// The window in front changed to `pid`'s. A suspended game coming to the front (Steam's
    /// "Resume" in Big Picture) is resumed.
    pub fn focus_changed(self: &Arc<Self>, pid: u32) {
        if !self.settings.resume_on_focus {
            return;
        }
        let Some(cg) = qs_platform_linux::game_scope_of(pid) else { return };
        let suspended_appid = {
            let inner = self.inner.lock().unwrap();
            let s = inner.sessions.iter().find(|s| s.cgroup == cg && s.machine.state() == SessionState::Suspended);
            match s {
                None => return,
                Some(s) => s.meta.appid,
            }
        };
        if crate::focus::in_gamescope() && self.settings.freeze_with_steam {
            return; // steam_choice() follows Steam there
        }
        if crate::focus::in_gamescope() {
            // gamescope shows the game whenever nothing else is on offer (Big Picture being
            // rebuilt, Steam's menu closing): only Steam choosing it is "brought back". Steam
            // lists what it wants shown first in GAMESCOPECTRL_BASELAYER_APPID.
            if let Some(app) = suspended_appid
                && !crate::steam::steam_prefers(app)
            {
                log!("a suspended game is shown, but not by Steam's choice; left suspended");
                return;
            }
            // Couch mode hidden behind the desktop: nobody is looking at it.
            if crate::couch::hidden() {
                log!("a suspended game came to the front while couch mode is hidden; left suspended");
                return;
            }
        }
        let id = {
            let inner = self.inner.lock().unwrap();
            if Instant::now() < inner.focus_quiet_until {
                log!("a suspended game came to the front right after suspending; left suspended");
                return;
            }
            inner.sessions.iter().find(|s| s.cgroup == cg && s.machine.state() == SessionState::Suspended).map(|s| s.meta.id)
        };
        if let Some(id) = id {
            self.request(id, Op::Resume, "brought to the front", Instant::now());
        }
    }

    /// Suspending follows Steam's choice of what is in front (gamescope, `freeze_with_steam`).
    pub fn follows_steam(&self) -> bool {
        self.settings.freeze_with_steam && crate::focus::in_gamescope()
    }

    /// gamescope, `freeze_with_steam`: Steam chose between its interface and a game. `game`:
    /// the game is wanted in front again (Resume); else Steam's interface is (Guide, Home).
    pub fn steam_choice(self: &Arc<Self>, appid: u32, game: bool) {
        let target = self
            .list()
            .into_iter()
            .find(|s| s.appid == Some(appid) && s.state == if game { SessionState::Suspended } else { SessionState::Running });
        let Some(s) = target else { return };
        if game {
            if crate::couch::hidden() {
                // Steam rebuilding Big Picture behind the desktop picks the game on its own.
                log!("Steam shows {} while couch mode is hidden; left suspended", s.title);
                return;
            }
            self.request(s.id, Op::Resume, "Steam shows it again", Instant::now());
        } else {
            self.request(s.id, Op::Suspend, "Steam in front of it", Instant::now());
        }
    }

    /// Ends a session: every process in its cgroup, frozen or not (`cgroup.kill`).
    pub fn terminate(&self, id: u64) -> ServiceReply {
        let (cg, title) = {
            let mut inner = self.inner.lock().unwrap();
            let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == id) else {
                return ServiceReply::Error { message: format!("no session {id}") };
            };
            if let Some(c) = s.evict_cancel.take() {
                c.store(true, Ordering::Relaxed);
            }
            (s.cgroup.clone(), s.meta.title.clone())
        };
        let killed = std::fs::write(cg.join("cgroup.kill"), "1").is_ok() || {
            // Kernels before 5.14: SIGKILL works on frozen processes too.
            for pid in cgroup_procs(&cg) {
                // SAFETY: plain syscall.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
            true
        };
        let target = FreezeTarget::Cgroup { path: cg };
        let mut j = self.journal.lock().unwrap();
        for _ in 0..j.count_for(&target).unwrap_or(0) {
            let _ = j.thawed(&target);
        }
        let _ = j.compact_if_idle();
        drop(j);
        log!("closed {title} (asked for)");
        if killed { ServiceReply::Ok } else { ServiceReply::Error { message: "couldn't end it".into() } }
    }

    /// Thaws every frozen session and every frozen QuickSwitch scope, verified.
    pub fn recover(&self) -> ServiceReply {
        let mut thawed = 0;
        let mut failed = Vec::new();
        for cg in game_scopes() {
            if kernel_frozen(&cg) == Some(true) {
                match thaw_cgroup(&cg) {
                    Ok(_) => thawed += 1,
                    Err(e) => failed.push(format!("{}: {e}", cg.display())),
                }
            }
        }
        if failed.is_empty() {
            let mut j = self.journal.lock().unwrap();
            if let Ok(out) = j.outstanding() {
                for o in out {
                    if thaw_target_ok(&self.be, &o.target) {
                        for _ in 0..o.count {
                            let _ = j.thawed(&o.target);
                        }
                    }
                }
            }
            let _ = j.compact_if_idle();
        }
        // Unmute whatever was muted.
        let muted: Vec<(Vec<u32>, String)> = {
            let mut inner = self.inner.lock().unwrap();
            inner
                .sessions
                .iter_mut()
                .filter(|s| s.meta.muted)
                .map(|s| {
                    s.meta.muted = false;
                    (cgroup_procs(&s.cgroup), s.meta.title.clone())
                })
                .collect()
        };
        for (pids, title) in muted {
            self.audio.set(pids, false, &title);
        }
        self.refresh();
        log!("recover: thawed {thawed}, failed {}", failed.len());
        ServiceReply::Recovered { thawed, failed }
    }

    // ---- Memory ----

    /// Moves a suspended game's own memory to swap in small, cancellable steps (off every lock).
    fn evict(self: Arc<Self>, id: u64, aggressive: bool) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (cg, title) = {
            let mut inner = self.inner.lock().unwrap();
            let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == id) else { return };
            if s.machine.state() != SessionState::Suspended || s.evict_cancel.is_some() {
                return;
            }
            s.evict_cancel = Some(cancel.clone());
            (s.cgroup.clone(), s.meta.title.clone())
        };
        std::thread::spawn(move || {
            let group = Group { root: ProcKey { pid: 0, start_time: 0 }, members: vec![], cgroup: Some(cg) };
            let opts = EvictOptions { cancel: Some(&cancel), budget: EVICT_BUDGET, max_bytes: None, per_process: aggressive };
            let r = self.be.evict_with(&group, &opts);
            let mut inner = self.inner.lock().unwrap();
            if let Some(s) = inner.sessions.iter_mut().find(|s| s.meta.id == id) {
                if s.evict_cancel.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
                    s.evict_cancel = None;
                }
                if let Ok(r) = &r
                    && s.machine.state() == SessionState::Suspended
                {
                    s.meta.evicted = r.mostly_evicted();
                }
            }
            match r {
                Ok(r) => log!(
                    "{title}: {} of {} MiB left RAM in {} ms{}",
                    r.moved() >> 20,
                    r.before.resident >> 20,
                    r.elapsed.as_millis(),
                    r.note.map(|n| format!(" ({n})")).unwrap_or_default()
                ),
                Err(e) => log!("{title}: memory stayed in RAM: {e}"),
            }
        });
    }

    /// Every few seconds: memory numbers, and the Balanced/Aggressive pressure policy. All the
    /// reading happens without the lock.
    pub fn monitor(self: &Arc<Self>) {
        let mem = memory_info();
        let sessions: Vec<(u64, PathBuf)> =
            self.inner.lock().unwrap().sessions.iter().map(|s| (s.meta.id, s.cgroup.clone())).collect();
        let mut stats = HashMap::new();
        for (id, cg) in &sessions {
            let pids = cgroup_procs(cg);
            let mut st = Stats { processes: pids.len(), ..Default::default() };
            for p in &pids {
                st.resident += status_kib(*p, "VmRSS:");
                st.swapped += status_kib(*p, "VmSwap:");
            }
            st.vram = qs_platform_linux::gpu::used_by(&pids);
            stats.insert(*id, st);
        }
        let pick = {
            let mut inner = self.inner.lock().unwrap();
            inner.memory = mem;
            for s in inner.sessions.iter_mut() {
                if let Some(st) = stats.get(&s.meta.id) {
                    s.stats = *st;
                }
            }
            let load = 100 - (mem.ram_available * 100).checked_div(mem.ram_total).unwrap_or(100) as u32;
            let pressure = load >= RAM_HIGH_PCT && self.settings.memory_mode != MemoryMode::Disabled;
            pressure
                .then(|| {
                    inner
                        .sessions
                        .iter()
                        .filter(|s| s.machine.state() == SessionState::Suspended && !s.meta.evicted && s.evict_cancel.is_none())
                        .min_by_key(|s| s.meta.suspended_at_ms)
                        .map(|s| s.meta.id)
                })
                .flatten()
        };
        if let Some(id) = pick {
            log!("RAM is {}% used: moving the oldest suspended game to swap", RAM_HIGH_PCT);
            self.clone().evict(id, self.settings.memory_mode == MemoryMode::Aggressive);
        }
    }

    /// Before a game starts (asked by the launch wrapper): is video memory a problem?
    pub fn pre_launch(&self, appid: Option<u32>) -> ServiceReply {
        let guard = self.settings.vram_guard;
        let inner = self.inner.lock().unwrap();
        let others: Vec<&Sess> = inner
            .sessions
            .iter()
            .filter(|s| s.machine.state() != SessionState::Exited && (appid.is_none() || s.meta.appid != appid))
            .filter(|s| s.machine.state() != SessionState::Running || guard == VramGuard::SingleSession)
            .collect();
        let Some(big) = others.iter().max_by_key(|s| s.stats.vram.unwrap_or(0)) else {
            return ServiceReply::Launch { warning: None, block: false, offer_close: None };
        };
        let held: u64 = others.iter().filter_map(|s| s.stats.vram).sum();
        let free = inner.memory.vram_total.zip(inner.memory.vram_used).map(|(t, u)| t.saturating_sub(u));
        let reserve = self.settings.vram_reserve_mib << 20;
        match guard {
            VramGuard::Off => ServiceReply::Launch { warning: None, block: false, offer_close: None },
            VramGuard::SingleSession => ServiceReply::Launch {
                warning: Some(format!("One game at a time is on: {} is still open.", big.meta.title)),
                block: true,
                offer_close: Some(big.meta.id),
            },
            VramGuard::Warn if free.is_some_and(|f| f < reserve) => ServiceReply::Launch {
                warning: Some(format!(
                    "Only {} MiB of video memory is free; {} (suspended) holds {} MiB. Starting another game may crash it or run slowly.",
                    free.unwrap_or(0) >> 20,
                    big.meta.title,
                    held >> 20
                )),
                block: false,
                offer_close: Some(big.meta.id),
            },
            VramGuard::Warn => ServiceReply::Launch { warning: None, block: false, offer_close: None },
        }
    }

    // ---- Views ----

    pub fn list(&self) -> Vec<SessionInfo> {
        self.inner.lock().unwrap().sessions.iter().map(info).collect()
    }

    pub fn status(&self, id: u64) -> ServiceReply {
        match self.inner.lock().unwrap().sessions.iter().find(|s| s.meta.id == id) {
            Some(s) => ServiceReply::Session { session: info(s) },
            None => ServiceReply::Error { message: format!("no session {id}") },
        }
    }

    pub fn memory(&self) -> ServiceReply {
        let inner = self.inner.lock().unwrap();
        ServiceReply::Memory { memory: inner.memory, sessions: inner.sessions.iter().map(info).collect() }
    }

    /// Sessions running now (for sleep), and the ones sleep froze.
    pub fn ids_in(&self, state: SessionState) -> Vec<u64> {
        self.inner.lock().unwrap().sessions.iter().filter(|s| s.machine.state() == state).map(|s| s.meta.id).collect()
    }

    // ---- Persistence ----

    fn load_meta(&self) -> HashMap<String, Meta> {
        std::fs::read(&self.state_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, inner: &Inner) {
        let map: HashMap<String, Meta> = inner
            .sessions
            .iter()
            .filter_map(|s| Some((s.cgroup.file_name()?.to_str()?.to_string(), s.meta.clone())))
            .collect();
        if let Ok(data) = serde_json::to_vec_pretty(&map) {
            let tmp = self.state_file.with_extension("tmp");
            if std::fs::write(&tmp, data).is_ok() {
                let _ = std::fs::rename(&tmp, &self.state_file);
            }
        }
    }
}

struct Job {
    id: u64,
    op: Op,
    ticket: qs_platform::state::Ticket,
    cgroup: PathBuf,
    title: String,
    muted: bool,
    evicted: bool,
    appid: Option<u32>,
    received: Instant,
}

fn info(s: &Sess) -> SessionInfo {
    SessionInfo {
        id: s.meta.id,
        title: s.meta.title.clone(),
        appid: s.meta.appid,
        state: s.machine.state(),
        cgroup: s.cgroup.clone(),
        suspended_at_ms: s.meta.suspended_at_ms,
        resident: s.stats.resident,
        swapped: s.stats.swapped,
        vram: s.stats.vram,
        processes: s.stats.processes,
        last_error: s.last_error.clone(),
    }
}

fn thaw_target_ok(be: &LinuxBackend, t: &FreezeTarget) -> bool {
    be.thaw_target(t).is_ok()
}

/// `qs-steam-<appid>-<n>.scope` (the launch wrapper's) or `app-steam-app<appid>-<n>.scope`
/// (the Steam client's) → the app id.
pub fn appid_of(unit: &str) -> Option<u32> {
    qs_platform_linux::steam_scope_appid(unit).or_else(|| unit.strip_prefix("qs-steam-")?.split('-').next()?.parse().ok())
}

/// A game's name from its Steam manifest.
fn steam_title(appid: u32) -> Option<String> {
    let steam = qs_library::steam::steam_dir()?;
    for lib in qs_library::steam::library_dirs(&steam) {
        let path = lib.join("steamapps").join(format!("appmanifest_{appid}.acf"));
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Some(g) = qs_library::steam::read_manifest(&steam, &lib, &text)
        {
            return Some(g.title);
        }
    }
    None
}

fn comm(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_else(|_| format!("pid {pid}"))
}

fn status_kib(pid: u32, field: &str) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with(field))?.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map_or(0, |k| k * 1024)
}

pub fn memory_info() -> MemoryInfo {
    let t = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> u64 {
        t.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .map_or(0, |kib| kib * 1024)
    };
    let gpu = qs_platform_linux::gpu::memory();
    MemoryInfo {
        ram_total: get("MemTotal"),
        ram_available: get("MemAvailable"),
        swap_total: get("SwapTotal"),
        swap_free: get("SwapFree"),
        vram_total: gpu.map(|g| g.total),
        vram_used: gpu.map(|g| g.used),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wrapper_scope_names_carry_the_app_id() {
        assert_eq!(super::appid_of("qs-steam-1174180-4242.scope"), Some(1174180));
        assert_eq!(super::appid_of("qs-4242-99.scope"), None);
        assert_eq!(super::appid_of("app-steam-app1091500-73598.scope"), Some(1091500));
        assert_eq!(super::appid_of("app-steam-app0-1.scope"), None);
    }
}
