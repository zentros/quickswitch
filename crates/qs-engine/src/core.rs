//! Session logic: freeze games, resume them, manage memory, and answer the launcher stub.
//!
//! All state lives in one `Core` behind a mutex. Operations are short (well under a second) and
//! run on worker threads; the window only ever `try_lock`s it, so the UI never stalls.

use crate::os::desktop::{self, Job, WindowId};
use crate::os::system::{self, MemoryStatus, Shot};
use crate::os::{Backend, audio};
use crate::{cover, notify, shots};
use qs_ipc::pipe::Stream;
use qs_ipc::{Conn, Reply, RoomOffer};
use qs_platform::{EvictReport, FreezeJournal, Group, MemStats, ProcInfo, ProcKey, ProcessBackend, deny, human_bytes};
use qs_store::{Journal, SessionRecord, SessionStore, Settings};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HIDE_TIMEOUT: Duration = Duration::from_millis(500);
const GIB: u64 = 1 << 30;
/// "Not now" on the memory warning keeps it quiet for this long.
const SNOOZE_MS: u64 = 10 * 60_000;
/// Physical memory use at which frozen games still in RAM are moved to disk.
const RAM_HIGH_PCT: u32 = 85;

/// Fullscreen apps that are not games: never frozen when the PC sleeps or powers off.
const NOT_GAMES: &[&str] = &[
    "lockapp",
    "logonui",
    "applicationframehost",
    "quickswitch",
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "arc",
    "vlc",
    "mpv",
    "mpc-hc64",
    "potplayermini64",
    "wmplayer",
    "video.ui",
    "microsoft.media.player",
    "powerpnt",
    "teams",
    "ms-teams",
    "zoom",
    "obs64",
    "discord",
];

/// Free commit (RAM + pagefile) below which memory counts as nearly full: the larger of
/// `min_gib` and `pct`% of the limit. `QS_COMMIT_RESERVE_GB` raises the floor, so tests can
/// simulate a full PC without filling it.
fn commit_floor(limit: u64, min_gib: u64, pct: u64) -> u64 {
    let test = std::env::var("QS_COMMIT_RESERVE_GB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    (min_gib * GIB).max(limit / 100 * pct).max(test * GIB)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Case- and slash-insensitive executable path for matching relaunches to sessions.
pub fn exe_id(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
}

/// Why a game is being frozen; decides hiding, eviction and screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The player pressed the freeze shortcut.
    Hotkey,
    /// The PC is going to sleep; the game is resumed in place on wake.
    Sleep,
    /// The player chose "Power off and keep my games": freeze, then hibernate.
    PowerOff,
    /// QS Launcher's Guide panel opened over the game: freeze in place (no hiding, no eviction)
    /// so controller input meant for the panel can't reach the game.
    Panel,
    /// QS Launcher's "Home": the game leaves the screen like with the freeze shortcut, keeping
    /// the picture taken when the panel opened.
    Home,
}

/// A frozen game's memory to move to disk, off the engine lock ([`Core::next_eviction`]).
pub struct Eviction {
    id: u64,
    frozen_at: u64,
    group: Group,
}

/// Moves a queued game's memory to disk. Takes seconds for a big game: call it without holding
/// the engine lock, then hand the result to [`Core::finish_eviction`].
pub fn run_eviction(job: &Eviction) -> Res<EvictReport> {
    Backend::new().evict(&job.group).map_err(s)
}

/// The processes in a session's frozen cgroup (Linux); empty elsewhere.
fn sess_procs(rec: &SessionRecord) -> Vec<u32> {
    rec.cgroup
        .as_ref()
        .and_then(|cg| std::fs::read_to_string(cg.join("cgroup.procs")).ok())
        .map(|l| l.lines().filter_map(|p| p.trim().parse().ok()).collect())
        .unwrap_or_default()
}

pub struct Session {
    pub rec: SessionRecord,
    /// Tracks every process the game starts (only for games started through qs-launch).
    job: Option<Job>,
    /// Open connections from qs-launch stubs waiting on this game.
    stubs: Vec<Conn<Stream>>,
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
    pub pinned: bool,
    /// Memory the game holds in total, and how much of it is in RAM right now.
    pub mem: Option<MemStats>,
    /// Library id (e.g. `steam:730`) when QS Launcher started the game.
    pub game: Option<String>,
}

/// The last fullscreen game seen in front, so sleep and power-off can freeze games QuickSwitch
/// didn't start.
#[derive(Clone, Debug)]
struct SeenGame {
    key: ProcKey,
    window: WindowId,
    title: String,
}

pub struct Core {
    be: Backend,
    journal: Journal,
    store: SessionStore,
    pub settings: Settings,
    pub sessions: Vec<Session>,
    next_id: u64,
    /// Last thing that happened, shown at the bottom of the window.
    pub status: String,
    /// Full-size last frames, for the resume cover. Loaded from disk on demand.
    shots: HashMap<u64, Arc<Shot>>,
    mem: HashMap<u64, MemStats>,
    pub memory: MemoryStatus,
    seen_game: Option<SeenGame>,
    /// A frozen game the memory manager suggests closing; the window shows it as a banner.
    pub room_offer: Option<RoomOffer>,
    /// A game paused under QS Launcher's panel: the memory manager leaves it in RAM so going
    /// back to it is instant.
    pub on_panel: Option<u64>,
    snooze_until_ms: u64,
    /// Linux: frozen games whose memory is to go to disk, by id and freeze time. Moving
    /// gigabytes to a swap file takes seconds, so it runs off the engine lock
    /// ([`Core::next_eviction`]); Guide and resume never wait for it.
    evict_queue: Vec<(u64, u64)>,
    /// Queued or being moved right now.
    evicting: HashSet<u64>,
    /// Called with the number of frozen games after every change (the tray badge).
    on_change: Option<Box<dyn Fn(usize) + Send>>,
}

type Res<T> = Result<T, String>;

fn s<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl Core {
    pub fn new() -> Res<Self> {
        let mut core = Core {
            be: Backend::new(),
            journal: Journal::open_default().map_err(s)?,
            store: SessionStore::open_default(),
            settings: Settings::load(),
            sessions: Vec::new(),
            next_id: 1,
            status: String::new(),
            shots: HashMap::new(),
            mem: HashMap::new(),
            memory: system::memory_status(),
            seen_game: None,
            room_offer: None,
            on_panel: None,
            snooze_until_ms: 0,
            evict_queue: Vec::new(),
            evicting: HashSet::new(),
            on_change: None,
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
        // Linux freezes a game's cgroup as one.
        let owned_groups: Vec<&std::path::Path> =
            self.sessions.iter().filter(|s| s.frozen()).filter_map(|s| s.rec.cgroup.as_deref()).collect();
        if let Ok(outstanding) = self.journal.outstanding() {
            for o in outstanding {
                let mine = match &o.target {
                    qs_platform::FreezeTarget::Process { key, .. } => owned.contains(key),
                    qs_platform::FreezeTarget::Cgroup { path } => owned_groups.contains(&path.as_path()),
                };
                if !mine {
                    for _ in 0..o.count {
                        let _ = self.be.thaw_target(&o.target);
                        let _ = self.journal.thawed(&o.target);
                    }
                }
            }
        }
        // A running game left muted by a crash gets its sound back.
        for sess in self.sessions.iter_mut().filter(|s| !s.frozen() && s.rec.muted) {
            let pids: Vec<u32> = sess.rec.members.iter().map(|m| m.pid).collect();
            let _ = audio::set_muted(&pids, false);
            sess.rec.muted = false;
        }
        let _ = self.journal.compact_if_idle();
        shots::clean(&self.sessions.iter().map(|s| s.rec.id).collect::<Vec<_>>());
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
        crate::log_line("engine", format_args!("{msg}"));
        self.status = msg;
    }

    fn notify(&self, title: impl Into<String>, body: impl Into<String>) {
        if self.settings.notifications {
            notify::send(title, body);
        }
    }

    fn save(&mut self) {
        let recs: Vec<SessionRecord> = self.sessions.iter().map(|s| s.rec.clone()).collect();
        if let Err(e) = self.store.save(&recs) {
            self.note(format!("Couldn't save session list: {e}"));
        }
        if let Some(f) = &self.on_change {
            f(self.sessions.iter().filter(|s| s.frozen()).count());
        }
    }

    /// Registers a callback run after every change with the number of frozen games.
    pub fn set_on_change(&mut self, f: impl Fn(usize) + Send + 'static) {
        f(self.sessions.iter().filter(|s| s.frozen()).count());
        self.on_change = Some(Box::new(f));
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
                pinned: s.rec.pinned,
                mem: self.mem.get(&s.rec.id).copied(),
                game: s.rec.game.clone(),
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
        Group { root: rec.root, members, cgroup: rec.cgroup.clone() }
    }

    /// Freezes the game that owns the foreground window (the freeze shortcut).
    pub fn freeze_foreground(&mut self, pid: u32, window: WindowId, title: String) -> Res<String> {
        self.freeze(pid, window, title, Why::Hotkey)
    }

    /// Freezes the game that `pid` belongs to. Errors are user-facing sentences.
    fn freeze(&mut self, pid: u32, window: WindowId, title: String, why: Why) -> Res<String> {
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

        // The last frame, taken while the game is still on screen in front.
        let t0 = Instant::now();
        let in_front = window != 0 && desktop::foreground().is_some_and(|f| f.1 == window);
        let shot = if in_front && matches!(why, Why::Hotkey | Why::PowerOff | Why::Panel) {
            system::capture_window(window)
        } else {
            None
        };
        let t_shot = t0.elapsed();
        let muted = self.settings.mute_frozen && audio::set_muted(&pids, true).is_ok_and(|n| n > 0);
        let t_mute = t0.elapsed() - t_shot;
        let hide = self.settings.hide_frozen_windows && matches!(why, Why::Hotkey | Why::PowerOff | Why::Home);
        let windows = if hide { desktop::hide_windows(&pids, HIDE_TIMEOUT) } else { vec![] };
        let report = match self.be.freeze(&group, &mut self.journal) {
            Ok(r) => r,
            Err(e) => {
                desktop::show_windows(&windows);
                if muted {
                    let _ = audio::set_muted(&pids, false);
                }
                return Err(format!("Couldn't freeze: {e}"));
            }
        };
        let mut frozen_keys: Vec<ProcKey> = report
            .frozen
            .iter()
            .filter_map(|t| match t {
                qs_platform::FreezeTarget::Process { key, .. } => Some(*key),
                _ => None,
            })
            .collect();
        // Linux freezes the game's cgroup as one: every process in it is frozen with the game.
        let cgroup = report.frozen.iter().find_map(|t| match t {
            qs_platform::FreezeTarget::Cgroup { path } => Some(path.clone()),
            _ => None,
        });
        if cgroup.is_some() {
            frozen_keys = group
                .members
                .iter()
                .map(|m| m.key)
                .filter(|k| !report.skipped.iter().any(|(m, _)| m.key == *k))
                .collect();
        }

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
                        pinned: false,
                        muted: false,
                        sleep_frozen: false,
                        cgroup: None,
                        game: None,
                    },
                    job: None,
                    stubs: Vec::new(),
                });
                self.sessions.len() - 1
            }
        };
        let sess = &mut self.sessions[idx];
        let fallback = sess.rec.exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if !title.trim().is_empty() {
            sess.rec.title = title;
        } else if sess.rec.title.is_empty() {
            sess.rec.title = fallback;
        }
        sess.rec.root = root;
        sess.rec.members = frozen_keys;
        sess.rec.cgroup = cgroup;
        sess.rec.windows = if !windows.is_empty() {
            windows
        } else if window != 0 {
            vec![window]
        } else {
            vec![]
        };
        sess.rec.frozen_at_ms = Some(now_ms());
        sess.rec.muted = muted;
        sess.rec.sleep_frozen = why == Why::Sleep;
        // Launchers waiting on the game (Steam) now see it as closed.
        for mut stub in sess.stubs.drain(..) {
            let _ = stub.send(&Reply::Detach);
        }
        let (id, title) = (sess.rec.id, sess.rec.title.clone());
        match shot {
            Some(shot) => {
                let shot = Arc::new(shot);
                self.shots.insert(id, shot.clone());
                shots::save_async(id, shot);
            }
            None if why == Why::Hotkey => {
                self.shots.remove(&id);
                shots::remove(id);
            }
            None => {}
        }

        let mut msg = format!("Froze {title} in {} ms", report.elapsed.as_millis());
        // What a freeze cost and what it covered, for the log (a freeze that leaves the game
        // running shows up here as a window process outside the frozen group).
        let procs = sess_procs(&self.sessions[idx].rec);
        crate::log_line(
            "engine",
            format_args!(
                "freeze {title} ({why:?}): picture {} ms, mute {} ms, freeze {} ms; window pid {pid} {}; {} processes frozen",
                t_shot.as_millis(),
                t_mute.as_millis(),
                report.elapsed.as_millis(),
                if procs.contains(&pid) || procs.is_empty() { "inside" } else { "OUTSIDE the frozen group" },
                procs.len()
            ),
        );
        let evict = match why {
            Why::Hotkey | Why::Home => self.settings.evict_on_freeze,
            // Hibernate writes RAM to disk anyway; evicting first would only add pagefile writes
            // and delay the power-off (ARCHITECTURE §4.3). The panel may close a second later.
            Why::Sleep | Why::PowerOff | Why::Panel => false,
        };
        let mut moved = None;
        if evict && cfg!(target_os = "linux") {
            self.queue_eviction(idx);
            msg.push_str(", moving it to disk");
        } else if evict {
            match self.evict_idx(idx) {
                Ok(m) => {
                    moved = Some(m);
                    msg.push_str(&format!(", moved {} to disk", human_bytes(m)));
                }
                Err(e) => msg.push_str(&format!(" (memory stayed in RAM: {e})")),
            }
        }
        self.note(msg.clone());
        self.save();
        if why == Why::Hotkey {
            let body = match moved {
                Some(m) if m > 0 => {
                    format!("{} moved to disk. {} resumes it.", human_bytes(m), self.settings.resume_hotkey)
                }
                _ => format!("{} resumes it.", self.settings.resume_hotkey),
            };
            self.notify(format!("Froze {title}"), body);
        }
        Ok(msg)
    }

    /// Moves a frozen game's memory to disk. Returns how much left RAM.
    fn evict_idx(&mut self, idx: usize) -> Res<u64> {
        let group = self.group_of(idx);
        let ev = self.be.evict(&group).map_err(s)?;
        let moved = ev.before.resident.saturating_sub(ev.after.resident);
        let sess = &mut self.sessions[idx];
        sess.rec.evicted = true;
        sess.rec.bytes_evicted += moved;
        Ok(moved)
    }

    fn queue_eviction(&mut self, idx: usize) {
        let rec = &self.sessions[idx].rec;
        if let Some(at) = rec.frozen_at_ms
            && self.evicting.insert(rec.id)
        {
            self.evict_queue.push((rec.id, at));
        }
    }

    /// The next queued eviction still worth doing (the game is still frozen since it was
    /// queued). Run it with [`run_eviction`] without holding the engine lock.
    pub fn next_eviction(&mut self) -> Option<Eviction> {
        while let Some((id, at)) = self.evict_queue.pop() {
            match self.index_of(id) {
                Ok(idx) if self.sessions[idx].rec.frozen_at_ms == Some(at) => {
                    return Some(Eviction { id, frozen_at: at, group: self.group_of(idx) });
                }
                _ => {
                    self.evicting.remove(&id);
                }
            }
        }
        None
    }

    /// Records a finished eviction, unless the game was resumed meanwhile.
    pub fn finish_eviction(&mut self, job: Eviction, r: Res<EvictReport>, took: Duration) {
        self.evicting.remove(&job.id);
        let Ok(idx) = self.index_of(job.id) else { return };
        let title = self.sessions[idx].rec.title.clone();
        match r {
            Ok(ev) if self.sessions[idx].rec.frozen_at_ms == Some(job.frozen_at) => {
                let moved = ev.before.resident.saturating_sub(ev.after.resident);
                let rec = &mut self.sessions[idx].rec;
                rec.evicted = true;
                rec.bytes_evicted += moved;
                let note = ev.note.map(|n| format!(" ({n})")).unwrap_or_default();
                self.note(format!("{title} moved {} to disk in {} ms{note}", human_bytes(moved), took.as_millis()));
                self.save();
            }
            Ok(_) => self.note(format!("{title} was resumed while moving to disk")),
            Err(e) => self.note(format!("{title}'s memory stayed in RAM: {e}")),
        }
    }

    /// The last frame of a frozen game, full size.
    pub fn shot_for(&mut self, id: u64) -> Option<Arc<Shot>> {
        if let Some(s) = self.shots.get(&id) {
            return Some(s.clone());
        }
        let shot = Arc::new(shots::load(&shots::full_path(id))?);
        self.shots.insert(id, shot.clone());
        Some(shot)
    }

    /// Thaws a session and brings its window back. Returns a live PID of the game.
    pub fn resume(&mut self, id: u64) -> Res<u32> {
        self.resume_with(id, true, true)
    }

    /// Like [`Core::resume`], without the fading cover: for a caller that draws the last frame
    /// itself (QS Launcher's zoom) and stays in front until this returns.
    pub fn resume_uncovered(&mut self, id: u64) -> Res<u32> {
        self.resume_with(id, true, false)
    }

    /// `focus`: bring the game to the front (not after waking from sleep, where it never left).
    fn resume_with(&mut self, id: u64, focus: bool, with_cover: bool) -> Res<u32> {
        let t0 = Instant::now();
        let idx = self.index_of(id)?;
        let was_frozen = self.sessions[idx].frozen();

        // Show the last frame over the hidden window while the game wakes up.
        let hidden = self.sessions[idx].rec.windows.first().copied().filter(|&w| w != 0 && !desktop::is_visible(w));
        let cover = match hidden {
            Some(w) if focus && was_frozen && with_cover => {
                self.shot_for(id).zip(system::client_rect_on_screen(w)).and_then(|(shot, r)| cover::show(shot, r))
            }
            _ => None,
        };

        if was_frozen {
            self.thaw_only(idx)?;
        }
        let sess = &mut self.sessions[idx];
        let windows = std::mem::take(&mut sess.rec.windows);
        desktop::show_windows(&windows);
        let pids: Vec<u32> = sess.rec.members.iter().map(|m| m.pid).collect();
        if sess.rec.muted {
            let _ = audio::set_muted(&pids, false);
        }
        if focus {
            let target = windows.first().copied().or_else(|| desktop::visible_windows(&pids).first().copied());
            if let Some(w) = target {
                std::thread::sleep(Duration::from_millis(50)); // let the async show land first
                desktop::focus(w);
            }
        }
        drop(cover); // fades out now that the game is back
        sess.rec.frozen_at_ms = None;
        sess.rec.evicted = false;
        sess.rec.bytes_evicted = 0;
        sess.rec.muted = false;
        sess.rec.sleep_frozen = false;
        let title = sess.rec.title.clone();
        let pid = sess.rec.members.iter().find(|m| self.be.alive(**m)).map(|m| m.pid).unwrap_or(sess.rec.root.pid);
        let ms = t0.elapsed().as_millis();
        self.note(format!("Resumed {title} in {ms} ms"));
        self.save();
        if focus && with_cover && hidden.is_some() {
            self.notify(format!("Resumed {title}"), format!("Back in {:.1} s", ms as f64 / 1000.0));
        }
        Ok(pid)
    }

    /// Lets the game's processes run again (memory first, if it was moved to disk). Windows,
    /// sound and focus are the caller's business.
    fn thaw_only(&mut self, idx: usize) -> Res<()> {
        let group = self.group_of(idx);
        // Linux reads it back after the thaw, in the background: reading gigabytes from a swap
        // file first would hold the game (and the engine) for seconds.
        let prefetch_after = cfg!(target_os = "linux") && self.sessions[idx].rec.evicted;
        if self.sessions[idx].rec.evicted && !prefetch_after {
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
        if prefetch_after {
            std::thread::spawn(move || {
                let _ = Backend::new().prefetch(&group);
            });
        }
        let rec = &mut self.sessions[idx].rec;
        rec.frozen_at_ms = None;
        rec.evicted = false;
        rec.bytes_evicted = 0;
        Ok(())
    }

    // ---- QS Launcher ----

    /// The session a live process belongs to.
    pub fn session_of_pid(&self, pid: u32) -> Option<u64> {
        self.session_for(pid).map(|i| self.sessions[i].rec.id)
    }

    /// Starts tracking a game QS Launcher started (found by its install folder). Returns the
    /// session id; an existing session for that process is reused.
    pub fn track(&mut self, pid: u32, title: String, game: Option<String>) -> Res<u64> {
        if let Some(i) = self.session_for(pid) {
            let rec = &mut self.sessions[i].rec;
            rec.game = rec.game.take().or(game);
            return Ok(rec.id);
        }
        let root = self.be.key_of(pid).map_err(s)?;
        let job = Job::new().ok().filter(|j| j.assign(pid).is_ok());
        let id = self.next_id;
        self.next_id += 1;
        let exe = desktop::exe_path(pid).unwrap_or_default();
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
                pinned: false,
                muted: false,
                sleep_frozen: false,
                cgroup: None,
                game,
            },
            job,
            stubs: Vec::new(),
        });
        self.save();
        Ok(id)
    }

    /// A live process of a running session and its main window (0 if none is visible).
    fn live_target(&self, idx: usize) -> Option<(u32, WindowId)> {
        let s = &self.sessions[idx];
        let mut pids: Vec<u32> = s.job.as_ref().map(Job::pids).unwrap_or_default();
        pids.extend(s.rec.members.iter().filter(|m| self.be.alive(**m)).map(|m| m.pid));
        if self.be.alive(s.rec.root) {
            pids.insert(0, s.rec.root.pid);
        }
        let window = desktop::visible_windows(&pids).first().copied().unwrap_or(0);
        // Prefer the process that owns the window: that's the game, not its launcher.
        let pid = if window != 0 { desktop::window_pid(window).unwrap_or(pids[0]) } else { *pids.first()? };
        Some((pid, window))
    }

    /// Freezes a running session by id.
    pub fn freeze_session(&mut self, id: u64, why: Why) -> Res<String> {
        let idx = self.index_of(id)?;
        if self.sessions[idx].frozen() {
            return Err(format!("{} is already frozen", self.sessions[idx].rec.title));
        }
        let (pid, window) = self.live_target(idx).ok_or("That game isn't running any more")?;
        let title = self.sessions[idx].rec.title.clone();
        self.freeze(pid, window, title, why)
    }

    /// The Guide panel's "Home": a game frozen in place by the panel leaves the screen. Its
    /// windows can only be hidden by its own threads, so it runs for a moment while they hide.
    pub fn panel_to_home(&mut self, id: u64) -> Res<String> {
        let idx = self.index_of(id)?;
        if self.sessions[idx].frozen() {
            // gamescope shows one window at a time: the game's windows need no hiding, so it
            // stays frozen (thawing it here let it run on behind Home). Only its memory moves.
            if cfg!(target_os = "linux") {
                let title = self.sessions[idx].rec.title.clone();
                let mut msg = format!("{title} stays paused");
                if self.settings.evict_on_freeze && !self.sessions[idx].rec.evicted {
                    self.queue_eviction(idx);
                    msg.push_str(", moving it to disk");
                }
                self.note(msg.clone());
                return Ok(msg);
            }
            self.thaw_only(idx)?; // still muted, still on the panel's picture
        }
        self.freeze_session(id, Why::Home)
    }

    /// The resume shortcut: brings back the most recently frozen game.
    pub fn resume_last(&mut self) -> Res<u32> {
        let id = self
            .sessions
            .iter()
            .filter(|s| s.frozen())
            .max_by_key(|s| s.rec.frozen_at_ms)
            .map(|s| s.rec.id)
            .ok_or("No frozen games to resume")?;
        self.resume(id)
    }

    pub fn resume_all(&mut self) {
        let ids: Vec<u64> = self.sessions.iter().filter(|s| s.frozen()).map(|s| s.rec.id).collect();
        for id in ids {
            let _ = self.resume(id);
        }
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> Res<()> {
        let idx = self.index_of(id)?;
        self.sessions[idx].rec.pinned = pinned;
        if pinned && self.room_offer.as_ref().is_some_and(|o| o.id == id) {
            self.room_offer = None;
        }
        self.save();
        Ok(())
    }

    fn forget(&mut self, id: u64) {
        self.shots.remove(&id);
        self.mem.remove(&id);
        shots::remove(id);
        if self.room_offer.as_ref().is_some_and(|o| o.id == id) {
            self.room_offer = None;
        }
    }

    /// Ends a game for good (the user confirmed). Unsaved progress is lost.
    pub fn quit_game(&mut self, id: u64) -> Res<()> {
        let idx = self.index_of(id)?;
        let group = self.group_of(idx);
        for m in &group.members {
            let _ = desktop::terminate(m.key);
        }
        // Everything else the game started (tracked by its Job Object), too.
        let job_pids: Vec<u32> = self.sessions[idx].job.as_ref().map(Job::pids).unwrap_or_default();
        for pid in job_pids {
            self.terminate_pid(pid);
        }
        for t in self.be.group_targets(&group) {
            for _ in 0..self.journal.count_for(&t).unwrap_or(0) {
                let _ = self.journal.thawed(&t);
            }
        }
        let _ = self.journal.compact_if_idle();
        let sess = self.sessions.remove(idx);
        self.forget(id);
        self.note(format!("Closed {}", sess.rec.title));
        self.save();
        Ok(())
    }

    /// Ends one process (identified by pid now, so a reused pid can't be hit later).
    pub fn terminate_pid(&self, pid: u32) -> bool {
        self.be.key_of(pid).is_ok_and(|k| desktop::terminate(k).is_ok())
    }

    /// qs-launch asks to start `exe`: resume it if we have it, otherwise tell the stub to start it.
    pub fn launch(&mut self, exe: &Path, stub: Conn<Stream>) -> Option<Conn<Stream>> {
        let want = exe_id(exe);
        let found = self.sessions.iter().position(|s| exe_id(&s.rec.exe) == want);
        let Some(idx) = found else {
            let mut stub = stub;
            let make_room = self.launch_room_offer();
            if let Some(o) = &make_room {
                self.note(format!("Memory is almost full: asking whether to close {} first", o.title));
            }
            let _ = stub.send(&Reply::Spawn { make_room });
            return Some(stub); // the stub will send Quit and/or Register on this connection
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
    pub fn register(&mut self, pid: u32, exe: PathBuf, mut stub: Conn<Stream>) {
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
                pinned: false,
                muted: false,
                sleep_frozen: false,
                cgroup: None,
                game: None,
            },
            job,
            stubs: vec![stub],
        });
        self.save();
    }

    /// Drops sessions whose game has exited.
    pub fn prune(&mut self) -> bool {
        let be = &self.be;
        let (keep, gone): (Vec<Session>, Vec<Session>) =
            std::mem::take(&mut self.sessions).into_iter().partition(|s| {
                be.alive(s.rec.root)
                    || s.rec.members.iter().any(|m| be.alive(*m))
                    || s.job.as_ref().is_some_and(|j| !j.pids().is_empty())
            });
        self.sessions = keep;
        for s in &gone {
            self.forget(s.rec.id);
        }
        if !gone.is_empty() {
            self.save();
        }
        !gone.is_empty()
    }

    // ---- Memory manager ----

    /// The oldest frozen game that isn't pinned: the one to close when memory runs out.
    fn oldest_closable(&self) -> Option<RoomOffer> {
        let s = self.sessions.iter().filter(|s| s.frozen() && !s.rec.pinned).min_by_key(|s| s.rec.frozen_at_ms)?;
        let bytes = self.mem.get(&s.rec.id).map(|m| m.private.max(m.resident)).unwrap_or(s.rec.bytes_evicted);
        Some(RoomOffer { id: s.rec.id, title: s.rec.title.clone(), bytes, frozen_at_ms: s.rec.frozen_at_ms? })
    }

    /// Before a new game starts: if memory (RAM + pagefile) is nearly used up, which frozen game
    /// to offer closing first.
    fn launch_room_offer(&self) -> Option<RoomOffer> {
        if !self.settings.manage_memory {
            return None;
        }
        let m = system::memory_status();
        let low = m.commit_avail < commit_floor(m.commit_limit, 4, 10);
        if low { self.oldest_closable() } else { None }
    }

    /// "Not now" on the memory warning.
    pub fn snooze_room_offer(&mut self) {
        self.room_offer = None;
        self.snooze_until_ms = now_ms() + SNOOZE_MS;
    }

    /// Runs every few seconds: refreshes memory numbers, notes the game in front, and keeps
    /// memory in check by moving frozen games to disk and suggesting one to close.
    pub fn tick(&mut self) {
        self.track_foreground();
        self.memory = system::memory_status();
        for i in 0..self.sessions.len() {
            let id = self.sessions[i].rec.id;
            match self.be.mem_stats(&self.group_of(i)) {
                Ok(m) => self.mem.insert(id, m),
                Err(_) => self.mem.remove(&id),
            };
        }
        if !self.settings.manage_memory {
            self.room_offer = None;
            return;
        }
        // RAM is short: move the oldest frozen game still in RAM to disk.
        if self.memory.load_pct >= RAM_HIGH_PCT
            && let Some(idx) = (0..self.sessions.len())
                .filter(|&i| self.sessions[i].frozen() && !self.sessions[i].rec.evicted)
                .filter(|&i| !self.evicting.contains(&self.sessions[i].rec.id))
                .filter(|&i| Some(self.sessions[i].rec.id) != self.on_panel)
                .min_by_key(|&i| self.sessions[i].rec.frozen_at_ms)
        {
            let title = self.sessions[idx].rec.title.clone();
            if cfg!(target_os = "linux") {
                if !self.evicting.contains(&self.sessions[idx].rec.id) {
                    self.note(format!("Memory is low, so {title} is moving to disk"));
                    self.queue_eviction(idx);
                }
            } else if let Ok(moved) = self.evict_idx(idx) {
                self.note(format!("Memory was low, so {title} moved {} to disk", human_bytes(moved)));
                self.save();
            }
        }
        // RAM + pagefile nearly used up: only closing a game frees it. Suggest one.
        let m = self.memory;
        let tight = m.commit_avail < commit_floor(m.commit_limit, 2, 5);
        if tight && now_ms() >= self.snooze_until_ms {
            if self.room_offer.is_none()
                && let Some(o) = self.oldest_closable()
            {
                self.note(format!("Memory is almost full: offering to close {}", o.title));
                self.notify(
                    "Memory is almost full",
                    format!("Open QuickSwitch to close {} ({}).", o.title, human_bytes(o.bytes)),
                );
                self.room_offer = Some(o);
            }
        } else if !tight {
            self.room_offer = None;
        }
    }

    fn track_foreground(&mut self) {
        let Some((pid, window, title)) = desktop::foreground() else { return };
        if pid == std::process::id() || !system::covers_monitor(window) {
            return;
        }
        let Some(exe) = desktop::exe_path(pid) else { return };
        let name = exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if deny::protected(&name, pid, std::process::id()).is_some() || NOT_GAMES.contains(&name.as_str()) {
            return;
        }
        if let Ok(key) = self.be.key_of(pid) {
            self.seen_game = Some(SeenGame { key, window, title });
        }
    }

    // ---- Sleep, wake and power-off ----

    /// Games that are running right now: tracked sessions plus the last fullscreen game seen.
    fn running_games(&self) -> Vec<(u32, WindowId, String)> {
        let mut out = Vec::new();
        for s in self.sessions.iter().filter(|s| !s.frozen()) {
            let mut pids: Vec<u32> = s.job.as_ref().map(Job::pids).unwrap_or_default();
            pids.extend(s.rec.members.iter().filter(|m| self.be.alive(**m)).map(|m| m.pid));
            let Some(&pid) = pids.first() else { continue };
            let window = desktop::visible_windows(&pids).first().copied().unwrap_or(0);
            out.push((pid, window, s.rec.title.clone()));
        }
        if let Some(g) = &self.seen_game
            && self.be.alive(g.key)
            && self.session_for(g.key.pid).is_none()
        {
            let window = if desktop::is_window(g.window) { g.window } else { 0 };
            out.push((g.key.pid, window, g.title.clone()));
        }
        out
    }

    fn freeze_running(&mut self, why: Why) -> usize {
        let mut n = 0;
        for (pid, window, title) in self.running_games() {
            match self.freeze(pid, window, title, why) {
                Ok(_) => n += 1,
                Err(e) => self.note(e),
            }
        }
        n
    }

    /// The PC is going to sleep: freeze what's running so it can't drain the battery or notice
    /// the lost time. Windows allows about two seconds; freezing takes milliseconds.
    pub fn on_sleep(&mut self) {
        if self.settings.freeze_on_sleep {
            let n = self.freeze_running(Why::Sleep);
            if n > 0 {
                self.note(format!("PC went to sleep: froze {n} game(s)"));
            }
        }
    }

    /// The PC woke up: resume, in place, the games that sleep froze.
    pub fn on_wake(&mut self) {
        let ids: Vec<u64> =
            self.sessions.iter().filter(|s| s.frozen() && s.rec.sleep_frozen).map(|s| s.rec.id).collect();
        for id in &ids {
            if let Err(e) = self.resume_with(*id, false, false) {
                self.note(e);
            }
        }
        if !ids.is_empty() {
            self.note(format!("PC woke up: resumed {} game(s)", ids.len()));
        }
    }

    /// First half of "Power off and keep my games": freeze everything that runs. The caller
    /// then hibernates with the core unlocked.
    pub fn prepare_power_off(&mut self) -> Res<usize> {
        if !system::hibernate_available() {
            return Err(HIBERNATE_OFF.into());
        }
        self.freeze_running(Why::PowerOff);
        self.save();
        let n = self.sessions.iter().filter(|s| s.frozen()).count();
        self.note(format!("Powering off with {n} game(s) frozen"));
        Ok(n)
    }

    /// Second half: the PC is back on.
    pub fn after_power_on(&mut self) {
        let n = self.sessions.iter().filter(|s| s.frozen()).count();
        self.note(format!("Welcome back: {n} game(s) ready to resume"));
        if n > 0 {
            self.notify("Welcome back", format!("{n} game(s) are ready to resume."));
        }
    }
}

pub const HIBERNATE_OFF: &str = "Hibernate is turned off on this PC, so games can't be kept through a power-off. \
     Turn it on in Settings, under Power off.";
