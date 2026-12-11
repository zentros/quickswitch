//! Controllers on Linux, through gilrs: evdev devices with SDL's controller database, so Xbox,
//! PlayStation, Switch and most other pads report the same buttons. The state uses XInput's
//! layout so the launcher's controller code is shared with Windows.
//!
//! The Guide button is `BTN_MODE` (the Xbox, PS or Home button).

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One controller's state, in XInput's layout.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Gamepad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

pub mod buttons {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const MENU: u16 = 0x0010;
    pub const VIEW: u16 = 0x0020;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

pub const SLOTS: u32 = 4;

type Slots = [Option<Gamepad>; SLOTS as usize];

/// Reads controllers. gilrs runs on its own thread (it isn't `Send`); `read` returns its latest
/// snapshot, plus every button pressed since the last `read` even if it was already let go
/// again: a quick tap between two reads is never lost.
pub struct Pads(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    now: Slots,
    /// Buttons pressed since the last read, per slot.
    tapped: [u16; SLOTS as usize],
}

impl Pads {
    /// `None` if the input devices can't be read at all.
    pub fn open() -> Option<Self> {
        let slots: Arc<Mutex<State>> = Arc::default();
        let (ok_tx, ok_rx) = std::sync::mpsc::channel();
        let out = slots.clone();
        std::thread::Builder::new()
            .name("gilrs".into())
            .spawn(move || {
                let mut gilrs = match gilrs::Gilrs::new() {
                    Ok(g) => g,
                    Err(gilrs::Error::NotImplemented(g)) => g,
                    Err(_) => {
                        let _ = ok_tx.send(false);
                        return;
                    }
                };
                let _ = ok_tx.send(true);
                loop {
                    // Events update gilrs's own state. Publish after every one: waiting for a
                    // quiet moment never came while a stick or trigger was moving (each axis
                    // wobble is an event), and presses were lost or held back meanwhile.
                    let _ = gilrs.next_event_blocking(Some(Duration::from_millis(8)));
                    while gilrs.next_event().is_some() {}
                    let mut now: Slots = Default::default();
                    for (slot, (_, pad)) in now.iter_mut().zip(gilrs.gamepads()) {
                        *slot = Some(state(&pad));
                    }
                    let mut st = out.lock().unwrap();
                    for (i, pad) in now.iter().enumerate() {
                        st.tapped[i] |= pad.map_or(0, |p| p.buttons);
                    }
                    st.now = now;
                }
            })
            .ok()?;
        ok_rx.recv().unwrap_or(false).then_some(Self(slots))
    }

    /// The controller in `slot` (0 to [`SLOTS`] - 1), in connection order.
    pub fn read(&self, slot: u32) -> Option<Gamepad> {
        let mut st = self.0.lock().unwrap();
        let i = slot as usize;
        let mut pad = st.now.get(i).copied().flatten()?;
        // A tap that came and went since the last read still shows as held this once.
        pad.buttons |= std::mem::take(&mut st.tapped[i]);
        Some(pad)
    }
}

fn state(pad: &gilrs::Gamepad<'_>) -> Gamepad {
    use buttons::*;
    use gilrs::{Axis, Button};
    let mut b = 0u16;
    for (button, bit) in [
        (Button::DPadUp, UP),
        (Button::DPadDown, DOWN),
        (Button::DPadLeft, LEFT),
        (Button::DPadRight, RIGHT),
        (Button::Start, MENU),
        (Button::Select, VIEW),
        (Button::LeftTrigger, LB),
        (Button::RightTrigger, RB),
        (Button::Mode, GUIDE),
        (Button::South, A),
        (Button::East, B),
        (Button::West, X),
        (Button::North, Y),
    ] {
        if pad.is_pressed(button) {
            b |= bit;
        }
    }
    let stick = |a: Axis| (pad.value(a).clamp(-1.0, 1.0) * 32_767.0) as i16;
    let trigger = |t: Button| pad.button_data(t).map_or(0, |d| (d.value().clamp(0.0, 1.0) * 255.0) as u8);
    Gamepad {
        buttons: b,
        left_trigger: trigger(Button::LeftTrigger2),
        right_trigger: trigger(Button::RightTrigger2),
        // gilrs and XInput both count "up" as positive.
        lx: stick(Axis::LeftStickX),
        ly: stick(Axis::LeftStickY),
        rx: stick(Axis::RightStickX),
        ry: stick(Axis::RightStickY),
    }
}
