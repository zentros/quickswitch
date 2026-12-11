//! Memory, screenshots and power on Linux.

use crate::desktop::WindowId;
use qs_platform::{Error, Result};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

/// A window's pixels (the Guide panel and Quick Resume show a game's last frame). Under
/// gamescope, from gamescope's own screenshot: X11 sees nothing of a game that presents through
/// Vulkan (DXVK, VKD3D, native Vulkan), so reading its window gives a black picture.
pub fn capture_window(w: WindowId) -> Option<Shot> {
    if let Some(shot) = gamescope_screenshot() {
        return Some(shot);
    }
    let (width, height, rgba) = crate::x11::x()?.capture(w as u32)?;
    Some(Shot { width, height, rgba })
}

/// What gamescope shows right now (the window in front), through `gamescopectl screenshot`.
/// gamescope writes the file at its next frame, so this waits for a whole PNG, up to a second.
fn gamescope_screenshot() -> Option<Shot> {
    std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY")?;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("qs-shot-{}.png", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let ok = Command::new("gamescopectl")
        .arg("screenshot")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return None;
    }
    let t0 = Instant::now();
    let shot = loop {
        // A file still being written doesn't decode.
        if let Some(shot) = read_png(&path) {
            break Some(shot);
        }
        if t0.elapsed() > Duration::from_secs(1) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let _ = std::fs::remove_file(&path);
    shot
}

/// An 8-bit RGB or RGBA PNG, as RGBA.
fn read_png(path: &std::path::Path) -> Option<Shot> {
    let mut dec = png::Decoder::new(BufReader::new(std::fs::File::open(path).ok()?));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        _ => return None,
    };
    Some(Shot { width: info.width, height: info.height, rgba })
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

/// Sleep and wake, from logind's `PrepareForSleep` signal (`gdbus monitor` subscribes like any
/// program; `busctl monitor` would need root). While nothing is going on the launcher holds a
/// logind *delay* lock, so the PC waits (up to logind's `InhibitDelayMaxSec`, 5 s) for the
/// handler to freeze games before it sleeps; the lock is let go once the handler is done, and
/// taken again after wake.
pub fn on_power_events(handler: impl Fn(PowerEvent) + Send + Sync + 'static) -> Result<()> {
    let mut monitor = Command::new("gdbus")
        .args(["monitor", "--system", "--dest", "org.freedesktop.login1", "--object-path", "/org/freedesktop/login1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::os("gdbus (from GLib) to watch for sleep", e))?;
    let out = monitor.stdout.take().ok_or_else(|| Error::Other("gdbus gave no output".into()))?;
    std::thread::Builder::new()
        .name("sleep".into())
        .spawn(move || {
            let mut lock = DelayLock::take();
            watch_sleep(BufReader::new(out), |event| {
                handler(event);
                match event {
                    PowerEvent::Suspend => lock = None,
                    PowerEvent::Resume => lock = DelayLock::take(),
                }
            });
            drop(lock);
            let _ = monitor.kill();
            let _ = monitor.wait();
        })
        .map_err(|e| Error::os("thread", e))?;
    Ok(())
}

/// Reads `gdbus monitor` lines, calling `on` for each sleep and wake:
/// `/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)`.
fn watch_sleep(lines: impl BufRead, mut on: impl FnMut(PowerEvent)) {
    for line in lines.lines().map_while(std::result::Result::ok) {
        let Some((_, args)) = line.split_once("org.freedesktop.login1.Manager.PrepareForSleep") else { continue };
        if args.contains("true") {
            on(PowerEvent::Suspend);
        } else if args.contains("false") {
            on(PowerEvent::Resume);
        }
    }
}

/// A logind delay lock on sleep, held by a `systemd-inhibit` child for as long as its input is
/// open: dropping this closes it, and the child exits.
struct DelayLock(std::process::Child);

impl DelayLock {
    fn take() -> Option<Self> {
        Command::new("systemd-inhibit")
            .args(["--what=sleep", "--mode=delay", "--who=QS Launcher", "--why=Pausing games before sleep", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
            .map(Self)
    }
}

impl Drop for DelayLock {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// Hibernate works here: systemd-logind says so (it checks for swap big enough to hold memory),
/// or, without logind, the kernel offers suspend-to-disk.
pub fn hibernate_available() -> bool {
    let logind = Command::new("busctl")
        .args([
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "CanHibernate",
        ])
        .output();
    match logind {
        // `s "yes"` (or "challenge": allowed after asking for a password).
        Ok(o) if o.status.success() => {
            let answer = String::from_utf8_lossy(&o.stdout);
            answer.contains("\"yes\"") || answer.contains("\"challenge\"")
        }
        _ => std::fs::read_to_string("/sys/power/state").is_ok_and(|s| s.split_whitespace().any(|w| w == "disk")),
    }
}

/// Time spent suspended so far: the boot clock counts it, the monotonic clock doesn't.
fn slept() -> Duration {
    let read = |clock| {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: plain syscall into a local.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    };
    read(libc::CLOCK_BOOTTIME).saturating_sub(read(libc::CLOCK_MONOTONIC))
}

/// Asks systemd to `verb` (suspend, hibernate) and returns once the PC is back: `systemctl`
/// itself returns as soon as the request is queued. Gives up waiting after two minutes (the
/// request was refused, or something held it off).
fn power_down(verb: &str) -> Result<()> {
    let before = slept();
    systemctl(verb)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        if slept() > before + Duration::from_secs(1) {
            return Ok(());
        }
    }
    Err(Error::Other(format!("the PC didn't {verb}")))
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
    power_down("suspend")
}

/// Hibernates.
pub fn hibernate() -> Result<()> {
    power_down("hibernate")
}

#[cfg(test)]
mod sleep_tests {
    use super::*;

    #[test]
    fn reads_sleep_and_wake_from_gdbus() {
        let text = "The name org.freedesktop.login1 is owned by :1.4
/org/freedesktop/login1: org.freedesktop.login1.Manager.SessionNew ('3', objectpath '/org/freedesktop/login1/session/_33')
/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)
/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)
";
        let mut seen = Vec::new();
        watch_sleep(text.as_bytes(), |e| seen.push(e));
        assert_eq!(seen, [PowerEvent::Suspend, PowerEvent::Resume]);
    }
}
