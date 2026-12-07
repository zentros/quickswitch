//! Controller battery on Linux: UPower, in phase 7.

/// A controller's battery, in percent, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub name: String,
    pub percent: u8,
}

pub fn controller() -> Option<Battery> {
    None
}
