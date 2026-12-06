//! Named-pipe server: qs-launch stubs and second app instances talk to the running app here.

use crate::core::Core;
use qs_ipc::{Conn, Reply, Request, pipe};
use std::sync::{Arc, Mutex};

/// Accepts connections forever on a background thread.
pub fn spawn(core: Arc<Mutex<Core>>, show_window: impl Fn() + Send + Sync + 'static) {
    let show_window = Arc::new(show_window);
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
                let show_window = show_window.clone();
                std::thread::spawn(move || handle(Conn::new(file), &core, &*show_window));
            }
        })
        .expect("spawn ipc thread");
}

fn handle(mut conn: Conn<std::fs::File>, core: &Mutex<Core>, show_window: &dyn Fn()) {
    loop {
        let req = match conn.recv::<Request>() {
            Ok(Some(r)) => r,
            _ => return,
        };
        match req {
            Request::Show => {
                show_window();
                let _ = conn.send(&Reply::Ok);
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
