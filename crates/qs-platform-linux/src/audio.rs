//! Sound on Linux: PipeWire, in phase 7. Until then muting frozen games and the sound settings
//! report that they aren't available.

use qs_platform::{Error, Result};

fn later() -> Error {
    Error::Unsupported("sound settings on Linux come in a later update".into())
}

/// Mutes or unmutes the sound of `pids`; returns how many streams changed.
pub fn set_muted(_pids: &[u32], _muted: bool) -> Result<usize> {
    Err(later())
}

/// A sound output (speakers, headphones, a TV over HDMI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

pub fn outputs() -> Result<Vec<Output>> {
    Err(later())
}

pub fn set_default_output(_id: &str) -> Result<()> {
    Err(later())
}

/// Master volume (0.0 to 1.0) and whether it is muted.
pub fn volume() -> Result<(f32, bool)> {
    Err(later())
}

pub fn set_volume(_level: f32) -> Result<()> {
    Err(later())
}

pub fn set_output_muted(_muted: bool) -> Result<()> {
    Err(later())
}
