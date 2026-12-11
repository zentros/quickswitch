//! Video memory (VRAM): how much is used in total and by which processes.
//!
//! Freezing a game does not give its video memory back: a frozen game keeps every texture and
//! buffer it allocated. On a 4 GB GPU a second game then runs out and crashes or crawls. This
//! module only *measures*; the engine decides what to warn about.
//!
//! NVIDIA: NVML (`libnvidia-ml.so.1`, shipped with the driver), loaded at run time so nothing
//! needs it to build or start, and with no subprocess. It reports graphics processes' usage on
//! Linux. AMD and Intel: the DRM driver's sysfs totals and per-client `fdinfo` counters.

use std::collections::HashMap;
use std::ffi::{CStr, c_int, c_uint, c_void};
use std::sync::OnceLock;

/// Video memory of one GPU, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuMemory {
    pub used: u64,
    pub total: u64,
    /// Where the numbers come from ("nvml", "amdgpu sysfs").
    pub source: &'static str,
}

impl GpuMemory {
    pub fn free(&self) -> u64 {
        self.total.saturating_sub(self.used)
    }
}

/// The GPU with the most video memory (the one games run on in a hybrid laptop).
pub fn memory() -> Option<GpuMemory> {
    nvml().and_then(Nvml::memory).or_else(drm_memory)
}

/// Video memory held by `pids`, summed, when the driver can say (`None`: it can't).
pub fn used_by(pids: &[u32]) -> Option<u64> {
    if let Some(per) = nvml().and_then(Nvml::per_process) {
        return Some(pids.iter().filter_map(|p| per.get(p)).sum());
    }
    drm_used_by(pids)
}

// ---- NVIDIA (NVML) ----

type Device = *mut c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

/// `nvmlProcessInfo_v2_t`, what the `_v3` process queries fill in.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlProcess {
    pid: c_uint,
    used_gpu_memory: u64,
    gpu_instance_id: c_uint,
    compute_instance_id: c_uint,
}

const NVML_SUCCESS: c_int = 0;
const NVML_ERROR_INSUFFICIENT_SIZE: c_int = 7;
/// NVML's "not available" value for a process's memory.
const NOT_AVAILABLE: u64 = u64::MAX;

struct Nvml {
    devices: Vec<usize>,
    get_memory: unsafe extern "C" fn(Device, *mut NvmlMemory) -> c_int,
    graphics: unsafe extern "C" fn(Device, *mut c_uint, *mut NvmlProcess) -> c_int,
    compute: unsafe extern "C" fn(Device, *mut c_uint, *mut NvmlProcess) -> c_int,
}

fn nvml() -> Option<&'static Nvml> {
    static NVML: OnceLock<Option<Nvml>> = OnceLock::new();
    NVML.get_or_init(Nvml::load).as_ref()
}

/// Looks up `name` in `lib`.
///
/// # Safety
/// `T` must be the function pointer type the symbol really has.
unsafe fn sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: lib is a handle from dlopen; name is NUL-terminated.
    let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
    // SAFETY: the caller promises T is this symbol's function pointer type (pointer-sized).
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
}

impl Nvml {
    fn load() -> Option<Nvml> {
        // SAFETY: dlopen with a NUL-terminated name; the library stays loaded for the process's life.
        let lib = unsafe { libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            return None;
        }
        // SAFETY: the types below are NVML's documented signatures for these symbols.
        unsafe {
            let init: unsafe extern "C" fn() -> c_int = sym(lib, c"nvmlInit_v2")?;
            let count: unsafe extern "C" fn(*mut c_uint) -> c_int = sym(lib, c"nvmlDeviceGetCount_v2")?;
            let by_index: unsafe extern "C" fn(c_uint, *mut Device) -> c_int =
                sym(lib, c"nvmlDeviceGetHandleByIndex_v2")?;
            if init() != NVML_SUCCESS {
                return None;
            }
            let mut n: c_uint = 0;
            if count(&mut n) != NVML_SUCCESS {
                return None;
            }
            let devices = (0..n)
                .filter_map(|i| {
                    let mut d: Device = std::ptr::null_mut();
                    (by_index(i, &mut d) == NVML_SUCCESS).then_some(d as usize)
                })
                .collect();
            Some(Nvml {
                devices,
                get_memory: sym(lib, c"nvmlDeviceGetMemoryInfo")?,
                graphics: sym(lib, c"nvmlDeviceGetGraphicsRunningProcesses_v3")?,
                compute: sym(lib, c"nvmlDeviceGetComputeRunningProcesses_v3")?,
            })
        }
    }

    fn memory(&self) -> Option<GpuMemory> {
        self.devices
            .iter()
            .filter_map(|&d| {
                let mut m = NvmlMemory::default();
                // SAFETY: d is a handle NVML gave us; m is a valid out pointer.
                (unsafe { (self.get_memory)(d as Device, &mut m) } == NVML_SUCCESS).then_some(m)
            })
            .max_by_key(|m| m.total)
            .map(|m| GpuMemory { used: m.used, total: m.total, source: "nvml" })
    }

    /// Bytes per process on each GPU, summed across GPUs. A process with both graphics and
    /// compute contexts (`C+G` in nvidia-smi, e.g. DLSS/PhysX games) is in both lists with the
    /// same total, so it counts once per GPU.
    fn per_process(&self) -> Option<HashMap<u32, u64>> {
        let mut out: HashMap<u32, u64> = HashMap::new();
        let mut any = false;
        for &d in &self.devices {
            let mut on_device: HashMap<u32, u64> = HashMap::new();
            for query in [self.graphics, self.compute] {
                let mut list = vec![NvmlProcess::default(); 64];
                let mut n = list.len() as c_uint;
                // SAFETY: list has room for n entries; NVML writes at most n and updates n.
                let mut r = unsafe { query(d as Device, &mut n, list.as_mut_ptr()) };
                if r == NVML_ERROR_INSUFFICIENT_SIZE {
                    list = vec![NvmlProcess::default(); n as usize + 16];
                    n = list.len() as c_uint;
                    // SAFETY: as above, with the size NVML asked for.
                    r = unsafe { query(d as Device, &mut n, list.as_mut_ptr()) };
                }
                if r != NVML_SUCCESS {
                    continue;
                }
                any = true;
                for p in &list[..(n as usize).min(list.len())] {
                    if p.used_gpu_memory != NOT_AVAILABLE {
                        let e = on_device.entry(p.pid).or_default();
                        *e = (*e).max(p.used_gpu_memory);
                    }
                }
            }
            for (pid, bytes) in on_device {
                *out.entry(pid).or_default() += bytes;
            }
        }
        any.then_some(out)
    }
}

// ---- AMD / Intel (DRM) ----

fn read_u64(p: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

fn drm_memory() -> Option<GpuMemory> {
    let mut best: Option<GpuMemory> = None;
    for e in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let dev = e.path().join("device");
        let (Some(used), Some(total)) = (read_u64(&dev.join("mem_info_vram_used")), read_u64(&dev.join("mem_info_vram_total")))
        else {
            continue;
        };
        if best.is_none_or(|b| total > b.total) {
            best = Some(GpuMemory { used, total, source: "amdgpu sysfs" });
        }
    }
    best
}

/// Sums the VRAM counters DRM drivers publish per client in `/proc/<pid>/fdinfo` (each client
/// once, though a process may hold several fds to it).
fn drm_used_by(pids: &[u32]) -> Option<u64> {
    let mut seen = std::collections::HashSet::new();
    let mut total = 0u64;
    let mut any = false;
    for pid in pids {
        let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/fdinfo")) else { continue };
        for e in rd.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let Some(client) = field(&text, "drm-client-id:") else { continue };
            if !seen.insert((field(&text, "drm-pdev:").unwrap_or_default().to_string(), client.to_string())) {
                continue;
            }
            for key in ["drm-memory-vram:", "drm-resident-vram0:"] {
                if let Some(v) = field(&text, key) {
                    any = true;
                    total += kib_value(v);
                }
            }
        }
    }
    any.then_some(total)
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key)).map(str::trim)
}

/// `"1234 KiB"` → bytes (DRM fdinfo uses KiB or MiB units, or plain bytes).
fn kib_value(v: &str) -> u64 {
    let mut it = v.split_whitespace();
    let n: u64 = it.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    match it.next() {
        Some("KiB") => n << 10,
        Some("MiB") => n << 20,
        Some("GiB") => n << 30,
        _ => n,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(kib_value("1024 KiB"), 1 << 20);
        assert_eq!(kib_value("3 MiB"), 3 << 20);
        assert_eq!(kib_value("17"), 17);
    }

    #[test]
    fn reads_whatever_this_machine_has() {
        // No GPU, no driver: None, never a panic. With one: total above used.
        if let Some(m) = memory() {
            eprintln!("gpu: {m:?}");
            assert!(m.total >= m.used && m.total > 0);
        }
        let _ = used_by(&[std::process::id()]);
    }
}
