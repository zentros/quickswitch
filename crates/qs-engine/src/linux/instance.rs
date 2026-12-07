//! One engine at a time (see the Windows version for the handover protocol). On Linux each name
//! is an exclusive `flock` on a file in the user's runtime folder, held for the life of the
//! process; the kernel drops it when the process exits, even on a crash.

use qs_ipc::{Conn, Reply, Request, pipe};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const ENGINE_LOCK: &str = "QuickSwitch-engine";

fn lock_path(name: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    dir.join(format!("{file}.lock"))
}

/// Takes the lock `name` for the rest of the process's life; `false` if another process has it.
fn try_lock(name: &str) -> bool {
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lock_path(name)) else {
        return true; // can't tell: don't block the app from starting
    };
    // SAFETY: flock on a file descriptor we own.
    let ok = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if ok {
        std::mem::forget(f); // keep the descriptor (and the lock) open
    }
    ok
}

/// True if no other copy of `name` (a per-app name) is running.
pub fn single(name: &str) -> bool {
    try_lock(name)
}

/// Takes the engine, asking a running owner to hand over. `false` if it didn't let go in time.
pub fn claim(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut asked = false;
    loop {
        if try_lock(ENGINE_LOCK) {
            return true;
        }
        if !asked {
            asked = true;
            if let Ok(s) = pipe::connect(&pipe::name(), Duration::from_secs(2)) {
                let mut c = Conn::new(s);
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
