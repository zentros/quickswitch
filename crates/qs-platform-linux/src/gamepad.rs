//! Controllers on Linux: SDL3 gamepads, in phase 3. The state uses XInput's layout so the
//! launcher's controller code is shared with Windows.

/// One controller's state, in XInput's layout.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gamepad {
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

pub const SLOTS: u32 = 4;

pub struct Pads(());

impl Pads {
    /// `None` until phase 3: the launcher works with the keyboard meanwhile.
    pub fn open() -> Option<Self> {
        None
    }

    pub fn read(&self, _slot: u32) -> Option<Gamepad> {
        None
    }
}
