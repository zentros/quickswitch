//! The controller shortcut, read straight from the controllers (evdev through gilrs; Steam
//! Input keeps working, as nothing is grabbed). Polled every 8 ms into a [`Chord`] detector:
//! it fires once per hold and re-arms only when a button is let go, so a held shortcut can't
//! repeat and presses can't pile up while something else is busy. The action runs on a thread
//! of its own, so the polling never waits for it.

use qs_core::chord::{Chord, bits};
use qs_platform_linux::gamepad::{Gamepad, Pads, SLOTS};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(8);
const TRIGGER: u8 = 128;

fn held(p: &Gamepad) -> u32 {
    let mut b = u32::from(p.buttons);
    if p.left_trigger > TRIGGER {
        b |= bits::LT;
    }
    if p.right_trigger > TRIGGER {
        b |= bits::RT;
    }
    b
}

/// What a held shortcut does.
#[derive(Clone, Copy)]
enum Action {
    /// Suspend the game in front, or resume one.
    Toggle,
    /// Couch mode <-> desktop (`qs-couch toggle`).
    Couch,
}

fn parse(setting: &str, name: &str) -> Option<u32> {
    if setting.trim().is_empty() {
        return None;
    }
    match qs_core::chord::parse(setting) {
        Ok(mask) => Some(mask),
        Err(e) => {
            crate::log!("{name} '{setting}' is not valid ({e}); it is off");
            None
        }
    }
}

pub fn spawn(m: Arc<crate::manager::Manager>) {
    let hold = Duration::from_millis(m.settings.controller_hold_ms);
    let toggle = parse(&m.settings.controller_shortcut, "controller shortcut").unwrap_or(bits::VIEW | bits::MENU);
    // Couch mode works on any desktop (qs-couch adapts to it); the shortcut is on if it is set.
    let couch = parse(&m.settings.couch_shortcut, "couch shortcut");
    let Some(pads) = Pads::open() else {
        crate::log!("can't read controllers (no access to /dev/input?): the controller shortcuts are off");
        return;
    };
    crate::log!("controller shortcut: hold {} for {} ms", qs_core::chord::name(toggle), hold.as_millis());
    if let Some(c) = couch {
        crate::log!("couch shortcut: hold {} (couch mode <-> desktop)", qs_core::chord::name(c));
        if c & toggle == toggle || c & toggle == c {
            crate::log!("the couch shortcut overlaps the controller shortcut: holding one may fire both");
        }
    }
    let mut chords: Vec<(Chord, Action)> = vec![(Chord::new(toggle, hold), Action::Toggle)];
    if let Some(c) = couch {
        chords.push((Chord::new(c, hold), Action::Couch));
    }
    std::thread::Builder::new()
        .name("controller".into())
        .spawn(move || {
            loop {
                let now = Instant::now();
                // Every controller together: Steam Input's virtual pad mirrors the real one, and
                // either may report the press first; a chord still fires once.
                let per: Vec<(u32, u32)> = (0..SLOTS).filter_map(|s| pads.read(s).map(|p| (s, held(&p)))).collect();
                let all = per.iter().fold(0, |a, p| a | p.1);
                for (chord, action) in chords.iter_mut() {
                    if !chord.update(all, now) {
                        continue;
                    }
                    // Which controller held what: Steam Input's virtual pad can press buttons
                    // of its own (for example while Steam's interface opens).
                    let who: Vec<String> = per
                        .iter()
                        .filter(|p| p.1 != 0)
                        .map(|(s, b)| format!("controller {s}: {}", qs_core::chord::name(*b)))
                        .collect();
                    crate::log!("buttons held: {}", who.join("; "));
                    let m = m.clone();
                    let action = *action;
                    std::thread::spawn(move || match action {
                        Action::Toggle if m.follows_steam() => {
                            crate::log!("shortcut pressed: not used here, Steam's Guide button suspends and Resume resumes");
                        }
                        Action::Toggle => {
                            crate::log!("shortcut pressed");
                            let r = m.toggle(now);
                            crate::log!("shortcut → {r:?}");
                        }
                        Action::Couch => {
                            crate::log!("couch shortcut pressed");
                            crate::couch::toggle();
                        }
                    });
                }
                std::thread::sleep(POLL);
            }
        })
        .expect("spawn controller thread");
}
