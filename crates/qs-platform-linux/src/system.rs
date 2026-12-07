//! Memory, screenshots and power on Linux.

use crate::desktop::WindowId;
use qs_platform::{Error, Result};
use std::process::Command;

/// RAM and commit (RAM + swap) usage of the whole system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryStatus {
    /// Percent of physical memory in use.
    pub load_pct: u32,
    pub total_phys: u64,
    pub avail_phys: u64,
    /// RAM + swap: what programs can use before the system runs out.
    pub commit_limit: u64,
    pub commit_avail: u64,
}

impl MemoryStatus {
    pub fn commit_used_pct(&self) -> u32 {
        if self.commit_limit == 0 {
            return 0;
        }
        (100 - self.commit_avail.saturating_mul(100) / self.commit_limit) as u32
    }
}

fn meminfo(text: &str, key: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kib| kib * 1024)
}

/// From `/proc/meminfo`.
pub fn memory_status() -> MemoryStatus {
    let Ok(t) = std::fs::read_to_string("/proc/meminfo") else { return MemoryStatus::default() };
    let (total, avail) = (meminfo(&t, "MemTotal"), meminfo(&t, "MemAvailable"));
    let (swap, swap_free) = (meminfo(&t, "SwapTotal"), meminfo(&t, "SwapFree"));
    MemoryStatus {
        load_pct: (avail * 100).checked_div(total).map_or(0, |avail_pct| (100 - avail_pct) as u32),
        total_phys: total,
        avail_phys: avail,
        commit_limit: total + swap,
        commit_avail: avail + swap_free,
    }
}

/// A picture of a window's contents, RGBA, top row first.
#[derive(Clone)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A rectangle on screen, with the Windows `RECT` field names the engine uses.
#[allow(clippy::upper_case_acronyms)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Phase 4 (gamescope knows where windows are).
pub fn client_rect_on_screen(_w: WindowId) -> Option<RECT> {
    None
}

/// A window's pixels (the Guide panel and Quick Resume show a game's last frame).
pub fn capture_window(w: WindowId) -> Option<Shot> {
    let (width, height, rgba) = crate::x11::x()?.capture(w as u32)?;
    Some(Shot { width, height, rgba })
}

/// Under gamescope every game is full screen.
pub fn covers_monitor(_w: WindowId) -> bool {
    true
}

/// Sleep and wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    Suspend,
    Resume,
}

/// Phase 7: logind's `PrepareForSleep` signal.
pub fn on_power_events(_handler: impl Fn(PowerEvent) + Send + Sync + 'static) -> Result<()> {
    Err(Error::Unsupported("sleep events on Linux come in a later update".into()))
}

/// The kernel offers suspend-to-disk.
pub fn hibernate_available() -> bool {
    std::fs::read_to_string("/sys/power/state").is_ok_and(|s| s.split_whitespace().any(|w| w == "disk"))
}

/// Bytes `exe` (a process name such as `steam`) has written since it started, from `/proc`.
pub fn bytes_written_by(exe: &str) -> Option<u64> {
    let exe = exe.trim_end_matches(".exe");
    let mut total = None;
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Some(p) = crate::read_stat(pid) else { continue };
        if p.name != exe {
            continue;
        }
        let io = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
        let n = io.lines().find_map(|l| l.strip_prefix("write_bytes:")).and_then(|v| v.trim().parse::<u64>().ok());
        total = Some(total.unwrap_or(0) + n.unwrap_or(0));
    }
    total
}

fn systemctl(verb: &str) -> Result<()> {
    let ok = Command::new("systemctl").arg(verb).status().map_err(|e| Error::os("systemctl", e))?.success();
    if ok { Ok(()) } else { Err(Error::Other(format!("systemctl {verb} failed"))) }
}

/// Puts the PC to sleep.
pub fn sleep(_window: isize) -> Result<()> {
    systemctl("suspend")
}

/// Hibernates.
pub fn hibernate() -> Result<()> {
    systemctl("hibernate")
}
