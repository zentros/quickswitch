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

    /// Ask the kernel to read evicted memory back in, ahead of thawing.
    fn prefetch(&self, group: &Group) -> Result<PrefetchReport>;

    fn mem_stats(&self, group: &Group) -> Result<MemStats>;
}
