//! The freeze cover (a picture of the game's last frame over its window) is a Windows fix for
//! hidden windows leaving a black hole. Under gamescope the launcher switches focus to itself
//! before freezing (docs/LINUX.md §3), so nothing needs covering.

use crate::os::system::{RECT, Shot};
use std::sync::Arc;

pub struct Cover(());

// Same lifetime contract as the Windows cover, which fades out when dropped.
impl Drop for Cover {
    fn drop(&mut self) {}
}

/// Never shown on Linux.
pub fn show(_shot: Arc<Shot>, _rect: RECT) -> Option<Cover> {
    None
}
