//! One engine at a time. QuickSwitch (tray) and QS Launcher both run the engine; whichever starts
//! last asks the other to hand over, and the other exits leaving its frozen games frozen. The new
//! owner picks them up from the persisted session list and journal.

use qs_ipc::{Conn, Reply, Request, pipe};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;

const ENGINE_MUTEX: &str = r"Local\QuickSwitch-engine";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// True if no other copy of `name` (a per-app mutex name) is running. The mutex is kept for the
/// life of the process.
pub fn single(name: &str) -> bool {
    let w = wide(name);
    // SAFETY: NUL-terminated name; the handle is intentionally never closed.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, w.as_ptr());
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Takes the engine, asking a running owner to hand over. `false` if it didn't let go in time.
pub fn claim(timeout: Duration) -> bool {
    let name = wide(ENGINE_MUTEX);
    let deadline = Instant::now() + timeout;
    let mut asked = false;
    loop {
        // SAFETY: NUL-terminated name. A handle we don't keep is closed right away.
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if !h.is_null() && GetLastError() != ERROR_ALREADY_EXISTS {
                return true; // ours for the life of the process
            }
            if !h.is_null() {
                CloseHandle(h);
            }
        }
        if !asked {
            asked = true;
            if let Ok(f) = pipe::connect(&pipe::name(), Duration::from_secs(2)) {
                let mut c = Conn::new(f);
                let _ = c.send(&Request::Handover);
                let _ = c.recv::<Reply>();
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
