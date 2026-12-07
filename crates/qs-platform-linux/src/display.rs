//! Brightness on Linux: gamescope's picture gain, which (like the gamma ramp on Windows) works on
//! any display, TVs included. Outside gamescope there is nothing that works everywhere.

use qs_platform::{Error, Result};

/// The same range as on Windows, so the slider looks and behaves the same.
pub const MIN_BRIGHTNESS: f32 = 0.5;

/// Sets the brightness (`MIN_BRIGHTNESS`–1.0) of the screen.
pub fn set_brightness(_window: isize, level: f32) -> Result<()> {
    let level = level.clamp(MIN_BRIGHTNESS, 1.0);
    match crate::x11::x() {
        Some(x) if x.set_gain(level) => Ok(()),
        _ => Err(Error::Unsupported("brightness works in the QS Launcher session (gamescope)".into())),
    }
}
