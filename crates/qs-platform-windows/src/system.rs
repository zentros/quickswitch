//! System-wide helpers: memory pressure, window screenshots, sleep/wake events and hibernate.

use crate::desktop::WindowId;
use crate::last_error;
use qs_platform::{Error, Result};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, GetPwrCapabilities, PowerRegisterSuspendResumeNotification,
    SYSTEM_POWER_CAPABILITIES, SetSuspendState,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, GetClientRect, GetWindowRect, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, PostMessageW,
    SC_MONITORPOWER, WM_SYSCOMMAND,
};

/// RAM and commit (RAM + pagefile) usage of the whole system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryStatus {
    /// Percent of physical memory in use.
    pub load_pct: u32,
    pub total_phys: u64,
    pub avail_phys: u64,
    /// Most memory programs can commit (RAM + pagefile). A new game fails to start when this runs out.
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

pub fn memory_status() -> MemoryStatus {
    // SAFETY: plain old data with its size set, as the API requires.
    unsafe {
        let mut m: MEMORYSTATUSEX = zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return MemoryStatus::default();
        }
        MemoryStatus {
            load_pct: m.dwMemoryLoad,
            total_phys: m.ullTotalPhys,
            avail_phys: m.ullAvailPhys,
            commit_limit: m.ullTotalPageFile,
            commit_avail: m.ullAvailPageFile,
        }
    }
}

/// A picture of a window's contents, RGBA, top row first.
#[derive(Clone)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Where a window's client area (the game picture, without title bar) is on screen.
pub fn client_rect_on_screen(w: WindowId) -> Option<RECT> {
    // SAFETY: plain FFI on a window handle; outputs are local.
    unsafe {
        let mut r: RECT = zeroed();
        if GetClientRect(w as HWND, &mut r) == 0 || r.right <= 0 || r.bottom <= 0 {
            return None;
        }
        let mut p = POINT { x: 0, y: 0 };
        if ClientToScreen(w as HWND, &mut p) == 0 {
            return None;
        }
        Some(RECT { left: p.x, top: p.y, right: p.x + r.right, bottom: p.y + r.bottom })
    }
}

/// Copies what is on screen inside the window's client area. The window must be visible and in
/// front (the game the user is playing), which is the case when the freeze hotkey is pressed.
pub fn capture_window(w: WindowId) -> Option<Shot> {
    let r = client_rect_on_screen(w)?;
    let (width, height) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
    if width > 16_384 || height > 16_384 {
        return None;
    }
    // SAFETY: GDI objects are created, used and released in this block; `bits` points into the
    // DIB section, which holds width * height 32-bit pixels while `bmp` is alive.
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut out = None;
        if !bmp.is_null() && !bits.is_null() {
            let old = SelectObject(mem, bmp);
            if BitBlt(mem, 0, 0, width as i32, height as i32, screen, r.left, r.top, SRCCOPY) != 0 {
                let n = (width * height * 4) as usize;
                let bgra = std::slice::from_raw_parts(bits as *const u8, n);
                let mut rgba = Vec::with_capacity(n);
                for px in bgra.chunks_exact(4) {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
                out = Some(Shot { width, height, rgba });
            }
            SelectObject(mem, old);
            DeleteObject(bmp);
        }
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
        out
    }
}

/// True if the window fills its whole monitor (fullscreen or borderless fullscreen): almost
/// always a game or a video.
pub fn covers_monitor(w: WindowId) -> bool {
    // SAFETY: plain FFI with local outputs.
    unsafe {
        let mut r: RECT = zeroed();
        if GetWindowRect(w as HWND, &mut r) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(w as HWND, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Sleep and wake, as delivered by Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    /// The PC is about to sleep or hibernate. Windows gives about two seconds.
    Suspend,
    /// The PC woke up.
    Resume,
}

static POWER_HANDLER: OnceLock<Box<dyn Fn(PowerEvent) + Send + Sync>> = OnceLock::new();

unsafe extern "system" fn power_callback(_ctx: *const c_void, kind: u32, _setting: *const c_void) -> u32 {
    let event = match kind {
        PBT_APMSUSPEND => PowerEvent::Suspend,
        PBT_APMRESUMEAUTOMATIC => PowerEvent::Resume,
        _ => return 0,
    };
    if let Some(h) = POWER_HANDLER.get() {
        h(event);
    }
    0
}

/// Calls `handler` on every sleep and wake for the rest of the process's life. Call once.
pub fn on_power_events(handler: impl Fn(PowerEvent) + Send + Sync + 'static) -> Result<()> {
    if POWER_HANDLER.set(Box::new(handler)).is_err() {
        return Err(Error::Other("power events are already being watched".into()));
    }
    // Windows keeps a pointer to the parameters, so they must live forever.
    let params: &'static mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS =
        Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(power_callback), Context: null_mut() }));
    let mut handle: *mut c_void = null_mut();
    // SAFETY: params is 'static; the registration is never removed.
    let rc = unsafe {
        PowerRegisterSuspendResumeNotification(
            DEVICE_NOTIFY_CALLBACK,
            params as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS as *mut c_void,
            &mut handle,
        )
    };
    if rc != 0 {
        return Err(Error::os("PowerRegisterSuspendResumeNotification", std::io::Error::from_raw_os_error(rc as i32)));
    }
    Ok(())
}

/// Whether this PC can hibernate right now (it is supported and turned on).
pub fn hibernate_available() -> bool {
    // SAFETY: plain old data output.
    unsafe {
        let mut caps: SYSTEM_POWER_CAPABILITIES = zeroed();
        GetPwrCapabilities(&mut caps) != 0 && caps.SystemS4 != 0 && caps.HiberFilePresent != 0
    }
}

/// Whether this PC sleeps with Modern Standby (S0 low power idle) instead of S3.
/// Bytes written so far by every running process with this executable name (e.g. `steam.exe`).
/// Steam writes a game's files as it downloads them and saves no progress meanwhile, so this is
/// how far along a download is.
pub fn bytes_written_by(exe: &str) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessIoCounters, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut total = None;
    // SAFETY: a process snapshot walked and closed here; each process handle is closed after use.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
                if !h.is_null() {
                    let mut io: IO_COUNTERS = std::mem::zeroed();
                    if GetProcessIoCounters(h, &mut io) != 0 {
                        *total.get_or_insert(0) += io.WriteTransferCount;
                    }
                    CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    total
}

pub fn modern_standby() -> bool {
    // SAFETY: plain old data output.
    unsafe {
        let mut caps: SYSTEM_POWER_CAPABILITIES = zeroed();
        GetPwrCapabilities(&mut caps) != 0 && caps.AoAc != 0
    }
}

/// Puts the PC to sleep the way it supports. On Modern Standby PCs `SetSuspendState` isn't
/// supported (and has left PCs hung with the screen off), so this turns the display off
/// instead, which is what starts Modern Standby. `window` is one of the caller's own top-level
/// windows: the request is posted to it, never broadcast, so a frozen game's window can't block it.
pub fn sleep(window: isize) -> Result<()> {
    if modern_standby() {
        // SAFETY: posting to our own window; DefWindowProc handles SC_MONITORPOWER.
        if unsafe { PostMessageW(window as HWND, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2) } == 0 {
            return Err(Error::os("PostMessageW", last_error()));
        }
        return Ok(());
    }
    // SAFETY: plain FFI call.
    if unsafe { SetSuspendState(0, 0, 0) } == 0 {
        return Err(Error::os("SetSuspendState", last_error()));
    }
    Ok(())
}

/// Hibernates the PC: everything in memory, frozen games included, is written to disk and
/// restored when the PC is turned on again. Returns after the PC wakes up.
pub fn hibernate() -> Result<()> {
    // SAFETY: plain FFI call. Hibernating needs no special privilege for an interactive user.
    if unsafe { SetSuspendState(1, 0, 0) } == 0 {
        return Err(Error::os("SetSuspendState", last_error()));
    }
    Ok(())
}
