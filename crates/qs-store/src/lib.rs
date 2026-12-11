//! Append-only freeze journal (SPEC R-01/R-02, ARCHITECTURE §5.3).
//!
//! Every freeze is recorded and fsync'd *before* the freeze syscall, and every thaw after it.
//! Replaying the journal tells us exactly what is still frozen, so `qs panic` can undo it even
//! after a crash. M0 uses JSON lines for easy inspection; M1 switches to fixed binary records.

pub mod games;
pub mod settings;

pub use games::{Compat, GameOptions, GamePrefs};
pub use settings::{MemoryMode, SessionRecord, SessionStore, Settings, VramGuard};

use qs_platform::{FreezeJournal, FreezeTarget, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE_NAME: &str = "journal.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Intent,
    Aborted,
    Thawed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub ts_ms: u64,
    pub op: Op,
    pub target: FreezeTarget,
}

/// A target that is still frozen according to the journal.
#[derive(Debug, Clone)]
pub struct Outstanding {
    pub target: FreezeTarget,
    /// How many freezes have not been undone (Windows suspend counts stack).
    pub count: u32,
    pub since_ms: u64,
}

pub struct Journal {
    path: PathBuf,
    file: File,
}

/// `$QS_STATE_DIR`, else `%LOCALAPPDATA%\QuickSwitch\data` / `$XDG_STATE_HOME/quickswitch`.
pub fn default_state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("QS_STATE_DIR") {
        return PathBuf::from(dir);
    }
    let dirs = directories::ProjectDirs::from("", "", "QuickSwitch").expect("no home directory for this user");
    dirs.state_dir().unwrap_or(dirs.data_local_dir()).to_path_buf()
}

impl Journal {
    pub fn open_default() -> Result<Self> {
        Self::open_in(&default_state_dir())
    }

    pub fn open_in(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).map_err(|e| qs_platform::Error::os("create state dir", e))?;
        let path = dir.join(FILE_NAME);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| qs_platform::Error::os("open journal", e))?;
        Ok(Self { path, file })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn append(&mut self, op: Op, target: &FreezeTarget) -> Result<()> {
        let ts_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let mut line = serde_json::to_string(&Record { ts_ms, op, target: target.clone() })
            .map_err(|e| qs_platform::Error::Other(e.to_string()))?;
        line.push('\n');
        // One write per record: O_APPEND makes it atomic for lines this short.
        self.file.write_all(line.as_bytes()).map_err(|e| qs_platform::Error::os("write journal", e))?;
        if op == Op::Intent {
            // Must be durable before the freeze happens.
            self.file.sync_data().map_err(|e| qs_platform::Error::os("sync journal", e))?;
        }
        Ok(())
    }

    /// All records. Torn or corrupt lines (e.g. power loss mid-write) are skipped.
    pub fn records(&self) -> Result<Vec<Record>> {
        let f = File::open(&self.path).map_err(|e| qs_platform::Error::os("read journal", e))?;
        Ok(BufReader::new(f).lines().map_while(|l| l.ok()).filter_map(|l| serde_json::from_str(&l).ok()).collect())
    }

    pub fn outstanding(&self) -> Result<Vec<Outstanding>> {
        Ok(outstanding(&self.records()?))
    }

    /// How many unmatched freezes `target` has.
    pub fn count_for(&self, target: &FreezeTarget) -> Result<u32> {
        let id = target.id();
        Ok(self.outstanding()?.into_iter().find(|o| o.target.id() == id).map_or(0, |o| o.count))
    }

    /// Drop history once nothing is frozen, so the file stays small.
    pub fn compact_if_idle(&mut self) -> Result<bool> {
        if !self.outstanding()?.is_empty() {
            return Ok(false);
        }
        // An append-only handle may not truncate on Windows, so use a separate write handle.
        OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&self.path)
            .map_err(|e| qs_platform::Error::os("truncate journal", e))?;
        Ok(true)
    }
}

/// Pure replay: intents minus aborts minus thaws, per target.
pub fn outstanding(records: &[Record]) -> Vec<Outstanding> {
    let mut map: BTreeMap<String, Outstanding> = BTreeMap::new();
    for r in records {
        let e = map.entry(r.target.id()).or_insert_with(|| Outstanding {
            target: r.target.clone(),
            count: 0,
            since_ms: r.ts_ms,
        });
        match r.op {
            Op::Intent => {
                if e.count == 0 {
                    e.since_ms = r.ts_ms;
                }
                e.count += 1;
            }
            Op::Aborted | Op::Thawed => e.count = e.count.saturating_sub(1),
        }
    }
    map.into_values().filter(|o| o.count > 0).collect()
}

impl FreezeJournal for Journal {
    fn intent(&mut self, t: &FreezeTarget) -> Result<()> {
        self.append(Op::Intent, t)
    }
    fn aborted(&mut self, t: &FreezeTarget) -> Result<()> {
        self.append(Op::Aborted, t)
    }
    fn thawed(&mut self, t: &FreezeTarget) -> Result<()> {
        self.append(Op::Thawed, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qs_platform::ProcKey;

    fn t(pid: u32) -> FreezeTarget {
        FreezeTarget::Process { key: ProcKey { pid, start_time: 1 }, name: format!("g{pid}") }
    }

    #[test]
    fn replay_matches_intents_and_thaws() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = Journal::open_in(dir.path()).unwrap();
        j.intent(&t(1)).unwrap();
        j.intent(&t(2)).unwrap();
        j.aborted(&t(2)).unwrap();
        j.intent(&t(1)).unwrap();
        j.thawed(&t(1)).unwrap();
        let out = j.outstanding().unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].target, t(1));
        assert_eq!(out[0].count, 1);
        assert!(!j.compact_if_idle().unwrap());
        j.thawed(&t(1)).unwrap();
        assert!(j.compact_if_idle().unwrap());
        assert!(j.records().unwrap().is_empty());
    }

    #[test]
    fn survives_torn_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = Journal::open_in(dir.path()).unwrap();
        j.intent(&t(5)).unwrap();
        drop(j);
        let mut f = OpenOptions::new().append(true).open(dir.path().join(FILE_NAME)).unwrap();
        f.write_all(b"{\"ts_ms\":1,\"op\":\"tha").unwrap();
        let j = Journal::open_in(dir.path()).unwrap();
        assert_eq!(j.outstanding().unwrap().len(), 1);
    }
}
