//! Controllers, polled on a background thread (XInput on Windows; see `os::gamepad`).
//!
//! Windows Game Bar and Steam may react to the Guide button too: turn off "Open Game Bar using
//! this button on a controller" in Windows settings. Holding View + Menu works as Guide
//! on any controller.

use crate::os::gamepad::{Gamepad, Pads, SLOTS, buttons::*};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    Menu,
    View,
    Guide,
    Lb,
    Rb,
}

const STICK: i16 = 16_000;
/// Holding View + Menu this long counts as Guide.
const COMBO_HOLD: Duration = Duration::from_millis(600);
const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_EVERY: Duration = Duration::from_millis(110);

/// Pointer mode: the controller drives the mouse (left stick moves, A clicks, B right-clicks,
/// right stick scrolls, Y shows the on-screen keyboard; Menu turns it off). Only Guide still reaches
/// the launcher.
pub static POINTER: AtomicBool = AtomicBool::new(false);
/// Pointer speed at full tilt, in pixels per poll (every 16 ms).
const POINTER_SPEED: f32 = 24.0;
const POINTER_DEAD: f32 = 7_000.0;

/// How far a stick is pushed past the dead zone, -1.0 to 1.0, curved for fine control.
fn tilt(v: i16) -> f32 {
    let v = f32::from(v);
    let m = ((v.abs() - POINTER_DEAD) / (32_767.0 - POINTER_DEAD)).clamp(0.0, 1.0);
    m * m * v.signum()
}

/// Pointer mode for one controller: moves, clicks and scrolls. `acc` keeps the fractions of a
/// pixel (and of a scroll step) between polls.
fn drive_pointer(p: &Gamepad, pressed: u16, released: u16, acc: &mut [f32; 3]) {
    use crate::os::pointer;
    acc[0] += tilt(p.lx) * POINTER_SPEED;
    acc[1] -= tilt(p.ly) * POINTER_SPEED;
    acc[2] += tilt(p.ry) * 30.0;
    let (dx, dy, wheel) = (acc[0].trunc(), acc[1].trunc(), acc[2].trunc());
    acc[0] -= dx;
    acc[1] -= dy;
    acc[2] -= wheel;
    pointer::move_by(dx as i32, dy as i32);
    pointer::scroll(wheel as i32);
    for (mask, right) in [(A, false), (B, true)] {
        if pressed & mask != 0 {
            pointer::button(right, true);
        }
        if released & mask != 0 {
            pointer::button(right, false);
        }
    }
    if pressed & Y != 0 && !pointer::own_keyboard() {
        // The keyboard can take a moment to start; don't hold up the controller.
        std::thread::spawn(|| {
            let _ = pointer::toggle_keyboard();
        });
    }
}

/// Directions as buttons: d-pad or left stick.
fn held(p: &Gamepad) -> u16 {
    let mut b = p.buttons;
    if p.ly > STICK {
        b |= UP;
    }
    if p.ly < -STICK {
        b |= DOWN;
    }
    if p.lx < -STICK {
        b |= LEFT;
    }
    if p.lx > STICK {
        b |= RIGHT;
    }
    b
}

/// Polls all four controller slots forever and sends button presses (with repeat for
/// directions). Unplugged slots are checked once a second, since querying them is slow.
pub fn spawn(tx: Sender<Button>, wake: impl Fn() + Send + 'static) {
    let Some(pads) = Pads::open() else { return };
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || {
            let mut prev = [0u16; SLOTS as usize];
            let mut connected = [true; SLOTS as usize];
            // Connected as last logged.
            let mut seen = [false; SLOTS as usize];
            let mut last_probe = Instant::now();
            let mut repeat: Option<(u16, Instant)> = None;
            let mut combo_since: Option<Instant> = None;
            let mut combo_fired = false;
            let mut acc = [0f32; 3];
            loop {
                let probe = last_probe.elapsed() > Duration::from_secs(1);
                if probe {
                    last_probe = Instant::now();
                }
                let mut any = 0u16;
                let mut sent = false;
                for slot in 0..SLOTS {
                    let i = slot as usize;
                    if !connected[i] && !probe {
                        continue;
                    }
                    let pad = pads.read(slot);
                    if pad.is_some() != seen[i] {
                        seen[i] = pad.is_some();
                        eprintln!(
                            "QS Launcher: controller {} {}",
                            slot + 1,
                            if pad.is_some() { "connected" } else { "disconnected" }
                        );
                    }
                    connected[i] = pad.is_some();
                    let now = pad.as_ref().map_or(0, held);
                    let pressed = now & !prev[i];
                    let released = prev[i] & !now;
                    prev[i] = now;
                    any |= now;
                    if POINTER.load(Ordering::Relaxed) {
                        if let Some(p) = &pad {
                            drive_pointer(p, pressed, released, &mut acc);
                        }
                        if pressed & GUIDE != 0 {
                            let _ = tx.send(Button::Guide);
                            sent = true;
                        }
                        // No system keyboard (gamescope): the launcher shows its own.
                        if pressed & Y != 0 && crate::os::pointer::own_keyboard() {
                            let _ = tx.send(Button::Y);
                            sent = true;
                        }
                        // Menu turns it off too (Guide can be taken by Steam or Game Bar).
                        if pressed & MENU != 0 {
                            POINTER.store(false, Ordering::Relaxed);
                            sent = true;
                        }
                        repeat = None;
                        continue;
                    }
                    for (mask, b) in [
                        (UP, Button::Up),
                        (DOWN, Button::Down),
                        (LEFT, Button::Left),
                        (RIGHT, Button::Right),
                        (A, Button::A),
                        (B, Button::B),
                        (X, Button::X),
                        (Y, Button::Y),
                        (MENU, Button::Menu),
                        (VIEW, Button::View),
                        (GUIDE, Button::Guide),
                        (LB, Button::Lb),
                        (RB, Button::Rb),
                    ] {
                        if pressed & mask != 0 {
                            let _ = tx.send(b);
                            sent = true;
                            if mask & (UP | DOWN | LEFT | RIGHT) != 0 {
                                repeat = Some((mask, Instant::now() + REPEAT_DELAY));
                            }
                        }
                    }
                }
                // Held direction: repeat.
                if let Some((mask, at)) = repeat {
                    if any & mask == 0 {
                        repeat = None;
                    } else if Instant::now() >= at {
                        let b = match mask {
                            UP => Button::Up,
                            DOWN => Button::Down,
                            LEFT => Button::Left,
                            _ => Button::Right,
                        };
                        let _ = tx.send(b);
                        sent = true;
                        repeat = Some((mask, Instant::now() + REPEAT_EVERY));
                    }
                }
                // View + Menu held: Guide.
                if any & (VIEW | MENU) == (VIEW | MENU) {
                    let since = *combo_since.get_or_insert_with(Instant::now);
                    if !combo_fired && since.elapsed() >= COMBO_HOLD {
                        combo_fired = true;
                        let _ = tx.send(Button::Guide);
                        sent = true;
                    }
                } else {
                    combo_since = None;
                    combo_fired = false;
                }
                if sent {
                    wake();
                }
                std::thread::sleep(Duration::from_millis(16));
            }
        })
        .expect("spawn gamepad thread");
}
