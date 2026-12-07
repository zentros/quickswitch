//! Brightness on Linux, in phase 7.

use qs_platform::{Error, Result};

pub const MIN_BRIGHTNESS: f32 = 0.5;

pub fn set_brightness(_window: isize, _level: f32) -> Result<()> {
    Err(Error::Unsupported("brightness on Linux comes in a later update".into()))
}
