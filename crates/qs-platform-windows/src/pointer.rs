//! Driving the mouse and keyboard from a controller: moving the pointer, clicking, scrolling,
//! and Windows' on-screen keyboard for typing into other programs (a store's sign-in, say).

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
};

fn send(dx: i32, dy: i32, data: i32, flags: u32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    };
    // SAFETY: one valid INPUT.
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
}

/// Moves the pointer by a number of pixels.
pub fn move_by(dx: i32, dy: i32) {
    if dx != 0 || dy != 0 {
        send(dx, dy, 0, MOUSEEVENTF_MOVE);
    }
}

/// Presses or releases the left (or right) mouse button.
pub fn button(right: bool, down: bool) {
    let flags = match (right, down) {
        (false, true) => MOUSEEVENTF_LEFTDOWN,
        (false, false) => MOUSEEVENTF_LEFTUP,
        (true, true) => MOUSEEVENTF_RIGHTDOWN,
        (true, false) => MOUSEEVENTF_RIGHTUP,
    };
    send(0, 0, 0, flags);
}

/// Scrolls; 120 is one notch, positive is up.
pub fn scroll(amount: i32) {
    if amount != 0 {
        send(0, 0, amount, MOUSEEVENTF_WHEEL);
    }
}

/// Opens Windows' on-screen keyboard, or closes it if it is open. It never takes focus, so it
/// types into whichever window is in front.
pub fn toggle_keyboard() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, SW_SHOWNORMAL, WM_CLOSE};
    let class: Vec<u16> = "OSKMainClass\0".encode_utf16().collect();
    // SAFETY: NUL-terminated strings; the window handle is only posted to.
    unsafe {
        let open = FindWindowW(class.as_ptr(), std::ptr::null());
        if !open.is_null() {
            PostMessageW(open, WM_CLOSE, 0, 0);
            return;
        }
        // osk.exe needs UI access, which only ShellExecute grants (CreateProcess refuses it).
        let (verb, file) =
            ("open\0".encode_utf16().collect::<Vec<u16>>(), "osk.exe\0".encode_utf16().collect::<Vec<u16>>());
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}
