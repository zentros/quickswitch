//! The resume cover: while a game wakes up, its last frame is shown over the window for a moment
//! and then fades out, so the player never sees a black or half-drawn window.
//!
//! The cover is a click-through, never-focused, always-on-top popup on its own thread.

use qs_platform_windows::system::Shot;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, DIB_RGB_COLORS, EndPaint, HALFTONE, PAINTSTRUCT, SRCCOPY,
    SetStretchBltMode, StretchDIBits, UpdateWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, LWA_ALPHA, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow, TranslateMessage,
    WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// How long the cover stays fully visible after the game is back, then how long the fade takes.
const HOLD: Duration = Duration::from_millis(250);
const FADE_STEPS: u8 = 8;
/// The cover never stays up longer than this, even if the resume stalls.
const MAX_WAIT: Duration = Duration::from_secs(5);

thread_local! {
    /// The picture this thread's cover paints: width, height, BGRA pixels.
    static PIXELS: RefCell<Option<(u32, u32, Vec<u8>)>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        // SAFETY: standard paint cycle on our own window; PIXELS outlives the call.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            PIXELS.with(|p| {
                if let Some((w, h, bgra)) = &*p.borrow() {
                    let mut bi: BITMAPINFO = std::mem::zeroed();
                    bi.bmiHeader = BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: *w as i32,
                        biHeight: -(*h as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..std::mem::zeroed()
                    };
                    let mut full: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut full);
                    SetStretchBltMode(dc, HALFTONE);
                    StretchDIBits(
                        dc,
                        0,
                        0,
                        full.right,
                        full.bottom,
                        0,
                        0,
                        *w as i32,
                        *h as i32,
                        bgra.as_ptr().cast(),
                        &bi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
            });
            EndPaint(hwnd, &ps);
        }
        return 0;
    }
    // SAFETY: default handling for everything else.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn pump() {
    // SAFETY: standard message pump for windows owned by this thread.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Fades the cover out when dropped.
pub struct Cover(Option<Sender<()>>);

impl Drop for Cover {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

/// Shows `shot` over `rect` (screen coordinates) and returns once it is on screen.
pub fn show(shot: Arc<Shot>, rect: RECT) -> Option<Cover> {
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 || rect.left < -16_000 || rect.top < -16_000 {
        return None; // minimized or off screen
    }
    let (ready_tx, ready_rx) = channel::<bool>();
    let (release_tx, release_rx) = channel::<()>();
    std::thread::Builder::new()
        .name("resume-cover".into())
        .spawn(move || run(shot, rect, ready_tx, release_rx))
        .ok()?;
    ready_rx.recv_timeout(Duration::from_millis(300)).ok().filter(|ok| *ok).map(|_| Cover(Some(release_tx)))
}

fn run(shot: Arc<Shot>, rect: RECT, ready: Sender<bool>, release: Receiver<()>) {
    let mut bgra = Vec::with_capacity(shot.rgba.len());
    for px in shot.rgba.chunks_exact(4) {
        bgra.extend_from_slice(&[px[2], px[1], px[0], 0]);
    }
    PIXELS.with(|p| *p.borrow_mut() = Some((shot.width, shot.height, bgra)));
    let class = wide("QuickSwitchResumeCover");
    // SAFETY: the class and window are created, used and destroyed on this thread.
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(false);
            return;
        }
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        UpdateWindow(hwnd);
        pump();
        let _ = ready.send(true);

        // Wait for the game to be back (or give up), keep pumping so the cover stays painted.
        let deadline = std::time::Instant::now() + MAX_WAIT;
        while std::time::Instant::now() < deadline {
            match release.recv_timeout(Duration::from_millis(16)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => pump(),
                _ => break,
            }
        }
        let hold_until = std::time::Instant::now() + HOLD;
        while std::time::Instant::now() < hold_until {
            pump();
            std::thread::sleep(Duration::from_millis(16));
        }
        for step in (0..FADE_STEPS).rev() {
            SetLayeredWindowAttributes(hwnd, 0, (255 / FADE_STEPS as u32 * step as u32) as u8, LWA_ALPHA);
            pump();
            std::thread::sleep(Duration::from_millis(16));
        }
        DestroyWindow(hwnd);
        pump();
    }
}
