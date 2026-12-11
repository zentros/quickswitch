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
        Err(Error::Other(msg)) if msg.contains("already exists") || msg.contains("UnitExists") => {
            let mut args: Vec<String> = vec![scope.into(), String::new()];
            args.extend(pid_args());
            systemd_call("AttachProcessesToUnit", "ssau", &args)
        }
        Err(e) => Err(e),
    }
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
        loop {
            let rel = cgroup_of(root.pid)?;
            if rel.file_name().and_then(|n| n.to_str()) == Some(scope.as_str()) {
                group.cgroup = Some(abs(&rel));
                return Ok(group);
            }
            if Instant::now() > deadline {
                return Err(Error::Other(format!("pid {} did not move into {scope}", root.pid)));
            }
            sleep(POLL);
        }
    }

    fn freeze(&self, group: &Group, journal: &mut dyn FreezeJournal) -> Result<FreezeReport> {
        let t0 = Instant::now();
        let cg = self.require_cgroup(group)?;
        let target = FreezeTarget::Cgroup { path: cg.clone() };
        journal.intent(&target)?;
        let r = write_file(&cg.join("cgroup.freeze"), "1", "write cgroup.freeze").and_then(|()| wait_frozen(cg, true));
        if let Err(e) = r {
            let _ = fs::write(cg.join("cgroup.freeze"), "0");
            journal.aborted(&target)?;
            return Err(e);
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
        let file = path.join("cgroup.freeze");
        if !file.exists() {
            return Ok(false); // scope is gone: every process in it exited
        }
        write_file(&file, "0", "write cgroup.freeze")?;
        wait_frozen(path, false)?;
        Ok(true)
    }

    fn evict(&self, group: &Group) -> Result<EvictReport> {
        let t0 = Instant::now();
        let cg = self.require_cgroup(group)?;
        let before = self.mem_stats(group)?;
        let mut notes = Vec::new();
        // Whatever is charged to the game's own scope (everything, for games QS Launcher started).
        match fs::write(cg.join("memory.reclaim"), before.resident.max(1).to_string()) {
            Ok(()) => {}
            // The kernel reclaimed what it could but fell short of the request.
            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => notes.push(
                "memory.reclaim is missing: needs kernel 5.19+ with the memory controller delegated to user sessions"
                    .to_string(),
            ),
            Err(e) => return Err(Error::os("write memory.reclaim", e)),
        }
        // Memory charged elsewhere (the game was started by another program): page each process
        // out directly.
        let mid = self.mem_stats(group)?;
        if mid.private > before.private / 4 {
            for pid in procs(group) {
                match madvise_pid(pid, libc::MADV_PAGEOUT) {
                    Ok(_) => {}
                    Err(e) if e.raw_os_error() == Some(libc::EPERM) => {
                        notes.push(
                            "partly evicted: the game was started by another program, and paging it out needs                              CAP_SYS_NICE (setcap cap_sys_nice+ep on QS Launcher)"
                                .to_string(),
                        );
                        break;
                    }
                    Err(_) => {}
                }
            }
        }
        let after = self.mem_stats(group)?;
        if after.private > before.private / 2 && notes.is_empty() {
            notes.push("partially evicted: the rest isn't reclaimable (is swap or zram enabled?)".into());
        }
        Ok(EvictReport { before, after, elapsed: t0.elapsed(), note: (!notes.is_empty()).then(|| notes.join("; ")) })
    }

    fn prefetch(&self, group: &Group) -> Result<PrefetchReport> {
        let t0 = Instant::now();
        let mut total = 0u64;
        let mut notes = Vec::new();
        for pid in procs(group) {
            match madvise_pid(pid, libc::MADV_WILLNEED) {
                Ok(n) => total += n,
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
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => {}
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

/// Every process of a group: all of its scope (daemons a game started, like wineserver, included),
/// or the members found by walking the tree.
fn procs(group: &Group) -> Vec<u32> {
    if let Some(cg) = &group.cgroup
        && let Ok(list) = fs::read_to_string(cg.join("cgroup.procs"))
    {
        return list.lines().filter_map(|l| l.trim().parse().ok()).collect();
    }
    group.members.iter().map(|m| m.key.pid).collect()
}

/// Gives the kernel `advice` about a process's private writable mappings: `MADV_WILLNEED` swaps
/// them back in, `MADV_PAGEOUT` pushes them out to swap.
fn madvise_pid(pid: u32, advice: libc::c_int) -> io::Result<u64> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps"))?;
    let mut iov: Vec<libc::iovec> = Vec::new();
    let mut total = 0u64;
    for line in maps.lines() {
        let mut f = line.split_whitespace();
        let (Some(range), Some(perms), Some(_off), Some(_dev), Some(inode)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        // Anonymous, private, writable: heap, stacks, game allocations. Exactly what reclaim swapped out.
        if inode != "0" || !perms.starts_with("rw") || !perms.ends_with('p') {
            continue;
        }
        let Some((a, b)) = range.split_once('-') else { continue };
        let (Ok(a), Ok(b)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16)) else { continue };
        iov.push(libc::iovec { iov_base: a as *mut libc::c_void, iov_len: b - a });
        total += (b - a) as u64;
    }

    // SAFETY: plain syscall; the returned fd is closed below.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::c_int, 0) };
    if pidfd < 0 {
        return Err(io::Error::last_os_error());
    }
    let pidfd = pidfd as libc::c_int;
    let mut result = Ok(total);
    for chunk in iov.chunks(MAX_IOV) {
        // SAFETY: chunk is a valid iovec array describing the *target's* address space,
        // which the kernel only interprets as advice ranges; nothing is read or written.
        let r = unsafe { libc::syscall(libc::SYS_process_madvise, pidfd, chunk.as_ptr(), chunk.len(), advice, 0u32) };
        if r < 0 {
            result = Err(io::Error::last_os_error());
            break;
        }
    }
    // SAFETY: pidfd is an fd we own.
    unsafe { libc::close(pidfd) };
    result
}
