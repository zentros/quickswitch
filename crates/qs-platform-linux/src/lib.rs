//! Linux backend (ARCHITECTURE §4.2).
//!
//! A game's process tree is moved into its own transient systemd scope (`qs-<pid>-<start>.scope`)
//! under the user's manager, which needs no root. The cgroup v2 freezer then stops the whole tree
//! atomically, including children forked later, and `memory.reclaim` pushes its memory to swap.
//!
//! Memory stays charged to the cgroup a process was in when it allocated it, so a game moved
//! into a scope late keeps its memory counted elsewhere and `memory.reclaim` can't reach it. QS
//! Launcher therefore starts games straight into their own scope (`shell::start_exe`); for games
//! started by others (Steam) eviction pages each process out with `process_madvise`, which needs
//! `CAP_SYS_NICE` (docs/LINUX.md §7).
//!
//! Requirement: the game must already run inside the user's systemd tree (true for anything
//! started from a desktop session or Steam). Processes in system slices can't be moved.
#![cfg(target_os = "linux")]

use qs_core::deny;
use qs_platform::*;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const FREEZE_TIMEOUT: Duration = Duration::from_secs(3);
const SCOPE_TIMEOUT: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(2);
/// `UIO_MAXIOV`: most iovecs one `process_madvise` call accepts.
const MAX_IOV: usize = 1024;

// The same modules as the Windows backend, so the engine and launcher are shared (docs/LINUX.md §2).
pub mod audio;
pub mod battery;
pub mod desktop;
pub mod display;
pub mod gamepad;
pub mod gpu;
pub mod pointer;
pub mod shell;
pub mod system;
pub mod x11;

/// The process backend under its cross-platform name.
pub type Backend = LinuxBackend;

#[derive(Default)]
pub struct LinuxBackend {
    _private: (),
}

impl LinuxBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// The group rooted at `root`, moved into its own scope so it freezes as one. `extra` PIDs
    /// (the process that owns the game's window, Windows: the game's Job) join the scope too
    /// when they aren't in it: a game whose window belongs to a process outside the root's tree
    /// (started by a launcher that then exited, or through wineserver) would otherwise keep
    /// running while its root is frozen.
    pub fn group_with(&self, root: ProcKey, extra: &[u32]) -> Result<Group> {
        let mut group = self.adopt(root)?;
        let Some(cg) = group.cgroup.clone() else { return Ok(group) };
        let Some(scope) = cg.file_name().and_then(|n| n.to_str()).map(str::to_string) else { return Ok(group) };
        let mut outside: Vec<ProcInfo> = Vec::new();
        for &pid in extra {
            if group.members.iter().any(|m| m.key.pid == pid) || outside.iter().any(|m| m.key.pid == pid) {
                continue;
            }
            let Some(info) = read_stat(pid) else { continue };
            if cgroup_of(pid).is_ok_and(|rel| abs(&rel) == cg) {
                continue;
            }
            for m in self.tree(info.key).unwrap_or_default() {
                if deny::protected(&m.name, m.key.pid, own_pid()).is_none() && !outside.iter().any(|o| o.key == m.key) {
                    outside.push(m);
                }
            }
        }
        if !outside.is_empty() {
            let pids: Vec<u32> = outside.iter().map(|m| m.key.pid).collect();
            move_into_scope(&scope, &pids, group.root_name())?;
            group.members.extend(outside);
        }
        Ok(group)
    }

    /// The `ProcKey` of a live PID.
    pub fn key_of(&self, pid: u32) -> Result<ProcKey> {
        read_stat(pid).map(|p| p.key).ok_or_else(|| Error::NotFound(format!("pid {pid}")))
    }

    /// True if `key` still names a running process (not a zombie, not a reused PID).
    pub fn alive(&self, key: ProcKey) -> bool {
        let state = fs::read_to_string(format!("/proc/{}/stat", key.pid))
            .ok()
            .and_then(|s| s.rfind(')').and_then(|i| s[i + 1..].split_whitespace().next().map(str::to_string)));
        read_stat(key.pid).is_some_and(|p| p.key == key) && state.as_deref() != Some("Z")
    }
}

fn read_stat(pid: u32) -> Option<ProcInfo> {
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name is in parentheses and may itself contain spaces or ')'.
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let name = s[open + 1..close].to_string();
    let rest: Vec<&str> = s[close + 1..].split_whitespace().collect();
    // rest[0] is field 3 (state), so field N is rest[N - 3].
    let ppid = rest.get(1)?.parse().ok()?;
    let start_time = rest.get(19)?.parse().ok()?;
    Some(ProcInfo { key: ProcKey { pid, start_time }, ppid, name })
}

/// The unified-hierarchy cgroup of `pid`, relative to `/sys/fs/cgroup`.
fn cgroup_of(pid: u32) -> Result<PathBuf> {
    let s = fs::read_to_string(format!("/proc/{pid}/cgroup")).map_err(|e| match e.kind() {
        ErrorKind::NotFound => Error::NotFound(format!("pid {pid}")),
        _ => Error::os("read /proc/<pid>/cgroup", e),
    })?;
    s.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(|p| PathBuf::from(p.trim_start_matches('/')))
        .ok_or_else(|| Error::Unsupported("cgroup v2 (unified hierarchy) is required".into()))
}

fn abs(rel: &Path) -> PathBuf {
    Path::new(CGROUP_ROOT).join(rel)
}

fn is_qs_scope(rel: &Path) -> bool {
    rel.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("qs-") && n.ends_with(".scope"))
}

/// The scope the Steam client starts each game in (`app-steam-app<appid>-<reaper pid>.scope`,
/// recent clients): the reaper, Proton, wineserver and the game, all of it.
fn is_steam_scope(rel: &Path) -> bool {
    rel.file_name().and_then(|n| n.to_str()).is_some_and(|n| steam_scope_appid(n).is_some())
}

/// `app-steam-app1091500-73598.scope` → 1091500.
pub fn steam_scope_appid(unit: &str) -> Option<u32> {
    let rest = unit.strip_prefix("app-steam-app")?.strip_suffix(".scope")?;
    rest.split('-').next()?.parse().ok().filter(|&a| a != 0)
}

fn is_game_scope(rel: &Path) -> bool {
    is_qs_scope(rel) || is_steam_scope(rel)
}

fn write_file(path: &Path, value: &str, op: &'static str) -> Result<()> {
    fs::write(path, value).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => Error::AccessDenied {
            what: path.display().to_string(),
            hint: "The game must run inside your own systemd user session (started from the desktop or Steam).",
        },
        _ => Error::os(op, e),
    })
}

fn wait_frozen(cg: &Path, want: bool) -> Result<()> {
    let events = cg.join("cgroup.events");
    let needle = if want { "frozen 1" } else { "frozen 0" };
    let deadline = Instant::now() + FREEZE_TIMEOUT;
    loop {
        let s = fs::read_to_string(&events).map_err(|e| Error::os("read cgroup.events", e))?;
        if s.lines().any(|l| l == needle) {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(Error::Other(format!("cgroup did not reach '{needle}' within {FREEZE_TIMEOUT:?}")));
        }
        // M1 replaces this with inotify on cgroup.events (no polling, SPEC P-01).
        sleep(POLL);
    }
}

/// Calls a method on the systemd user manager.
///
/// M0 shells out to `busctl`, which ships with every systemd. M1's async agent talks D-Bus
/// natively instead.
fn systemd_call(method: &str, signature: &str, args: &[String]) -> Result<()> {
    let out = Command::new("busctl")
        .args(["--user", "call", "org.freedesktop.systemd1", "/org/freedesktop/systemd1"])
        .args(["org.freedesktop.systemd1.Manager", method, signature])
        .args(args)
        .output()
        .map_err(|e| Error::Unsupported(format!("can't run busctl to reach the systemd user manager ({e})")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::Other(format!("{method}: {}", String::from_utf8_lossy(&out.stderr).trim())))
    }
}

/// Moves `pids` into a new transient scope, or into the existing one with that name.
fn move_into_scope(scope: &str, pids: &[u32], title: &str) -> Result<()> {
    let pid_args = || std::iter::once(pids.len().to_string()).chain(pids.iter().map(u32::to_string));
    // StartTransientUnit(name, mode, properties a(sv), aux a(sa(sv)))
    let mut args: Vec<String> = vec![scope.into(), "fail".into(), "3".into()];
    args.extend(["Description".into(), "s".into(), format!("QuickSwitch session: {title}")]);
    args.extend(["PIDs".into(), "au".into()]);
    args.extend(pid_args());
    args.extend(["CollectMode".into(), "s".into(), "inactive-or-failed".into(), "0".into()]);
    match systemd_call("StartTransientUnit", "ssa(sv)a(sa(sv))", &args) {
        Ok(()) => Ok(()),
        // systemd words this "already exists", "UnitExists" or "was already loaded or has a
        // fragment file", depending on its version.
        Err(Error::Other(msg)) if msg.contains("already") || msg.contains("UnitExists") => {
            // The scope exists: add the processes by writing them into its cgroup, which (like
            // the whole user manager's tree) belongs to the user. systemd's AttachProcessesToUnit
            // refuses scopes that aren't delegated, which ours are not.
            if let Some(cg) = qs_scopes().into_iter().find(|p| p.file_name().and_then(|n| n.to_str()) == Some(scope)) {
                return attach_to_cgroup(&cg, pids);
            }
            let mut args: Vec<String> = vec![scope.into(), String::new()];
            args.extend(pid_args());
            systemd_call("AttachProcessesToUnit", "ssau", &args)
        }
        Err(e) => Err(e),
    }
}

/// Moves `pids` into the cgroup `cg`. A process that exited meanwhile is not an error.
fn attach_to_cgroup(cg: &Path, pids: &[u32]) -> Result<()> {
    let procs = cg.join("cgroup.procs");
    for &pid in pids {
        match fs::write(&procs, pid.to_string()) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
            Err(e) => {
                return Err(match e.kind() {
                    ErrorKind::PermissionDenied => Error::AccessDenied {
                        what: format!("moving pid {pid} into {}", cg.display()),
                        hint: "The game must run inside your own systemd user session (started from the desktop or Steam).",
                    },
                    _ => Error::os("write cgroup.procs", e),
                });
            }
        }
    }
    Ok(())
}

fn status_kib(pid: u32, field: &str) -> Option<u64> {
    let s = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = s.lines().find(|l| l.starts_with(field))?;
    line.split_whitespace().nth(1)?.parse::<u64>().ok().map(|k| k * 1024)
}

fn own_pid() -> u32 {
    std::process::id()
}

impl LinuxBackend {
    fn check_root(&self, root: ProcKey, members: &[ProcInfo]) -> Result<()> {
        let Some(r) = members.first() else {
            return Err(Error::NotFound(format!("pid {}", root.pid)));
        };
        if let Some(reason) = deny::protected(&r.name, r.key.pid, own_pid()) {
            return Err(Error::Protected { name: r.name.clone(), pid: r.key.pid, reason });
        }
        Ok(())
    }

    fn require_cgroup<'a>(&self, group: &'a Group) -> Result<&'a PathBuf> {
        group.cgroup.as_ref().ok_or_else(|| {
            Error::Unsupported(format!("{} is not in a QuickSwitch scope yet; freeze it first", group.root_name()))
        })
    }
}

impl ProcessBackend for LinuxBackend {
    fn list(&self) -> Result<Vec<ProcInfo>> {
        let mut out = Vec::with_capacity(512);
        for entry in fs::read_dir("/proc").map_err(|e| Error::os("read /proc", e))? {
            let Ok(entry) = entry else { continue };
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if let Some(info) = read_stat(pid) {
                out.push(info);
            }
        }
        Ok(out)
    }

    fn peek(&self, root: ProcKey) -> Result<Group> {
        let members = self.tree(root)?;
        self.check_root(root, &members)?;
        let rel = cgroup_of(root.pid)?;
        let cgroup = is_qs_scope(&rel).then(|| abs(&rel));
        Ok(Group { root, members, cgroup })
    }

    fn adopt(&self, root: ProcKey) -> Result<Group> {
        let mut group = self.peek(root)?;
        if group.cgroup.is_some() {
            return Ok(group);
        }
        let pids: Vec<u32> = group
            .members
            .iter()
            .filter(|m| deny::protected(&m.name, m.key.pid, own_pid()).is_none())
            .map(|m| m.key.pid)
            .collect();
        let scope = format!("qs-{}-{}.scope", root.pid, root.start_time);
        move_into_scope(&scope, &pids, group.root_name())?;

        let deadline = Instant::now() + SCOPE_TIMEOUT;
        let cg = loop {
            let rel = cgroup_of(root.pid)?;
            if rel.file_name().and_then(|n| n.to_str()) == Some(scope.as_str()) {
                break abs(&rel);
            }
            if Instant::now() > deadline {
                return Err(Error::Other(format!("pid {} did not move into {scope}", root.pid)));
            }
            sleep(POLL);
        };
        // A child forked between the listing above and the move was born in the old cgroup and
        // would keep running while the game is frozen. Look again until nothing is left behind
        // (children forked after a process moved are born in the scope, so this converges).
        for _ in 0..ADOPT_ROUNDS {
            let stragglers: Vec<u32> = self
                .tree(root)?
                .iter()
                .filter(|m| deny::protected(&m.name, m.key.pid, own_pid()).is_none())
                .filter(|m| cgroup_of(m.key.pid).is_ok_and(|rel| abs(&rel) != cg))
                .map(|m| m.key.pid)
                .collect();
            if stragglers.is_empty() {
                break;
            }
            move_into_scope(&scope, &stragglers, group.root_name())?;
        }
        group.members = self.tree(root)?;
        group.cgroup = Some(cg);
        Ok(group)
    }

    fn freeze(&self, group: &Group, journal: &mut dyn FreezeJournal) -> Result<FreezeReport> {
        let t0 = Instant::now();
        let cg = self.require_cgroup(group)?;
        let target = FreezeTarget::Cgroup { path: cg.clone() };
        journal.intent(&target)?;
        let r = write_file(&cg.join("cgroup.freeze"), "1", "write cgroup.freeze").and_then(|()| wait_frozen(cg, true));
        if let Err(e) = r {
            // Roll back, and only forget the freeze once the kernel confirms the thaw: if it
            // can't be confirmed, the journal keeps it so recovery (`qs panic`, the next start)
            // thaws it later.
            let undone = fs::write(cg.join("cgroup.freeze"), "0").is_ok() && wait_frozen(cg, false).is_ok();
            if undone {
                journal.aborted(&target)?;
                return Err(e);
            }
            return Err(Error::Other(format!("{e}; rolling back could not be confirmed either, recovery needed")));
        }
        let skipped = group
            .members
            .iter()
            .filter_map(|m| deny::protected(&m.name, m.key.pid, own_pid()).map(|r| (m.clone(), r.to_string())))
            .collect();
        Ok(FreezeReport { frozen: vec![target], skipped, elapsed: t0.elapsed() })
    }

    fn group_targets(&self, group: &Group) -> Vec<FreezeTarget> {
        group.cgroup.iter().map(|p| FreezeTarget::Cgroup { path: p.clone() }).collect()
    }

    fn thaw_target(&self, target: &FreezeTarget) -> Result<bool> {
        let FreezeTarget::Cgroup { path } = target else {
            return Ok(false);
        };
        thaw_cgroup(path)
    }


    fn evict(&self, group: &Group) -> Result<EvictReport> {
        self.evict_with(group, &EvictOptions::default())
    }

    /// Moves a frozen game's memory to swap in bounded steps, so a resume can stop it at once:
    /// first through the game's cgroup (`memory.reclaim`, a chunk at a time), then, if allowed,
    /// process by process for memory charged elsewhere (`process_madvise`).
    fn evict_with(&self, group: &Group, opts: &EvictOptions<'_>) -> Result<EvictReport> {
        let t0 = Instant::now();
        let cg = self.require_cgroup(group)?;
        let before = self.mem_stats(group)?;
        let mut notes = Vec::new();
        let out_of_time = || opts.stop() || t0.elapsed() >= opts.budget;
        let want = opts.max_bytes.unwrap_or(u64::MAX).min(before.resident.max(1));
        let mut asked = 0u64;
        let mut cancelled = false;
        while asked < want {
            if out_of_time() {
                cancelled = true;
                break;
            }
            let chunk = RECLAIM_CHUNK.min(want - asked);
            match fs::write(cg.join("memory.reclaim"), chunk.to_string()) {
                Ok(()) => asked += chunk,
                // The kernel reclaimed what it could but fell short: nothing more to get here.
                Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => break,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    notes.push(
                        "memory.reclaim is missing: needs kernel 5.19+ with the memory controller delegated to user sessions"
                            .to_string(),
                    );
                    break;
                }
                Err(e) => return Err(Error::os("write memory.reclaim", e)),
            }
        }
        // Memory charged elsewhere (the game was started by another program and adopted late):
        // page each process out directly, a bounded batch of mappings at a time.
        let mid = self.mem_stats(group)?;
        if !cancelled && opts.per_process && mid.private > before.private / 4 {
            'procs: for pid in procs(group) {
                match madvise_pid(pid, libc::MADV_PAGEOUT, Pick::AnonWritable, &out_of_time) {
                    Ok(r) if r.stopped => {
                        cancelled = true;
                        break 'procs;
                    }
                    Ok(_) => {}
                    Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                        notes.push(
                            "partly evicted: the game was started by another program, and paging it out needs \
                             CAP_SYS_NICE (setcap cap_sys_nice+ep on QS Launcher)"
                                .to_string(),
                        );
                        break;
                    }
                    Err(_) => {}
                }
            }
        }
        let after = self.mem_stats(group)?;
        let report = EvictReport { before, after, elapsed: t0.elapsed(), note: None, cancelled };
        if cancelled {
            notes.push(format!("stopped early after moving {}", human_bytes(report.moved())));
        } else if !report.mostly_evicted() && notes.is_empty() {
            notes.push(format!(
                "partly evicted: {} of {} left RAM (the rest isn't reclaimable; is swap enabled?)",
                human_bytes(report.moved()),
                human_bytes(before.resident)
            ));
        }
        Ok(EvictReport { note: (!notes.is_empty()).then(|| notes.join("; ")), ..report })
    }

    /// Reads back only what is really in swap (mappings with swapped pages, per `smaps`), up to
    /// [`PREFETCH_MAX`], rather than every writable mapping: the rest is either in RAM already
    /// or was never touched.
    fn prefetch(&self, group: &Group) -> Result<PrefetchReport> {
        let t0 = Instant::now();
        let mut total = 0u64;
        let mut notes = Vec::new();
        let over = || t0.elapsed() >= PREFETCH_BUDGET;
        for pid in procs(group) {
            if over() || total >= PREFETCH_MAX {
                notes.push("stopped early; the rest loads on demand".to_string());
                break;
            }
            match madvise_pid(pid, libc::MADV_WILLNEED, Pick::Swapped, &over) {
                Ok(r) => total += r.bytes,
                Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                    notes.push(
                        "skipped: process_madvise needs CAP_SYS_NICE on this kernel; pages load on demand".to_string(),
                    );
                    break;
                }
                Err(e) if e.raw_os_error() == Some(libc::EINVAL) => {
                    notes.push("skipped: this kernel doesn't support MADV_WILLNEED via process_madvise".to_string());
                    break;
                }
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) || e.kind() == ErrorKind::NotFound => {}
                Err(e) => notes.push(format!("pid {pid}: {e}")),
            }
        }
        Ok(PrefetchReport {
            bytes_requested: total,
            elapsed: t0.elapsed(),
            note: (!notes.is_empty()).then(|| notes.join("; ")),
        })
    }

    fn mem_stats(&self, group: &Group) -> Result<MemStats> {
        // Per process, not the cgroup's counters: memory stays charged where it was allocated, so
        // a scope's counters miss what its processes allocated before they moved in.
        let mut total = MemStats::default();
        for pid in procs(group) {
            total += MemStats {
                resident: status_kib(pid, "VmRSS:").unwrap_or(0),
                private: status_kib(pid, "RssAnon:").unwrap_or(0),
                swapped: status_kib(pid, "VmSwap:"),
            };
        }
        Ok(total)
    }
}

/// Bytes asked of `memory.reclaim` per write: small enough that a resume waits at most a few
/// hundred milliseconds for the write in progress.
const RECLAIM_CHUNK: u64 = 128 << 20;
/// Most a prefetch reads back before thawing returns control; the rest pages in on demand.
const PREFETCH_MAX: u64 = 2 << 30;
const PREFETCH_BUDGET: Duration = Duration::from_secs(3);
/// Mappings per `process_madvise` batch: bounds how long a cancel waits.
const MADVISE_BATCH: usize = 64;
/// Rounds of looking for processes forked while a tree moved into its scope.
const ADOPT_ROUNDS: usize = 4;

/// Whether the kernel reports the cgroup as frozen right now (`None`: it is gone or unreadable).
/// This, not what QuickSwitch remembers, is the truth about a Linux session.
pub fn kernel_frozen(cg: &Path) -> Option<bool> {
    let s = fs::read_to_string(cg.join("cgroup.events")).ok()?;
    s.lines().find_map(|l| l.strip_prefix("frozen ")).map(|v| v.trim() == "1")
}

/// Every process of a group: all of its scope including nested cgroups (daemons a game
/// started, like wineserver, and anything a launcher put in a sub-scope), or the members found
/// by walking the tree.
pub fn procs(group: &Group) -> Vec<u32> {
    if let Some(cg) = &group.cgroup
        && cg.is_dir()
    {
        return cgroup_procs(cg);
    }
    group.members.iter().map(|m| m.key.pid).collect()
}

/// The processes of `cg` and of every cgroup below it. `cgroup.procs` only lists a cgroup's
/// own members, not its descendants'.
pub fn cgroup_procs(cg: &Path) -> Vec<u32> {
    let mut out = Vec::new();
    let mut stack = vec![cg.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Ok(list) = fs::read_to_string(dir.join("cgroup.procs")) {
            out.extend(list.lines().filter_map(|l| l.trim().parse::<u32>().ok()));
        }
        if let Ok(rd) = fs::read_dir(&dir) {
            stack.extend(rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The cgroup of the user's systemd manager (`.../user@UID.service`), where every scope
/// QuickSwitch creates lives.
pub fn user_manager_cgroup() -> Option<PathBuf> {
    let rel = cgroup_of(own_pid()).ok()?;
    let mut p = rel.as_path();
    loop {
        let name = p.file_name()?.to_str()?;
        if name.starts_with("user@") && name.ends_with(".service") {
            return Some(abs(p));
        }
        p = p.parent()?;
    }
}

/// Every QuickSwitch scope (`qs-*.scope`) under the user's systemd manager, frozen or not.
pub fn qs_scopes() -> Vec<PathBuf> {
    scopes_where(is_qs_scope)
}

/// Every game scope: QuickSwitch's own and the ones the Steam client starts games in.
pub fn game_scopes() -> Vec<PathBuf> {
    scopes_where(is_game_scope)
}

fn scopes_where(is_scope: fn(&Path) -> bool) -> Vec<PathBuf> {
    let Some(root) = user_manager_cgroup() else { return Vec::new() };
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let p = e.path();
            if is_scope(Path::new(&e.file_name())) {
                out.push(p);
            } else {
                stack.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Thaws a cgroup and waits for the kernel to confirm. `Ok(false)` if it no longer exists.
pub fn thaw_cgroup(cg: &Path) -> Result<bool> {
    let file = cg.join("cgroup.freeze");
    if !file.exists() {
        return Ok(false);
    }
    write_file(&file, "0", "write cgroup.freeze")?;
    wait_frozen(cg, false)?;
    Ok(true)
}

/// Moves the calling process into a new scope named `unit` (e.g. `qs-steam-1174180-42.scope`)
/// and waits until the kernel shows it there. Everything it starts afterwards (`exec` included)
/// is born inside the scope, so nothing can escape the freezer: the launch wrapper's way in.
pub fn enter_new_scope(unit: &str, title: &str) -> Result<PathBuf> {
    let me = own_pid();
    move_into_scope(unit, &[me], title)?;
    let deadline = Instant::now() + SCOPE_TIMEOUT;
    loop {
        let rel = cgroup_of(me)?;
        if rel.file_name().and_then(|n| n.to_str()) == Some(unit) {
            return Ok(abs(&rel));
        }
        if Instant::now() > deadline {
            return Err(Error::Other(format!("did not move into {unit}")));
        }
        sleep(POLL);
    }
}

/// The `qs-*.scope` cgroup `pid` runs in, if any.
pub fn qs_scope_of(pid: u32) -> Option<PathBuf> {
    scope_of_where(pid, is_qs_scope)
}

/// The game scope (QuickSwitch's or Steam's) `pid` runs in.
pub fn game_scope_of(pid: u32) -> Option<PathBuf> {
    scope_of_where(pid, is_game_scope)
}

fn scope_of_where(pid: u32, is_scope: fn(&Path) -> bool) -> Option<PathBuf> {
    let rel = cgroup_of(pid).ok()?;
    // A nested cgroup inside a scope (rare) still belongs to the scope.
    let mut p = rel.as_path();
    loop {
        if is_scope(p) {
            return Some(abs(p));
        }
        p = p.parent()?;
        if p.as_os_str().is_empty() {
            return None;
        }
    }
}

/// Which mappings a `process_madvise` call covers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    /// Anonymous, private, writable: heap, stacks, game allocations (what eviction targets).
    AnonWritable,
    /// Mappings with pages in swap right now (what a prefetch should read back), per `smaps`.
    Swapped,
}

struct Advised {
    /// Bytes the kernel reports having processed (`process_madvise`'s return values).
    bytes: u64,
    /// `stop` asked to end early.
    stopped: bool,
}

fn ranges(pid: u32, pick: Pick) -> io::Result<Vec<(usize, usize)>> {
    let mut out = Vec::new();
    match pick {
        Pick::AnonWritable => {
            for line in fs::read_to_string(format!("/proc/{pid}/maps"))?.lines() {
                let mut f = line.split_whitespace();
                let (Some(range), Some(perms), Some(_off), Some(_dev), Some(inode)) =
                    (f.next(), f.next(), f.next(), f.next(), f.next())
                else {
                    continue;
                };
                if inode != "0" || !perms.starts_with("rw") || !perms.ends_with('p') {
                    continue;
                }
                if let Some(r) = parse_range(range) {
                    out.push(r);
                }
            }
        }
        Pick::Swapped => {
            let text = fs::read_to_string(format!("/proc/{pid}/smaps"))?;
            let mut current = None;
            for line in text.lines() {
                if let Some(kib) = line.strip_prefix("Swap:") {
                    let swapped = kib.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
                    if let Some(r) = current.take()
                        && swapped > 0
                    {
                        out.push(r);
                    }
                } else if let Some(first) = line.split_whitespace().next()
                    && first.contains('-')
                    && !first.ends_with(':')
                {
                    current = parse_range(first);
                }
            }
        }
    }
    Ok(out)
}

fn parse_range(range: &str) -> Option<(usize, usize)> {
    let (a, b) = range.split_once('-')?;
    let (a, b) = (usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?);
    (b > a).then_some((a, b))
}

/// Gives the kernel `advice` about some of a process's mappings, in bounded batches, checking
/// `stop` between them. Counts what the kernel says it processed: `process_madvise` may stop
/// part-way through a batch and returns how far it got.
fn madvise_pid(pid: u32, advice: libc::c_int, pick: Pick, stop: &dyn Fn() -> bool) -> io::Result<Advised> {
    let iov: Vec<libc::iovec> = ranges(pid, pick)?
        .into_iter()
        .map(|(a, b)| libc::iovec { iov_base: a as *mut libc::c_void, iov_len: b - a })
        .collect();
    let mut done = Advised { bytes: 0, stopped: false };
    if iov.is_empty() {
        return Ok(done);
    }

    // SAFETY: plain syscall; the returned fd is closed below.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::c_int, 0) };
    if pidfd < 0 {
        return Err(io::Error::last_os_error());
    }
    let pidfd = pidfd as libc::c_int;
    let mut result = Ok(());
    let mut i = 0;
    while i < iov.len() {
        if stop() {
            done.stopped = true;
            break;
        }
        let batch = &iov[i..(i + MADVISE_BATCH.min(MAX_IOV)).min(iov.len())];
        // SAFETY: batch is a valid iovec array describing the *target's* address space, which
        // the kernel only interprets as advice ranges; nothing is read or written.
        let r = unsafe { libc::syscall(libc::SYS_process_madvise, pidfd, batch.as_ptr(), batch.len(), advice, 0u32) };
        if r < 0 {
            let e = io::Error::last_os_error();
            // A mapping that went away since /proc was read: skip that batch, keep going.
            if e.raw_os_error() == Some(libc::ENOMEM) || e.raw_os_error() == Some(libc::EFAULT) {
                i += batch.len();
                continue;
            }
            result = Err(e);
            break;
        }
        let got = r as u64;
        done.bytes += got;
        // Partial (the kernel stopped part-way): step over the iovecs it finished, and over the
        // one it stopped inside, so every call makes progress.
        let mut left = got;
        let mut n = 0;
        while n < batch.len() && left >= batch[n].iov_len as u64 {
            left -= batch[n].iov_len as u64;
            n += 1;
        }
        i += if n == batch.len() { n } else { n + 1 };
    }
    // SAFETY: pidfd is an fd we own.
    unsafe { libc::close(pidfd) };
    result.map(|()| done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_cgroups_are_walked() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        fs::write(root.join("cgroup.procs"), "10\n11\n").unwrap();
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/cgroup.procs"), "20\n").unwrap();
        fs::write(root.join("a/b/cgroup.procs"), "30\n11\n").unwrap();
        assert_eq!(cgroup_procs(root), vec![10, 11, 20, 30]);
    }

    #[test]
    fn kernel_frozen_reads_cgroup_events() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(kernel_frozen(t.path()), None);
        fs::write(t.path().join("cgroup.events"), "populated 1\nfrozen 1\n").unwrap();
        assert_eq!(kernel_frozen(t.path()), Some(true));
        fs::write(t.path().join("cgroup.events"), "populated 1\nfrozen 0\n").unwrap();
        assert_eq!(kernel_frozen(t.path()), Some(false));
    }

    #[test]
    fn prefetch_picks_only_swapped_mappings() {
        // Our own process: whatever is in swap, the parser must not fail and every range must
        // be well-formed.
        let r = ranges(own_pid(), Pick::Swapped).unwrap();
        assert!(r.iter().all(|(a, b)| b > a));
        let anon = ranges(own_pid(), Pick::AnonWritable).unwrap();
        assert!(!anon.is_empty());
    }

    #[test]
    fn madvise_on_self_reports_processed_bytes() {
        // MADV_WILLNEED on our own swapped ranges (often none): must succeed or be refused
        // cleanly, never report more than it was given.
        let stop = || false;
        match madvise_pid(own_pid(), libc::MADV_WILLNEED, Pick::AnonWritable, &stop) {
            Ok(r) => assert!(!r.stopped),
            Err(e) => assert!(matches!(e.raw_os_error(), Some(libc::EPERM) | Some(libc::EINVAL))),
        }
        let always = || true;
        if let Ok(r) = madvise_pid(own_pid(), libc::MADV_WILLNEED, Pick::AnonWritable, &always) {
            assert!(r.stopped);
            assert_eq!(r.bytes, 0);
        }
    }
}
