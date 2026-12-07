//! The controller mouse on Linux: a `uinput` virtual mouse, in phase 3.

pub fn move_by(_dx: i32, _dy: i32) {}

pub fn button(_right: bool, _down: bool) {}

pub fn scroll(_amount: i32) {}

pub fn toggle_keyboard() -> qs_platform::Result<()> {
    Err(qs_platform::Error::Unsupported("the on-screen keyboard on Linux comes in a later update".into()))
}
