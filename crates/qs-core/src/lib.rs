//! QuickSwitch domain types.
//!
//! This crate is pure: no I/O, no OS calls. Everything here is unit-testable on any platform.

pub mod chord;
pub mod deny;
pub mod state;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

/// Stable identity of a process. The start time defeats PID reuse.
///
/// `start_time` is platform-specific but monotonic per platform: a FILETIME (100 ns units) on
/// Windows, clock ticks since boot on Linux. `0` means "unknown" (we could not query it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcKey {
    pub pid: u32,
    pub start_time: u64,
}

impl fmt::Display for ProcKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.pid)
    }
}

/// A process as seen in a process listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub key: ProcKey,
    pub ppid: u32,
    pub name: String,
}

/// Something QuickSwitch froze and must be able to thaw again, even after a crash.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FreezeTarget {
    /// A single process (Windows: one `NtSuspendProcess` call, suspend counts stack).
    Process { key: ProcKey, name: String },
    /// A whole cgroup v2 (Linux: `cgroup.freeze`). Path is absolute.
    Cgroup { path: PathBuf },
}

impl FreezeTarget {
    /// Identity used to match freeze and thaw records (ignores the display name).
    pub fn id(&self) -> String {
        match self {
            FreezeTarget::Process { key, .. } => format!("p:{}:{}", key.pid, key.start_time),
            FreezeTarget::Cgroup { path } => format!("c:{}", path.display()),
        }
    }
}

impl fmt::Display for FreezeTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FreezeTarget::Process { key, name } => write!(f, "{name} (pid {})", key.pid),
            FreezeTarget::Cgroup { path } => write!(f, "cgroup {}", path.display()),
        }
    }
}

/// Memory held by a group of processes, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemStats {
    /// Bytes currently in RAM (working set / cgroup memory.current).
    pub resident: u64,
    /// Private (non-shared) committed / anonymous bytes.
    pub private: u64,
    /// Bytes in swap, when the platform can tell us.
    pub swapped: Option<u64>,
}

impl std::ops::AddAssign for MemStats {
    fn add_assign(&mut self, o: Self) {
        self.resident += o.resident;
        self.private += o.private;
        self.swapped = match (self.swapped, o.swapped) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
}

/// Returns `root` and all of its descendants found in `all`, root first, breadth-first.
///
/// A child is only accepted if it started no earlier than its parent. This guards against a
/// stale parent PID that was reused by an unrelated, newer process.
pub fn descendants(all: &[ProcInfo], root: ProcKey) -> Vec<ProcInfo> {
    let Some(root_info) = all.iter().find(|p| p.key == root) else {
        return Vec::new();
    };
    let mut children: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
    for p in all {
        if p.key.pid != p.ppid {
            children.entry(p.ppid).or_default().push(p);
        }
    }
    let mut out = vec![root_info.clone()];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i].key;
        if let Some(kids) = children.get(&parent.pid) {
            for kid in kids {
                let plausible = parent.start_time == 0 || kid.key.start_time >= parent.start_time;
                if plausible && !out.iter().any(|o| o.key == kid.key) {
                    out.push((*kid).clone());
                }
            }
        }
        i += 1;
    }
    out
}

/// Formats a byte count for humans, e.g. `1.5 GiB`.
pub fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{b} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, start: u64) -> ProcInfo {
        ProcInfo { key: ProcKey { pid, start_time: start }, ppid, name: format!("p{pid}") }
    }

    #[test]
    fn walks_tree_breadth_first() {
        let all = vec![p(1, 0, 1), p(10, 1, 5), p(11, 10, 6), p(12, 10, 7), p(20, 1, 8), p(13, 11, 9)];
        let pids: Vec<u32> = descendants(&all, all[1].key).iter().map(|p| p.key.pid).collect();
        assert_eq!(pids, vec![10, 11, 12, 13]);
    }

    #[test]
    fn rejects_children_older_than_parent() {
        // 30's parent pid 10 was reused: 30 started before the current pid 10.
        let all = vec![p(10, 1, 100), p(30, 10, 50), p(31, 10, 150)];
        let pids: Vec<u32> = descendants(&all, all[0].key).iter().map(|p| p.key.pid).collect();
        assert_eq!(pids, vec![10, 31]);
    }

    #[test]
    fn missing_root_is_empty() {
        let all = vec![p(10, 1, 100)];
        assert!(descendants(&all, ProcKey { pid: 10, start_time: 99 }).is_empty());
    }

    #[test]
    fn self_parented_process_does_not_loop() {
        let all = vec![p(0, 0, 0), p(4, 0, 0)];
        assert_eq!(descendants(&all, all[0].key).len(), 2);
    }

    #[test]
    fn target_ids_ignore_names() {
        let k = ProcKey { pid: 7, start_time: 9 };
        let a = FreezeTarget::Process { key: k, name: "a".into() };
        let b = FreezeTarget::Process { key: k, name: "b".into() };
        assert_eq!(a.id(), b.id());
    }

    #[test]
    fn human_bytes_formats() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }
}
