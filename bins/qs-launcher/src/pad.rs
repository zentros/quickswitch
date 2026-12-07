//! Xbox-style controllers through XInput, polled on a background thread.
//!
//! The Guide (Xbox) button isn't in the public XInput API; `XInputGetStateEx` (ordinal 100 of
//! xinput1_4.dll) reports it. Windows Game Bar and Steam may react to it too: turn off "Open Game
//! Bar using this button on a controller" in Windows settings. Holding View + Menu works as Guide
//! on any controller.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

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

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Gamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct State {
    packet: u32,
    pad: Gamepad,
}

type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

const UP: u16 = 0x0001;
const DOWN: u16 = 0x0002;
const LEFT: u16 = 0x0004;
const RIGHT: u16 = 0x0008;
const MENU: u16 = 0x0010;
const VIEW: u16 = 0x0020;
const LB: u16 = 0x0100;
const RB: u16 = 0x0200;
const GUIDE: u16 = 0x0400;
const A: u16 = 0x1000;
const B: u16 = 0x2000;
const X: u16 = 0x4000;
const Y: u16 = 0x8000;
const STICK: i16 = 16_000;
/// Holding View + Menu this long counts as Guide.
const COMBO_HOLD: Duration = Duration::from_millis(600);
const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_EVERY: Duration = Duration::from_millis(110);

/// Pointer mode: the controller drives the mouse (left stick moves, A clicks, B right-clicks,
/// right stick scrolls, Y shows the touch keyboard; Menu turns it off). Only Guide still reaches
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
    use qs_platform_windows::pointer;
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
    if pressed & Y != 0 {
        // The keyboard can take a moment to start; don't hold up the controller.
        std::thread::spawn(|| {
            let _ = pointer::toggle_keyboard();
        });
    }
}

fn load() -> Option<GetState> {
    let name: Vec<u16> = "xinput1_4.dll\0".encode_utf16().collect();
    // SAFETY: loading a system DLL; ordinal 100 is XInputGetStateEx, named export is the fallback.
    unsafe {
        let lib = LoadLibraryW(name.as_ptr());
        if lib.is_null() {
            return None;
        }
        let f = GetProcAddress(lib, 100usize as *const u8)
            .or_else(|| GetProcAddress(lib, c"XInputGetState".as_ptr().cast()))?;
        Some(std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(f))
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
    let Some(get) = load() else { return };
    std::thread::Builder::new()
        .name("gamepad".into())
        .spawn(move || {
            let mut prev = [0u16; 4];
            let mut connected = [true; 4];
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
                for slot in 0..4u32 {
                    let i = slot as usize;
                    if !connected[i] && !probe {
                        continue;
                    }
                    let mut st = State::default();
                    // SAFETY: st is a valid XINPUT_STATE-sized buffer.
                    connected[i] = unsafe { get(slot, &mut st) } == 0;
                    let now = if connected[i] { held(&st.pad) } else { 0 };
                    let pressed = now & !prev[i];
                    let released = prev[i] & !now;
                    prev[i] = now;
                    any |= now;
                    if POINTER.load(Ordering::Relaxed) {
                        if connected[i] {
                            drive_pointer(&st.pad, pressed, released, &mut acc);
                        }
                        if pressed & GUIDE != 0 {
                            let _ = tx.send(Button::Guide);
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
