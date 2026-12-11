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

pub fn spawn(m: Arc<crate::manager::Manager>) {
    let mask = match qs_core::chord::parse(&m.settings.controller_shortcut) {
        Ok(mask) => mask,
        Err(e) => {
            crate::log!("controller shortcut '{}' is not valid ({e}); using View+Menu", m.settings.controller_shortcut);
            bits::VIEW | bits::MENU
        }
    };
    let hold = Duration::from_millis(m.settings.controller_hold_ms);
    let Some(pads) = Pads::open() else {
        crate::log!("can't read controllers (no access to /dev/input?): the controller shortcut is off");
        return;
    };
    crate::log!("controller shortcut: hold {} for {} ms", qs_core::chord::name(mask), hold.as_millis());
    std::thread::Builder::new()
        .name("controller".into())
        .spawn(move || {
            let mut chord = Chord::new(mask, hold);
            loop {
                let now = Instant::now();
                // Every controller together: Steam Input's virtual pad mirrors the real one, and
                // either may report the press first; the chord still fires once.
                let all = (0..SLOTS).filter_map(|s| pads.read(s)).fold(0, |a, p| a | held(&p));
                if chord.update(all, now) {
                    crate::log!("shortcut pressed");
                    let m = m.clone();
                    std::thread::spawn(move || {
                        let r = m.toggle(now);
                        crate::log!("shortcut → {r:?}");
                    });
                }
                std::thread::sleep(POLL);
            }
        })
        .expect("spawn controller thread");
}
