//! The service's socket (protocol: `qs_ipc::service`). One thread per connection; requests
//! never wait on a transition (they are accepted and answered at once).

use crate::manager::Manager;
use qs_ipc::Conn;
use qs_ipc::service::{ServiceReply, ServiceRequest, socket_path};
use qs_platform::state::Op;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::time::Instant;

/// Binds the socket. `Err` if another service already answers on it.
pub fn bind() -> std::io::Result<UnixListener> {
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "the QuickSwitch service is already running"));
    }
    let _ = std::fs::remove_file(&path);
    let l = UnixListener::bind(&path)?;
    // Only this user, whatever the umask (the runtime folder is private anyway).
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    Ok(l)
}

pub fn serve(l: UnixListener, m: Arc<Manager>) {
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            for s in l.incoming().flatten() {
                let m = m.clone();
                std::thread::spawn(move || handle(Conn::new(s), &m));
            }
        })
        .expect("spawn ipc thread");
}

fn handle(mut c: Conn<UnixStream>, m: &Arc<Manager>) {
    while let Ok(Some(req)) = c.recv::<ServiceRequest>() {
        let at = Instant::now();
        let reply = match req {
            ServiceRequest::List => ServiceReply::Sessions { sessions: m.list() },
            ServiceRequest::Status { id } => m.status(id),
            ServiceRequest::Suspend { id } => m.request(id, Op::Suspend, "asked over IPC", at),
            ServiceRequest::Resume { id } => m.request(id, Op::Resume, "asked over IPC", at),
            ServiceRequest::Toggle => m.toggle(at),
            ServiceRequest::Terminate { id } => m.terminate(id),
            ServiceRequest::Memory => m.memory(),
            ServiceRequest::Recover => m.recover(),
            ServiceRequest::PreLaunch { appid } => {
                m.refresh();
                m.pre_launch(appid)
            }
        };
        if c.send(&reply).is_err() {
            return;
        }
    }
}
