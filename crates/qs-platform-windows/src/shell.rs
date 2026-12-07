//! What a full-screen launcher needs from the window system: placing its own window over or under
//! games, opening store links, the clock and system fonts.

use crate::desktop::{self, WindowId};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOW, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};

/// The launcher places its own window (over or under games) with the functions below.
pub const PLACES_WINDOW: bool = true;

/// Whether the launcher is the whole session (Linux's gamescope session). Never on Windows: the
/// desktop is always underneath.
pub fn owns_session() -> bool {
    false
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The whole monitor that `w` is on (or the primary one).
fn monitor_of(w: WindowId) -> RECT {
    // SAFETY: plain FFI with local outputs.
    unsafe {
        let mon = MonitorFromWindow(w as HWND, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

/// Fills `w`'s monitor with it, shows it and gives it focus; `topmost` keeps it over everything.
pub fn place_full(w: WindowId, topmost: bool) {
    let r = monitor_of(w);
    let after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
    // SAFETY: w is the caller's own top-level window.
    unsafe {
        SetWindowPos(w as HWND, after, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_SHOWWINDOW);
        ShowWindow(w as HWND, SW_SHOW);
    }
    desktop::focus(w);
}

/// Drops "always on top", keeping position, size and focus.
pub fn drop_topmost(w: WindowId) {
    // SAFETY: the caller's own window; position and size unchanged.
    unsafe { SetWindowPos(w as HWND, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// Full screen and shown, just behind `under` (or behind everything), never activated.
pub fn place_behind(w: WindowId, under: Option<WindowId>) {
    let after = under.map_or(HWND_BOTTOM, |u| u as HWND);
    let r = monitor_of(w);
    // SAFETY: the caller's own window; the window in front keeps focus.
    unsafe {
        SetWindowPos(w as HWND, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        SetWindowPos(
            w as HWND,
            after,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// Behind every other window, without moving, resizing or activating it.
pub fn send_to_back(w: WindowId) {
    // SAFETY: the caller's own window.
    unsafe { SetWindowPos(w as HWND, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// Whether `w` is showing and fills its monitor.
pub fn fills_monitor(w: WindowId) -> bool {
    let m = monitor_of(w);
    // SAFETY: RECT is plain old data.
    let mut r: RECT = unsafe { std::mem::zeroed() };
    // SAFETY: r is a local output.
    let ok = unsafe { IsWindowVisible(w as HWND) != 0 && GetWindowRect(w as HWND, &mut r) != 0 };
    ok && (r.left, r.top, r.right, r.bottom) == (m.left, m.top, m.right, m.bottom)
}

/// Hides `w`.
pub fn hide(w: WindowId) {
    // SAFETY: plain FFI on a window handle.
    unsafe { ShowWindow(w as HWND, SW_HIDE) };
}

/// Opens a link (`steam://...`, `com.epicgames.launcher://...`) with the program registered for it.
pub fn open_uri(uri: &str) -> Result<(), String> {
    let (verb, file) = (wide("open"), wide(uri));
    // SAFETY: NUL-terminated strings; the result is only compared.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (r as isize) > 32 { Ok(()) } else { Err(format!("the store didn't open it (error {})", r as isize)) }
}

/// Linux runs Windows games through Proton or Wine with this; Windows starts them directly.
pub fn start_command(
    _argv: &[std::ffi::OsString],
    _args: &str,
    _env: &[(String, std::ffi::OsString)],
    _dir: Option<&std::path::Path>,
) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows games start directly on Windows"))
}

/// Starts `path` with `args` exactly as written (a Windows command-line tail) in `dir`.
pub fn start_exe(path: &std::path::Path, args: &str, dir: Option<&std::path::Path>) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new(path);
    if !args.trim().is_empty() {
        cmd.raw_arg(args);
    }
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    cmd.spawn().map(drop)
}

/// The local time of day, hours and minutes.
pub fn local_time() -> (u8, u8) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: fills a local SYSTEMTIME.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    (t.wHour as u8, t.wMinute as u8)
}

/// Folders to look for the launcher's fonts in, most preferred first.
pub fn font_dirs() -> Vec<PathBuf> {
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    vec![windir.join("Fonts")]
}
