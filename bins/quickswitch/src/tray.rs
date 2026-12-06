//! The tray icon, on its own thread with its own message loop, so its badge and tooltip update
//! even while the window is hidden (a hidden window doesn't redraw, so it can't drive the tray).

use qs_engine::icon;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_APP,
};

/// Menu item ids, matched in the menu event handler.
pub const OPEN: &str = "open";
pub const RESUME_LAST: &str = "resume-last";
pub const RESUME_ALL: &str = "resume-all";
pub const POWER_OFF: &str = "power-off";
pub const QUIT: &str = "quit";

const WM_REFRESH: u32 = WM_APP + 1;
static THREAD: AtomicU32 = AtomicU32::new(0);
static FROZEN: AtomicUsize = AtomicUsize::new(0);

fn tooltip(n: usize) -> String {
    match n {
        0 => "QuickSwitch".into(),
        1 => "QuickSwitch · 1 game frozen".into(),
        n => format!("QuickSwitch · {n} games frozen"),
    }
}

fn icon_for(n: usize) -> Option<Icon> {
    Icon::from_rgba(icon::rgba_badged(32, n), 32, 32).ok()
}

/// Sets the number on the badge. Cheap; call it after every change.
pub fn set_frozen(n: usize) {
    if FROZEN.swap(n, Ordering::Relaxed) != n {
        let t = THREAD.load(Ordering::Relaxed);
        if t != 0 {
            // SAFETY: posting a message with no pointers to a thread of this process.
            unsafe { PostThreadMessageW(t, WM_REFRESH, 0, 0) };
        }
    }
}

pub fn spawn(resume_hotkey: String) {
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            let menu = Menu::new();
            let _ = menu.append_items(&[
                &MenuItem::with_id(OPEN, "Open QuickSwitch", true, None),
                &MenuItem::with_id(RESUME_LAST, format!("Resume last game\t{resume_hotkey}"), true, None),
                &MenuItem::with_id(RESUME_ALL, "Resume all games", true, None),
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(POWER_OFF, "Power off and keep my games", true, None),
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(QUIT, "Quit QuickSwitch", true, None),
            ]);
            let n = FROZEN.load(Ordering::Relaxed);
            let mut builder = TrayIconBuilder::new()
                .with_tooltip(tooltip(n))
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false);
            if let Some(i) = icon_for(n) {
                builder = builder.with_icon(i);
            }
            let Ok(tray) = builder.build() else { return };
            // SAFETY: trivial FFI call.
            let me = unsafe { GetCurrentThreadId() };
            THREAD.store(me, Ordering::Relaxed);
            // Catch a change made while the icon was being built.
            // SAFETY: as in set_frozen.
            unsafe { PostThreadMessageW(me, WM_REFRESH, 0, 0) };
            let mut shown = n;
            // SAFETY: standard message loop for this thread's windows (the tray's hidden window).
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    if msg.hwnd.is_null() && msg.message == WM_REFRESH {
                        let n = FROZEN.load(Ordering::Relaxed);
                        if n != shown {
                            shown = n;
                            let _ = tray.set_icon(icon_for(n));
                            let _ = tray.set_tooltip(Some(tooltip(n)));
                        }
                        continue;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        })
        .expect("spawn tray thread");
}
