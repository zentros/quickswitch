//! Controller shortcuts: a set of buttons held together for a moment (no I/O).
//!
//! The detector works on snapshots of the buttons held right now, so a press can never be
//! queued and replayed later: a shortcut fires once when its buttons have all been held for
//! [`Chord::hold`], and fires again only after one of them was let go. Holding it down longer
//! does nothing more.
//!
//! Button bits use XInput's layout (the same on Windows and Linux, see `os::gamepad::buttons`),
//! with the triggers above the 16 button bits.

use std::time::{Duration, Instant};

pub mod bits {
    pub const UP: u32 = 0x0001;
    pub const DOWN: u32 = 0x0002;
    pub const LEFT: u32 = 0x0004;
    pub const RIGHT: u32 = 0x0008;
    pub const MENU: u32 = 0x0010;
    pub const VIEW: u32 = 0x0020;
    pub const LSTICK: u32 = 0x0040;
    pub const RSTICK: u32 = 0x0080;
    pub const LB: u32 = 0x0100;
    pub const RB: u32 = 0x0200;
    pub const GUIDE: u32 = 0x0400;
    pub const A: u32 = 0x1000;
    pub const B: u32 = 0x2000;
    pub const X: u32 = 0x4000;
    pub const Y: u32 = 0x8000;
    pub const LT: u32 = 0x1_0000;
    pub const RT: u32 = 0x2_0000;
}

/// Names accepted in a shortcut like `"View+Menu"`, with the usual aliases.
const NAMES: &[(&str, u32)] = &[
    ("up", bits::UP),
    ("down", bits::DOWN),
    ("left", bits::LEFT),
    ("right", bits::RIGHT),
    ("menu", bits::MENU),
    ("start", bits::MENU),
    ("view", bits::VIEW),
    ("back", bits::VIEW),
    ("select", bits::VIEW),
    ("ls", bits::LSTICK),
    ("l3", bits::LSTICK),
    ("rs", bits::RSTICK),
    ("r3", bits::RSTICK),
    ("lb", bits::LB),
    ("l1", bits::LB),
    ("rb", bits::RB),
    ("r1", bits::RB),
    ("guide", bits::GUIDE),
    ("home", bits::GUIDE),
    ("a", bits::A),
    ("b", bits::B),
    ("x", bits::X),
    ("y", bits::Y),
    ("lt", bits::LT),
    ("l2", bits::LT),
    ("rt", bits::RT),
    ("r2", bits::RT),
];

/// Parses `"View+Menu"` (case-insensitive, `+` or spaces between names) into button bits.
pub fn parse(s: &str) -> Result<u32, String> {
    let mut mask = 0;
    for part in s.split(|c: char| c == '+' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let p = part.to_ascii_lowercase();
        let bit = NAMES.iter().find(|(n, _)| *n == p).map(|(_, b)| *b).ok_or_else(|| {
            format!("unknown controller button '{part}' (use names like A, B, X, Y, LB, RB, LT, RT, View, Menu, Guide, Up, LS)")
        })?;
        mask |= bit;
    }
    if mask == 0 {
        return Err("a controller shortcut needs at least one button".into());
    }
    Ok(mask)
}

/// The canonical name of a shortcut, e.g. `"View+Menu"`.
pub fn name(mask: u32) -> String {
    const CANON: &[(&str, u32)] = &[
        ("Guide", bits::GUIDE),
        ("View", bits::VIEW),
        ("Menu", bits::MENU),
        ("LB", bits::LB),
        ("RB", bits::RB),
        ("LT", bits::LT),
        ("RT", bits::RT),
        ("LS", bits::LSTICK),
        ("RS", bits::RSTICK),
        ("A", bits::A),
        ("B", bits::B),
        ("X", bits::X),
        ("Y", bits::Y),
        ("Up", bits::UP),
        ("Down", bits::DOWN),
        ("Left", bits::LEFT),
        ("Right", bits::RIGHT),
    ];
    CANON.iter().filter(|(_, b)| mask & b != 0).map(|(n, _)| *n).collect::<Vec<_>>().join("+")
}

#[derive(Debug, Clone)]
pub struct Chord {
    pub mask: u32,
    pub hold: Duration,
    since: Option<Instant>,
    fired: bool,
}

impl Chord {
    pub fn new(mask: u32, hold: Duration) -> Self {
        Self { mask, hold, since: None, fired: false }
    }

    /// Feed the buttons held at `now`. True exactly once per hold of the whole chord.
    pub fn update(&mut self, held: u32, now: Instant) -> bool {
        if held & self.mask != self.mask {
            self.since = None;
            self.fired = false;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if !self.fired && now.saturating_duration_since(since) >= self.hold {
            self.fired = true;
            return true;
        }
        false
    }

    /// The chord is held down right now (fired or still counting).
    pub fn engaged(&self) -> bool {
        self.since.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::bits::*;
    use super::*;

    const HOLD: Duration = Duration::from_millis(500);

    #[test]
    fn parses_names_and_aliases() {
        assert_eq!(parse("View+Menu").unwrap(), VIEW | MENU);
        assert_eq!(parse("select + start").unwrap(), VIEW | MENU);
        assert_eq!(parse("LB RB Y").unwrap(), LB | RB | Y);
        assert!(parse("View+Jump").is_err());
        assert!(parse("").is_err());
        assert_eq!(name(VIEW | MENU), "View+Menu");
    }

    #[test]
    fn fires_once_after_the_hold() {
        let t0 = Instant::now();
        let mut c = Chord::new(VIEW | MENU, HOLD);
        assert!(!c.update(VIEW | MENU, t0));
        assert!(!c.update(VIEW | MENU, t0 + Duration::from_millis(499)));
        assert!(c.update(VIEW | MENU, t0 + HOLD));
        // Held for ten more seconds: never again.
        for ms in (600..10_000).step_by(16) {
            assert!(!c.update(VIEW | MENU | A, t0 + Duration::from_millis(ms)));
        }
    }

    #[test]
    fn releasing_one_button_rearms() {
        let t0 = Instant::now();
        let mut c = Chord::new(VIEW | MENU, HOLD);
        c.update(VIEW | MENU, t0);
        assert!(c.update(VIEW | MENU, t0 + HOLD));
        assert!(!c.update(VIEW, t0 + HOLD * 2));
        assert!(!c.engaged());
        let t1 = t0 + HOLD * 3;
        c.update(VIEW | MENU, t1);
        assert!(c.update(VIEW | MENU, t1 + HOLD));
    }

    #[test]
    fn a_short_tap_does_nothing() {
        let t0 = Instant::now();
        let mut c = Chord::new(VIEW | MENU, HOLD);
        c.update(VIEW | MENU, t0);
        assert!(!c.update(0, t0 + Duration::from_millis(100)));
        assert!(!c.update(VIEW | MENU, t0 + Duration::from_millis(700)));
    }

    #[test]
    fn zero_hold_fires_on_the_press_edge() {
        let t0 = Instant::now();
        let mut c = Chord::new(GUIDE, Duration::ZERO);
        assert!(c.update(GUIDE, t0));
        assert!(!c.update(GUIDE, t0));
        c.update(0, t0);
        assert!(c.update(GUIDE, t0));
    }
}
