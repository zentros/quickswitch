//! Driving the mouse and keyboard from a controller: moving the pointer, clicking, scrolling,
//! and Windows' touch keyboard for typing into other programs (a store's sign-in, say).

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

mod tip {
    #![allow(non_snake_case)]
    /// The touch keyboard's "show or hide" switch (what the taskbar's keyboard button calls).
    #[windows::core::interface("37c994e7-432b-4834-a2f7-dce1f13b834b")]
    pub unsafe trait ITipInvocation: windows::core::IUnknown {
        fn Toggle(&self, wnd: windows::Win32::Foundation::HWND) -> windows::core::HRESULT;
    }

    pub fn toggle(t: &ITipInvocation) -> windows::core::Result<()> {
        let desktop = windows::Win32::Foundation::HWND(
            // SAFETY: no arguments; returns the desktop window.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow() },
        );
        // SAFETY: a live interface; the desktop window is always valid.
        unsafe { t.Toggle(desktop).ok() }
    }
}

const UI_HOST_NO_LAUNCH: windows::core::GUID = windows::core::GUID::from_u128(0x4ce576fa_83dc_4f88_951c_9d0782b4e376);

fn invocation() -> windows::core::Result<tip::ITipInvocation> {
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    // SAFETY: joining the multithreaded apartment; the object is released when dropped.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&UI_HOST_NO_LAUNCH, None, CLSCTX_LOCAL_SERVER)
    }
}

/// Whether the launcher shows its own keyboard for the controller mouse. Not on Windows: the
/// touch keyboard (`toggle_keyboard`) types into any window.
pub fn own_keyboard() -> bool {
    false
}

/// Only used where the launcher shows its own keyboard (Linux's gamescope session).
pub fn type_text(_text: &str) -> qs_platform::Result<()> {
    Err(qs_platform::Error::Unsupported("Windows types through its touch keyboard".into()))
}

/// Shows Windows' touch keyboard, or hides it if it is showing. It never takes focus, so it
/// types into whichever window is in front, and the controller mouse can press its keys and
/// close it. (The older On-Screen Keyboard, osk.exe, runs with raised rights: the controller
/// mouse can't click it and programs can't close it.)
pub fn toggle_keyboard() -> qs_platform::Result<()> {
    let err = |e: windows::core::Error| qs_platform::Error::Other(format!("touch keyboard: {e}"));
    let t = match invocation() {
        Ok(t) => t,
        Err(_) => {
            // Its host isn't running yet: start it and ask again.
            let file: Vec<u16> =
                r"C:\Program Files\Common Files\microsoft shared\ink\TabTip.exe".encode_utf16().chain([0]).collect();
            let verb: Vec<u16> = "open\0".encode_utf16().collect();
            // SAFETY: NUL-terminated strings.
            unsafe {
                windows_sys::Win32::UI::Shell::ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
                )
            };
            std::thread::sleep(std::time::Duration::from_millis(600));
            invocation().map_err(err)?
        }
    };
    tip::toggle(&t).map_err(err)
}
