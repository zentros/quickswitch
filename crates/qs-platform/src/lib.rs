//! The seam between QuickSwitch logic and the operating system (ARCHITECTURE §4).
//!
//! M0 implements the freeze / thaw / evict / prefetch subset. Later milestones add audio, focus,
//! watchers and hibernate to the same trait.

pub use qs_core::*;
use std::path::PathBuf;
use std::time::Duration;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no process matches {0}")]
    NotFound(String),
    #[error("access denied to {what}. {hint}")]
    AccessDenied { what: String, hint: &'static str },
    #[error("refusing to touch {name} (pid {pid}): {reason}")]
    Protected { name: String, pid: u32, reason: &'static str },
    #[error("not supported here: {0}")]
    Unsupported(String),
    #[error("{op} failed: {source}")]
    Os {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn os(op: &'static str, source: std::io::Error) -> Self {
        Error::Os { op, source }
    }
}

/// A game's process tree as QuickSwitch tracks it.
#[derive(Debug, Clone)]
pub struct Group {
    pub root: ProcKey,
    /// Root first. A snapshot: processes can appear or exit at any time.
    pub members: Vec<ProcInfo>,
    /// Linux: the dedicated `qs-*.scope` cgroup, once adopted.
    pub cgroup: Option<PathBuf>,
}

impl Group {
    pub fn root_name(&self) -> &str {
        self.members.first().map(|m| m.name.as_str()).unwrap_or("?")
    }
}

/// Receives freeze bookkeeping so a crash never leaves a game frozen (SPEC R-01).
pub trait FreezeJournal {
    /// Called *before* the freeze syscall.
    fn intent(&mut self, target: &FreezeTarget) -> Result<()>;
    /// The freeze announced by `intent` did not happen.
    fn aborted(&mut self, target: &FreezeTarget) -> Result<()>;
    /// One earlier freeze of `target` was undone.
    fn thawed(&mut self, target: &FreezeTarget) -> Result<()>;
}

/// A journal that records nothing. For tests and dry runs.
pub struct NoJournal;

impl FreezeJournal for NoJournal {
    fn intent(&mut self, _: &FreezeTarget) -> Result<()> {
        Ok(())
    }
    fn aborted(&mut self, _: &FreezeTarget) -> Result<()> {
        Ok(())
    }
    fn thawed(&mut self, _: &FreezeTarget) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct FreezeReport {
    pub frozen: Vec<FreezeTarget>,
    /// Members left running, with the reason.
    pub skipped: Vec<(ProcInfo, String)>,
    pub elapsed: Duration,
}

#[derive(Debug, Default)]
pub struct EvictReport {
    pub before: MemStats,
    pub after: MemStats,
    pub elapsed: Duration,
    pub note: Option<String>,
    /// Stopped early because the game was asked to resume (or the time budget ran out).
    pub cancelled: bool,
}

impl EvictReport {
    /// Bytes that left RAM.
    pub fn moved(&self) -> u64 {
        self.before.resident.saturating_sub(self.after.resident)
    }

    /// True only if most of the game's memory really left RAM. A game that gave up a few
    /// hundred megabytes of many gigabytes is not "on disk".
    pub fn mostly_evicted(&self) -> bool {
        !self.cancelled && self.before.resident > 0 && self.after.resident <= self.before.resident / 4
    }
}

/// Limits for [`ProcessBackend::evict_with`]: memory work must never hold up a resume.
#[derive(Debug, Clone, Copy)]
pub struct EvictOptions<'a> {
    /// Stop as soon as this is set (checked between bounded chunks of work).
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
    /// Give up after this long, whatever is left.
    pub budget: Duration,
    /// At most this many bytes; `None`: as much as the kernel will take.
    pub max_bytes: Option<u64>,
    /// Also page out memory charged outside the game's own cgroup, process by process (Linux
    /// `process_madvise`). Slow and disk-heavy: for the Aggressive preset only.
    pub per_process: bool,
}

impl Default for EvictOptions<'_> {
    fn default() -> Self {
        Self { cancel: None, budget: Duration::from_secs(30), max_bytes: None, per_process: true }
    }
}

impl EvictOptions<'_> {
    pub fn stop(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    }
}

#[derive(Debug, Default)]
pub struct PrefetchReport {
    pub bytes_requested: u64,
    pub elapsed: Duration,
    pub note: Option<String>,
}

pub trait ProcessBackend {
    /// Every process visible to the current user.
    fn list(&self) -> Result<Vec<ProcInfo>>;

    /// `query` is a PID or an executable name (case-insensitive, `.exe` optional).
    fn find(&self, query: &str) -> Result<Vec<ProcInfo>> {
        let all = self.list()?;
        if let Ok(pid) = query.parse::<u32>() {
            return Ok(all.into_iter().filter(|p| p.key.pid == pid).collect());
        }
        let q = query.to_ascii_lowercase();
        let q = q.strip_suffix(".exe").unwrap_or(&q);
        Ok(all
            .into_iter()
            .filter(|p| {
                let n = p.name.to_ascii_lowercase();
                n.strip_suffix(".exe").unwrap_or(&n) == q
            })
            .collect())
    }

    /// `root` and its descendants, root first. Empty if `root` no longer exists.
    fn tree(&self, root: ProcKey) -> Result<Vec<ProcInfo>> {
        Ok(descendants(&self.list()?, root))
    }

    /// Look at a process tree without changing anything.
    fn peek(&self, root: ProcKey) -> Result<Group>;

    /// Take a process tree under QuickSwitch control (Linux: move it into its own cgroup scope).
    fn adopt(&self, root: ProcKey) -> Result<Group>;

    /// Stop every thread in the group. Journals each target before freezing it.
    fn freeze(&self, group: &Group, journal: &mut dyn FreezeJournal) -> Result<FreezeReport>;

    /// The targets `freeze` acts on for this group (used to match journal records on thaw).
    fn group_targets(&self, group: &Group) -> Vec<FreezeTarget>;

    /// Undo one freeze of `target`. `Ok(false)` if it no longer exists.
    fn thaw_target(&self, target: &FreezeTarget) -> Result<bool>;

    /// Push the group's memory out to the pagefile / swap. Call on a frozen group.
    fn evict(&self, group: &Group) -> Result<EvictReport>;

    /// [`ProcessBackend::evict`] within limits: cancellable, time-boxed, optionally partial.
    /// Backends that can't stop half-way ignore the limits.
    fn evict_with(&self, group: &Group, _opts: &EvictOptions<'_>) -> Result<EvictReport> {
        self.evict(group)
    }

    /// Ask the kernel to read evicted memory back in, ahead of thawing.
    fn prefetch(&self, group: &Group) -> Result<PrefetchReport>;

    fn mem_stats(&self, group: &Group) -> Result<MemStats>;
}
