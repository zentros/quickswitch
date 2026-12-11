//! IPC between the QuickSwitch app and its clients (ARCHITECTURE §6).
//!
//! Transport: a per-user named pipe that rejects remote clients. Framing: one JSON message per line.
//! M1 keeps JSON for debuggability; the agent/overlay split later moves to postcard frames.

#[cfg(unix)]
pub mod service;

use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;

/// Client → app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// The launcher stub was asked to start `exe`. The app answers `Resumed` or `Spawn`.
    Launch { exe: PathBuf },
    /// The stub started the game suspended as `pid`; the app adopts it, then answers `Ok`.
    /// The connection stays open: the app sends `Detach` when the game is frozen.
    Register { pid: u32, exe: PathBuf },
    /// Bring the QuickSwitch window to the front (a second copy of the app was started).
    Show,
    /// Close a frozen game for good (the user accepted a `make_room` offer). Answer: `Ok` or `Error`.
    Quit { id: u64 },
    /// Act as if the PC were going to sleep (`suspend: true`) or waking up. For tests.
    Power { suspend: bool },
    /// The other QuickSwitch app is starting and takes over the engine: save and exit, leaving
    /// frozen games frozen. Answer `Ok` first.
    Handover,
}

/// A frozen game QuickSwitch suggests closing because memory is nearly full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOffer {
    pub id: u64,
    pub title: String,
    /// Memory the game holds (in RAM and on disk).
    pub bytes: u64,
    pub frozen_at_ms: u64,
}

/// App → client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// A frozen (or already running) session for that exe was brought back. Its root is `pid`.
    /// The connection stays open as for `Register`.
    Resumed {
        pid: u32,
    },
    /// Nothing to resume: the stub should start the game itself, then send `Register`.
    /// With `make_room`, memory is nearly full: the stub asks the user whether to close that
    /// frozen game first (`Quit`).
    Spawn {
        #[serde(default)]
        make_room: Option<RoomOffer>,
    },
    Ok,
    /// The game was frozen: the stub should exit so launchers (Steam) see the game as stopped.
    Detach,
    Error {
        message: String,
    },
}

/// One end of a line-delimited JSON connection.
pub struct Conn<S: io::Read + Write> {
    reader: BufReader<S>,
}

impl<S: io::Read + Write> Conn<S> {
    pub fn new(stream: S) -> Self {
        Self { reader: BufReader::new(stream) }
    }

    pub fn send<T: Serialize>(&mut self, msg: &T) -> io::Result<()> {
        let mut line = serde_json::to_vec(msg).map_err(io::Error::other)?;
        line.push(b'\n');
        let s = self.reader.get_mut();
        s.write_all(&line)?;
        s.flush()
    }

    /// `Ok(None)` when the other side closed the connection.
    pub fn recv<T: for<'de> Deserialize<'de>>(&mut self) -> io::Result<Option<T>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        serde_json::from_str(&line).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn get_mut(&mut self) -> &mut S {
        self.reader.get_mut()
    }
}

#[cfg(windows)]
pub mod pipe {
    //! Named-pipe transport. Each connection is a `std::fs::File` over the pipe handle.

    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::io::FromRawHandle;
    use std::ptr::null;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
    };

    /// One connection.
    pub type Stream = File;

    /// `\\.\pipe\quickswitch-<user>`: one per signed-in user.
    pub fn name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
        let user: String = user.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        format!(r"\\.\pipe\quickswitch-{user}")
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Creates one server instance and blocks until a client connects to it.
    pub fn accept(name: &str) -> io::Result<File> {
        let w = wide(name);
        // SAFETY: w is NUL-terminated; default security (creator + admins full, no remote clients).
        let h = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: h is a fresh pipe handle; no overlapped I/O.
        let ok = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) } != 0;
        // SAFETY: reads the thread's last error.
        if !ok && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
            let e = io::Error::last_os_error();
            // SAFETY: h is ours and not yet wrapped.
            unsafe { CloseHandle(h) };
            return Err(e);
        }
        // SAFETY: h is an owned handle; File takes over closing it.
        Ok(unsafe { File::from_raw_handle(h) })
    }

    /// Connects to the app, waiting up to `timeout` for it to accept.
    pub fn connect(name: &str, timeout: Duration) -> io::Result<File> {
        let deadline = Instant::now() + timeout;
        loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(f) => return Ok(f),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    let w = wide(name);
                    // SAFETY: w is NUL-terminated.
                    unsafe { WaitNamedPipeW(w.as_ptr(), 200) };
                }
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e),
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "QuickSwitch didn't answer"));
            }
        }
    }
}

#[cfg(unix)]
pub mod pipe {
    //! Unix-socket transport: `$XDG_RUNTIME_DIR/quickswitch.sock`, private to the user (the
    //! runtime folder is mode 0700).

    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// One connection.
    pub type Stream = UnixStream;

    /// The socket path for this user.
    pub fn name() -> String {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        dir.join("quickswitch.sock").display().to_string()
    }

    /// Listeners stay bound for the life of the process: the named-pipe API makes a server
    /// instance per `accept`, while a socket is bound once and accepted from repeatedly.
    static LISTENERS: Mutex<Vec<(String, UnixListener)>> = Mutex::new(Vec::new());

    fn listener(name: &str) -> io::Result<UnixListener> {
        let mut all = LISTENERS.lock().unwrap();
        if let Some((_, l)) = all.iter().find(|(n, _)| n == name) {
            return l.try_clone();
        }
        // A socket file left by a process that is gone: nobody answers on it, so replace it.
        if UnixStream::connect(name).is_err() {
            let _ = std::fs::remove_file(name);
        }
        let l = UnixListener::bind(name)?;
        all.push((name.to_string(), l.try_clone()?));
        Ok(l)
    }

    /// Blocks until a client connects.
    pub fn accept(name: &str) -> io::Result<Stream> {
        listener(name)?.accept().map(|(s, _)| s)
    }

    /// Connects to the app, waiting up to `timeout` for it to listen.
    pub fn connect(name: &str, timeout: Duration) -> io::Result<Stream> {
        let deadline = Instant::now() + timeout;
        loop {
            match UnixStream::connect(name) {
                Ok(s) => return Ok(s),
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_single_lines() {
        let r = Request::Launch { exe: r"C:\Games\My Game\game.exe".into() };
        let s = serde_json::to_string(&r).unwrap();
        assert!(!s.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&s).unwrap(), r);
        let s = serde_json::to_string(&Reply::Resumed { pid: 7 }).unwrap();
        assert_eq!(s, r#"{"reply":"resumed","pid":7}"#);
    }

    #[test]
    fn pipe_round_trip() {
        #[cfg(windows)]
        let name = format!(r"\\.\pipe\quickswitch-test-{}", std::process::id());
        #[cfg(unix)]
        let name = std::env::temp_dir().join(format!("qs-test-{}.sock", std::process::id())).display().to_string();
        let n2 = name.clone();
        let server = std::thread::spawn(move || {
            let mut c = Conn::new(pipe::accept(&n2).unwrap());
            let req: Request = c.recv().unwrap().unwrap();
            assert_eq!(req, Request::Show);
            c.send(&Reply::Ok).unwrap();
        });
        let mut c = Conn::new(pipe::connect(&name, std::time::Duration::from_secs(5)).unwrap());
        c.send(&Request::Show).unwrap();
        assert_eq!(c.recv::<Reply>().unwrap(), Some(Reply::Ok));
        server.join().unwrap();
    }
}
