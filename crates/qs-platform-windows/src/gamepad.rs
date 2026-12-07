//! Xbox-style controllers through XInput.
//!
//! The Guide (Xbox) button isn't in the public XInput API; `XInputGetStateEx` (ordinal 100 of
//! xinput1_4.dll) reports it.

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// One controller's state, in XInput's layout (the Linux backend fills the same fields).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gamepad {
    /// The `buttons` bits below.
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

pub mod buttons {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const MENU: u16 = 0x0010;
    pub const VIEW: u16 = 0x0020;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// How many controllers can be connected at once.
pub const SLOTS: u32 = 4;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct State {
    packet: u32,
    pad: Gamepad,
}

type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

/// Reads controllers. `None` from [`Pads::open`] when XInput isn't available.
pub struct Pads(GetState);

impl Pads {
    pub fn open() -> Option<Self> {
        let name: Vec<u16> = "xinput1_4.dll\0".encode_utf16().collect();
        // SAFETY: loading a system DLL; ordinal 100 is XInputGetStateEx, named export is the fallback.
        unsafe {
            let lib = LoadLibraryW(name.as_ptr());
            if lib.is_null() {
                return None;
            }
            let f = GetProcAddress(lib, 100usize as *const u8)
                .or_else(|| GetProcAddress(lib, c"XInputGetState".as_ptr().cast()))?;
            Some(Self(std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f)))
        }
    }

    /// The controller in `slot` (0 to [`SLOTS`] - 1), or `None` if none is connected there.
    /// Querying an empty slot is slow, so callers check those less often.
    pub fn read(&self, slot: u32) -> Option<Gamepad> {
        let mut st = State::default();
        // SAFETY: st is a valid XINPUT_STATE-sized buffer.
        (unsafe { (self.0)(slot, &mut st) } == 0).then_some(st.pad)
    }
}
