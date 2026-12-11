//! The QuickSwitch service's protocol (functionality-only mode: Steam Big Picture in front,
//! QuickSwitch in the background).
//!
//! Transport: the Unix socket [`socket_path`] (`$XDG_RUNTIME_DIR/quickswitch-service.sock`,
//! private to the user), one JSON object per line each way, any number of requests per
//! connection. Every request gets exactly one reply. Requests that change a session return as
//! soon as the change is *accepted* (`Accepted`); poll `List`/`Status` to see it finish.
//!
//! ```text
//! → {"op":"list"}
//! ← {"reply":"sessions","sessions":[{"id":1,"title":"Red Dead Redemption 2","state":"running",...}]}
//! → {"op":"suspend","id":1}
//! ← {"reply":"accepted","id":1,"state":"suspending"}
//! ```

use qs_core::state::SessionState;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// `$XDG_RUNTIME_DIR/quickswitch-service.sock` (`$QS_SERVICE_SOCKET` overrides it, for tests).
pub fn socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("QS_SERVICE_SOCKET") {
        return PathBuf::from(p);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("quickswitch-service.sock")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ServiceRequest {
    /// Every session. Answer: `Sessions`.
    List,
    /// One session. Answer: `Session` or `Error`.
    Status { id: u64 },
    /// Freeze a running session. Answer: `Accepted` (or `Accepted` with its current state when
    /// it is already suspended or suspending: requests are idempotent), `Busy`, or `Error`.
    Suspend { id: u64 },
    /// Thaw a suspended session and bring it to the front. Answer as for `Suspend`.
    Resume { id: u64 },
    /// What the controller shortcut does: suspend the game in front, or resume the most
    /// recently suspended one if no running game is in front. Answer as for `Suspend`.
    Toggle,
    /// End a session for good (all its processes). Unsaved progress is lost. Answer: `Ok`.
    Terminate { id: u64 },
    /// System RAM and VRAM, and what each session holds. Answer: `Memory`.
    Memory,
    /// Thaw every frozen session and verify it. Answer: `Recovered`.
    Recover,
    /// The launch wrapper asks before a game starts. Answer: `Launch`.
    PreLaunch {
        #[serde(default)]
        appid: Option<u32>,
    },
}

/// One game session as the service tracks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u64,
    pub title: String,
    /// Steam app id, when known.
    #[serde(default)]
    pub appid: Option<u32>,
    pub state: SessionState,
    /// The session's cgroup (its identity on Linux).
    pub cgroup: PathBuf,
    /// Unix ms when it was suspended.
    #[serde(default)]
    pub suspended_at_ms: Option<u64>,
    /// Bytes in RAM / in swap, summed over its processes.
    #[serde(default)]
    pub resident: u64,
    #[serde(default)]
    pub swapped: u64,
    /// Video memory it holds, when the driver can say.
    #[serde(default)]
    pub vram: Option<u64>,
    /// How many processes it has.
    #[serde(default)]
    pub processes: usize,
    /// Why the last transition failed, if it did.
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryInfo {
    pub ram_total: u64,
    pub ram_available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    #[serde(default)]
    pub vram_total: Option<u64>,
    #[serde(default)]
    pub vram_used: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum ServiceReply {
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Session {
        session: SessionInfo,
    },
    /// The request was accepted; `state` is the session's state right after.
    Accepted {
        id: u64,
        state: SessionState,
    },
    /// Another transition of this session is in flight; the request was dropped, not queued.
    Busy {
        id: u64,
        state: SessionState,
    },
    Memory {
        memory: MemoryInfo,
        sessions: Vec<SessionInfo>,
    },
    Recovered {
        thawed: usize,
        failed: Vec<String>,
    },
    /// Before a launch: `warning` says why starting another game now is risky (video memory),
    /// `block` that the settings ask for one game at a time.
    Launch {
        #[serde(default)]
        warning: Option<String>,
        #[serde(default)]
        block: bool,
        /// The suspended session to offer closing.
        #[serde(default)]
        offer_close: Option<u64>,
    },
    Ok,
    Error {
        message: String,
    },
}

/// A blocking client, for the CLI, the overlay and the launch wrapper.
pub mod client {
    use super::*;
    use crate::Conn;
    use std::io;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    pub struct Client(Conn<UnixStream>);

    impl Client {
        pub fn connect() -> io::Result<Self> {
            Self::connect_to(&socket_path())
        }

        pub fn connect_to(path: &std::path::Path) -> io::Result<Self> {
            let s = UnixStream::connect(path)?;
            s.set_read_timeout(Some(Duration::from_secs(10)))?;
            Ok(Self(Conn::new(s)))
        }

        pub fn call(&mut self, req: &ServiceRequest) -> io::Result<ServiceReply> {
            self.0.send(req)?;
            self.0
                .recv()?
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the QuickSwitch service closed the connection"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format_is_stable() {
        let r: ServiceRequest = serde_json::from_str(r#"{"op":"suspend","id":3}"#).unwrap();
        assert_eq!(r, ServiceRequest::Suspend { id: 3 });
        let r: ServiceRequest = serde_json::from_str(r#"{"op":"pre_launch"}"#).unwrap();
        assert_eq!(r, ServiceRequest::PreLaunch { appid: None });
        let a = serde_json::to_string(&ServiceReply::Accepted { id: 3, state: SessionState::Suspending }).unwrap();
        assert_eq!(a, r#"{"reply":"accepted","id":3,"state":"suspending"}"#);
    }
}
