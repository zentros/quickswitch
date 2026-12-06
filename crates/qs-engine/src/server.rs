//! Named-pipe server: qs-launch stubs, the other QuickSwitch app and tests talk to the engine here.

use crate::core::Core;
use qs_ipc::{Conn, Reply, Request, pipe};
use std::sync::{Arc, Mutex};

/// What the hosting app does for requests only it can handle.
pub struct Hooks {
    /// Bring the app's window forward (a second copy was started).
    pub show: Box<dyn Fn() + Send + Sync>,
    /// The other app takes over the engine: save and exit without resuming anything.
    pub handover: Box<dyn Fn() + Send + Sync>,
}

/// Accepts connections forever on a background thread.
pub fn spawn(core: Arc<Mutex<Core>>, hooks: Hooks) {
    let hooks = Arc::new(hooks);
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let name = pipe::name();
            loop {
                let Ok(file) = pipe::accept(&name) else {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                };
                let core = core.clone();
                let hooks = hooks.clone();
                std::thread::spawn(move || handle(Conn::new(file), &core, &hooks));
            }
        })
        .expect("spawn ipc thread");
}

fn handle(mut conn: Conn<std::fs::File>, core: &Mutex<Core>, hooks: &Hooks) {
    loop {
        let req = match conn.recv::<Request>() {
            Ok(Some(r)) => r,
            _ => return,
        };
        match req {
            Request::Show => {
                (hooks.show)();
                let _ = conn.send(&Reply::Ok);
            }
            Request::Handover => {
                // Hold the core so nothing starts a freeze while we leave.
                let guard = core.lock().unwrap();
                let _ = conn.send(&Reply::Ok);
                drop(conn);
                (hooks.handover)();
                drop(guard);
                return;
            }
            Request::Launch { exe } => {
                // Either the stub keeps talking on this connection (Spawn → Register), or the
                // core keeps the connection to notify the stub later and we are done.
                match core.lock().unwrap().launch(&exe, conn) {
                    Some(c) => conn = c,
                    None => return,
                }
            }
            Request::Quit { id } => {
                let reply = match core.lock().unwrap().quit_game(id) {
                    Ok(()) => Reply::Ok,
                    Err(message) => Reply::Error { message },
                };
                let _ = conn.send(&reply);
            }
            Request::Power { suspend } => {
                let mut c = core.lock().unwrap();
                if suspend {
                    c.on_sleep()
                } else {
                    c.on_wake()
                }
                drop(c);
                let _ = conn.send(&Reply::Ok);
            }
            Request::Register { pid, exe } => {
                core.lock().unwrap().register(pid, exe, conn);
                return;
            }
        }
    }
}
