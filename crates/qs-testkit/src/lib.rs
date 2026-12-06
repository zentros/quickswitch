//! Test tools for QuickSwitch. `fake_game_main` backs the `fake-game` and `fake-window-game` binaries.
//!
//! A stand-in for a game: holds memory, keeps it hot, and proves it is running by bumping a
//! counter in a file every 10 ms. Freezing it must stop the counter; thawing must restart it.
//!
//! Arguments: [--mb N] [--children K] [--tick-file PATH] [--lifetime SECS] [--window TITLE]
//! `--window` (Windows) opens a real top-level window with a message loop, like a game.

use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

pub fn fake_game_main() {
    let args: Vec<String> = env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let mb: usize = arg("--mb").and_then(|v| v.parse().ok()).unwrap_or(256);
    let children: usize = arg("--children").and_then(|v| v.parse().ok()).unwrap_or(0);
    let tick_file = arg("--tick-file");
    let lifetime = Duration::from_secs(arg("--lifetime").and_then(|v| v.parse().ok()).unwrap_or(600));
    let window = arg("--window");

    let mut kids = Vec::new();
    for i in 0..children {
        let mut cmd = process::Command::new(env::current_exe().expect("own path"));
        cmd.args(["--mb", "16", "--lifetime", &lifetime.as_secs().to_string()]);
        if let Some(t) = &tick_file {
            cmd.args(["--tick-file", &format!("{t}.child{i}")]);
        }
        kids.push(cmd.spawn().expect("spawn child"));
    }

    // Touch every page so the memory is really resident, like a loaded game level.
    let mut mem = vec![0u8; mb * 1024 * 1024];
    for (i, b) in mem.iter_mut().enumerate().step_by(4096) {
        *b = i as u8;
    }

    let t0 = Instant::now();
    let mut tick: u64 = 0;
    let mut step = || {
        tick += 1;
        let page = (tick as usize * 4096) % mem.len().max(1);
        if let Some(b) = mem.get_mut(page) {
            *b = b.wrapping_add(1);
        }
        if let Some(t) = &tick_file {
            let _ = fs::write(t, tick.to_string());
        }
        t0.elapsed() < lifetime
    };

    match window {
        #[cfg(windows)]
        Some(title) => win::run(&title, &mut step),
        #[cfg(not(windows))]
        Some(_) => panic!("--window is Windows-only"),
        None => {
            while step() {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    for mut k in kids {
        let _ = k.kill();
    }
}

#[cfg(windows)]
mod win {
    use std::ptr::{null, null_mut};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        PostQuitMessage, RegisterClassW, TranslateMessage, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        WS_VISIBLE,
    };

    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_DESTROY {
            // SAFETY: called on the window's own thread.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        // SAFETY: default handling for every other message.
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// A game-like loop: pump window messages, then simulate a frame.
    pub fn run(title: &str, step: &mut dyn FnMut() -> bool) {
        let class = wide("QuickSwitchFakeGame");
        let title = wide(title);
        // SAFETY: standard window creation; all pointers are valid for the duration of the calls.
        unsafe {
            let inst = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: inst,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                360,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            let mut msg: MSG = std::mem::zeroed();
            loop {
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if !step() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}
