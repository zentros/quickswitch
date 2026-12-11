//! Windows backend (ARCHITECTURE §4.1).
//!
//! Handle rights are kept to the minimum (SPEC R-04): we never ask for `PROCESS_VM_READ`,
//! `PROCESS_VM_WRITE` or `PROCESS_CREATE_THREAD`, and never inject anything.
#![cfg(windows)]

pub mod audio;
pub mod battery;
pub mod desktop;
pub mod display;
pub mod gamepad;
pub mod pointer;
pub mod shell;
pub mod system;

use qs_core::deny;
use qs_platform::*;
use std::collections::HashSet;
use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, PrefetchVirtualMemory,
    SetProcessWorkingSetSizeEx, VirtualQueryEx, WIN32_MEMORY_RANGE_ENTRY,
};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, MEMORY_PRIORITY, MEMORY_PRIORITY_INFORMATION,
    MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SUSPEND_RESUME,
    PROCESS_VM_OPERATION, ProcessMemoryPriority, SetProcessInformation,
};

// ntdll exports used by Process Explorer and Resource Monitor for 20+ years. Not in the Win32
// metadata, so declared here. Suspends every thread of the process in one kernel call, which
// avoids the race of enumerating threads while new ones start.
windows_link::link!("ntdll.dll" "system" fn NtSuspendProcess(processhandle: HANDLE) -> i32);
windows_link::link!("ntdll.dll" "system" fn NtResumeProcess(processhandle: HANDLE) -> i32);

const ELEVATION_HINT: &str =
    "If the game runs as administrator, run qs from an elevated terminal too (the M1 broker removes this need).";
/// How often `freeze` re-walks the tree to catch processes spawned while freezing.
const FREEZE_ROUNDS: usize = 8;
/// `PrefetchVirtualMemory` entries per call.
const PREFETCH_BATCH: usize = 512;

/// A process handle that is closed on drop.
pub(crate) struct Handle(pub(crate) HANDLE);

// SAFETY: kernel handles may be used and closed from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above; all operations on them are thread-safe kernel calls.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: self.0 came from a successful OpenProcess and is closed exactly once.
        unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn last_error() -> io::Error {
    io::Error::last_os_error()
}

fn filetime_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

pub(crate) fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<Handle> {
    // SAFETY: plain FFI call; a null return is handled below.
    let h = unsafe { OpenProcess(access, 0, pid) };
    if !h.is_null() {
        return Ok(Handle(h));
    }
    // SAFETY: reads the calling thread's last-error value.
    match unsafe { GetLastError() } {
        ERROR_ACCESS_DENIED => Err(Error::AccessDenied { what: format!("pid {pid}"), hint: ELEVATION_HINT }),
        ERROR_INVALID_PARAMETER => Err(Error::NotFound(format!("pid {pid}"))),
        _ => Err(Error::os("OpenProcess", last_error())),
    }
}

fn start_time_of(h: &Handle) -> Result<u64> {
    // SAFETY: FILETIME is plain old data; all-zero is a valid value.
    let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = unsafe { zeroed() };
    // SAFETY: h is a live process handle with at least QUERY_LIMITED_INFORMATION; out-pointers are valid.
    if unsafe { GetProcessTimes(h.0, &mut c, &mut e, &mut k, &mut u) } == 0 {
        return Err(Error::os("GetProcessTimes", last_error()));
    }
    Ok(filetime_u64(c))
}

/// Opens `key` and verifies it is still the same process (not a reused PID).
pub(crate) fn open_key(key: ProcKey, access: PROCESS_ACCESS_RIGHTS) -> Result<Handle> {
    let h = open(key.pid, access | PROCESS_QUERY_LIMITED_INFORMATION)?;
    if key.start_time != 0 && start_time_of(&h)? != key.start_time {
        return Err(Error::NotFound(format!("pid {} (exited; the PID now belongs to another process)", key.pid)));
    }
    Ok(h)
}

fn set_memory_priority(h: &Handle, prio: MEMORY_PRIORITY) -> Result<()> {
    let info = MEMORY_PRIORITY_INFORMATION { MemoryPriority: prio };
    // SAFETY: info outlives the call and its size is passed correctly.
    let ok = unsafe {
        SetProcessInformation(
            h.0,
            ProcessMemoryPriority,
            (&info as *const MEMORY_PRIORITY_INFORMATION).cast::<c_void>(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    };
    if ok == 0 { Err(Error::os("SetProcessInformation(MemoryPriority)", last_error())) } else { Ok(()) }
}

fn process_mem(key: ProcKey) -> Result<MemStats> {
    let h = open_key(key, PROCESS_QUERY_LIMITED_INFORMATION)?;
    // SAFETY: plain old data; zero is valid.
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: c is a PROCESS_MEMORY_COUNTERS_EX, which starts with PROCESS_MEMORY_COUNTERS; cb says so.
    let ok = unsafe {
        GetProcessMemoryInfo(h.0, (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb)
    };
    if ok == 0 {
        return Err(Error::os("GetProcessMemoryInfo", last_error()));
    }
    Ok(MemStats { resident: c.WorkingSetSize as u64, private: c.PrivateUsage as u64, swapped: None })
}

/// The process backend under its cross-platform name.
pub type Backend = WindowsBackend;

#[derive(Default)]
pub struct WindowsBackend {
    _private: (),
}

impl WindowsBackend {
    pub fn new() -> Self {
        Self::default()
    }

    fn suspend(&self, key: ProcKey) -> Result<()> {
        let h = open_key(key, PROCESS_SUSPEND_RESUME)?;
        // SAFETY: h has PROCESS_SUSPEND_RESUME.
        let status = unsafe { NtSuspendProcess(h.0) };
        if status < 0 {
            return Err(Error::Other(format!("NtSuspendProcess(pid {}) returned NTSTATUS {status:#x}", key.pid)));
        }
        Ok(())
    }

    /// The group rooted at `root`, plus the trees of `extra` PIDs (e.g. everything in the game's Job,
    /// which includes children whose launcher already exited).
    pub fn group_with(&self, root: ProcKey, extra: &[u32]) -> Result<Group> {
        let all = self.list()?;
        let mut members = descendants(&all, root);
        self.check_root(root, &members)?;
        for &pid in extra {
            if let Some(p) = all.iter().find(|p| p.key.pid == pid) {
                for m in descendants(&all, p.key) {
                    if !members.iter().any(|x| x.key == m.key) {
                        members.push(m);
                    }
                }
            }
        }
        Ok(Group { root, members, cgroup: None })
    }

    /// The `ProcKey` of a live PID.
    pub fn key_of(&self, pid: u32) -> Result<ProcKey> {
        let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        Ok(ProcKey { pid, start_time: start_time_of(&h)? })
    }

    /// True if `key` still names a running process.
    pub fn alive(&self, key: ProcKey) -> bool {
        // An exited process stays openable while anyone holds a handle to it, so check the exit code.
        const STILL_ACTIVE: u32 = 259;
        let Ok(h) = open_key(key, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let mut code = 0u32;
        // SAFETY: h is a live handle with QUERY_LIMITED_INFORMATION.
        unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE }
    }

    fn check_root(&self, root: ProcKey, members: &[ProcInfo]) -> Result<()> {
        let Some(r) = members.first() else {
            return Err(Error::NotFound(format!("pid {}", root.pid)));
        };
        // SAFETY: trivial FFI call.
        let own = unsafe { GetCurrentProcessId() };
        if let Some(reason) = deny::protected(&r.name, r.key.pid, own) {
            return Err(Error::Protected { name: r.name.clone(), pid: r.key.pid, reason });
        }
        Ok(())
    }
}

impl ProcessBackend for WindowsBackend {
    fn list(&self) -> Result<Vec<ProcInfo>> {
        // SAFETY: plain FFI call; the result is checked.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return Err(Error::os("CreateToolhelp32Snapshot", last_error()));
        }
        let snap = Handle(snap);
        let mut out = Vec::with_capacity(512);
        // SAFETY: plain old data; dwSize is set as the API requires.
        let mut e: PROCESSENTRY32W = unsafe { zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: snap is a valid snapshot handle; e is a correctly sized entry.
        let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            let pid = e.th32ProcessID;
            // Unknown (0) when we may not query the process, e.g. protected or another user's.
            let start_time = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).and_then(|h| start_time_of(&h)).unwrap_or(0);
            out.push(ProcInfo { key: ProcKey { pid, start_time }, ppid: e.th32ParentProcessID, name });
            // SAFETY: as above.
            more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
        }
        Ok(out)
    }

    fn peek(&self, root: ProcKey) -> Result<Group> {
        let members = self.tree(root)?;
        self.check_root(root, &members)?;
        Ok(Group { root, members, cgroup: None })
    }

    fn adopt(&self, root: ProcKey) -> Result<Group> {
        // M1 assigns the tree to a Job Object here so children are tracked by the kernel.
        self.peek(root)
    }

    fn freeze(&self, group: &Group, journal: &mut dyn FreezeJournal) -> Result<FreezeReport> {
        let t0 = Instant::now();
        // SAFETY: trivial FFI call.
        let own = unsafe { GetCurrentProcessId() };
        let mut report = FreezeReport::default();
        let mut seen: HashSet<ProcKey> = HashSet::new();

        for round in 0..FREEZE_ROUNDS {
            let members = if round == 0 { group.members.clone() } else { self.tree(group.root)? };
            let mut found_new = false;
            for m in members {
                if !seen.insert(m.key) {
                    continue;
                }
                found_new = true;
                if let Some(reason) = deny::protected(&m.name, m.key.pid, own) {
                    report.skipped.push((m, reason.to_string()));
                    continue;
                }
                let target = FreezeTarget::Process { key: m.key, name: m.name.clone() };
                journal.intent(&target)?;
                match self.suspend(m.key) {
                    Ok(()) => report.frozen.push(target),
                    Err(e) => {
                        journal.aborted(&target)?;
                        if m.key == group.root {
                            // Never leave a half-frozen game behind.
                            for f in report.frozen.drain(..) {
                                if self.thaw_target(&f).is_ok() {
                                    journal.thawed(&f)?;
                                }
                            }
                            return Err(e);
                        }
                        report.skipped.push((m, e.to_string()));
                    }
                }
            }
            if !found_new {
                break;
            }
        }
        report.elapsed = t0.elapsed();
        Ok(report)
    }

    fn group_targets(&self, group: &Group) -> Vec<FreezeTarget> {
        group.members.iter().map(|m| FreezeTarget::Process { key: m.key, name: m.name.clone() }).collect()
    }

    fn thaw_target(&self, target: &FreezeTarget) -> Result<bool> {
        let FreezeTarget::Process { key, .. } = target else {
            return Ok(false);
        };
        let h = match open_key(*key, PROCESS_SUSPEND_RESUME | PROCESS_SET_INFORMATION) {
            Ok(h) => h,
            Err(Error::NotFound(_)) => return Ok(false),
            Err(e) => return Err(e),
        };
        // SAFETY: h has PROCESS_SUSPEND_RESUME.
        let status = unsafe { NtResumeProcess(h.0) };
        if status < 0 {
            return Err(Error::Other(format!("NtResumeProcess(pid {}) returned NTSTATUS {status:#x}", key.pid)));
        }
        // Undo the low priority evict() may have set. Harmless if it never did.
        let _ = set_memory_priority(&h, MEMORY_PRIORITY_NORMAL);
        Ok(true)
    }

    fn evict(&self, group: &Group) -> Result<EvictReport> {
        let t0 = Instant::now();
        let before = self.mem_stats(group)?;
        let mut failures = Vec::new();
        for m in &group.members {
            let r = open_key(m.key, PROCESS_SET_QUOTA | PROCESS_SET_INFORMATION).and_then(|h| {
                // Lower priority first so the memory manager reclaims these pages before anyone else's.
                set_memory_priority(&h, MEMORY_PRIORITY_VERY_LOW)?;
                // SAFETY: h has PROCESS_SET_QUOTA. (-1, -1) means "empty the working set".
                if unsafe { SetProcessWorkingSetSizeEx(h.0, usize::MAX, usize::MAX, 0) } == 0 {
                    return Err(Error::os("SetProcessWorkingSetSizeEx", last_error()));
                }
                Ok(())
            });
            if let Err(e) = r {
                failures.push(format!("{} ({}): {e}", m.name, m.key.pid));
            }
        }
        let after = self.mem_stats(group)?;
        Ok(EvictReport {
            before,
            after,
            elapsed: t0.elapsed(),
            note: (!failures.is_empty()).then(|| format!("not evicted: {}", failures.join("; "))),
            cancelled: false,
        })
    }

    fn prefetch(&self, group: &Group) -> Result<PrefetchReport> {
        let t0 = Instant::now();
        let mut total = 0u64;
        let mut failures = Vec::new();
        for m in &group.members {
            let r =
                open_key(m.key, PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA | PROCESS_VM_OPERATION).and_then(|h| {
                    let ranges = committed_private_ranges(&h);
                    for chunk in ranges.chunks(PREFETCH_BATCH) {
                        // SAFETY: chunk points to valid entries for the duration of the call.
                        if unsafe { PrefetchVirtualMemory(h.0, chunk.len(), chunk.as_ptr(), 0) } == 0 {
                            return Err(Error::os("PrefetchVirtualMemory", last_error()));
                        }
                        total += chunk.iter().map(|r| r.NumberOfBytes as u64).sum::<u64>();
                    }
                    Ok(())
                });
            if let Err(e) = r {
                failures.push(format!("{} ({}): {e}", m.name, m.key.pid));
            }
        }
        Ok(PrefetchReport {
            bytes_requested: total,
            elapsed: t0.elapsed(),
            note: (!failures.is_empty()).then(|| format!("not prefetched: {}", failures.join("; "))),
        })
    }

    fn mem_stats(&self, group: &Group) -> Result<MemStats> {
        let mut total = MemStats::default();
        for m in &group.members {
            match process_mem(m.key) {
                Ok(s) => total += s,
                Err(Error::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }
}

/// Committed, accessible private regions: the pages that eviction sends to the pagefile.
fn committed_private_ranges(h: &Handle) -> Vec<WIN32_MEMORY_RANGE_ENTRY> {
    let mut out = Vec::new();
    let mut addr: usize = 0;
    loop {
        // SAFETY: plain old data.
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { zeroed() };
        // SAFETY: h has PROCESS_QUERY_INFORMATION; mbi is correctly sized.
        let n = unsafe { VirtualQueryEx(h.0, addr as *const c_void, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if n == 0 {
            break;
        }
        let usable = mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0;
        if mbi.State == MEM_COMMIT && mbi.Type == MEM_PRIVATE && usable {
            out.push(WIN32_MEMORY_RANGE_ENTRY { VirtualAddress: mbi.BaseAddress, NumberOfBytes: mbi.RegionSize });
        }
        let next = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
        if next <= addr {
            break;
        }
        addr = next;
    }
    out
}
