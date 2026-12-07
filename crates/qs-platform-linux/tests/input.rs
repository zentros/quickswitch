//! Controller input end to end: a virtual Xbox 360 pad made through uinput is read back by the
//! launcher's gamepad reader, and the controller mouse shows up as an input device.
//!
//! Needs a writable `/dev/uinput` and readable `/dev/input/event*` (CI sets both up); skipped
//! otherwise.
#![cfg(target_os = "linux")]

mod common;

use common::*;
use qs_platform_linux::gamepad::{Pads, buttons};
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

fn wait_for(pads: &Pads, what: &str, ok: impl Fn(u16, i16) -> bool) {
    let t0 = Instant::now();
    loop {
        if let Some(p) = pads.read(0)
            && ok(p.buttons, p.lx)
        {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "{what}: last state {:?}", pads.read(0));
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn virtual_xbox_pad_is_read_like_xinput() {
    let Some(mut dev) = virtual_pad() else {
        return skip("/dev/uinput isn't writable");
    };
    let pads = Pads::open().expect("gilrs couldn't start");
    // gilrs finds new devices through udev; give it a moment.
    let t0 = Instant::now();
    while pads.read(0).is_none() {
        if t0.elapsed() > Duration::from_secs(5) {
            return skip("the virtual pad isn't readable (check /dev/input/event* permissions)");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    emit(&mut dev, &[(EV_KEY, BTN_SOUTH, 1)]);
    wait_for(&pads, "A pressed", |b, _| b & buttons::A != 0);
    emit(&mut dev, &[(EV_KEY, BTN_SOUTH, 0), (EV_KEY, BTN_MODE, 1)]);
    wait_for(&pads, "Guide pressed, A released", |b, _| b & buttons::GUIDE != 0 && b & buttons::A == 0);
    emit(&mut dev, &[(EV_KEY, BTN_MODE, 0), (EV_KEY, BTN_START, 1), (EV_KEY, BTN_TL, 1)]);
    wait_for(&pads, "Menu and LB", |b, _| b & buttons::MENU != 0 && b & buttons::LB != 0);
    emit(&mut dev, &[(EV_KEY, BTN_START, 0), (EV_KEY, BTN_TL, 0), (EV_ABS, ABS_HAT0Y, -1)]);
    wait_for(&pads, "d-pad up", |b, _| b & buttons::UP != 0);
    emit(&mut dev, &[(EV_ABS, ABS_HAT0Y, 0), (EV_ABS, ABS_X, 30000)]);
    wait_for(&pads, "left stick right", |_, lx| lx > 20000);
}

#[test]
fn controller_mouse_is_an_input_device() {
    if OpenOptions::new().write(true).open("/dev/uinput").is_err() {
        return skip("/dev/uinput isn't writable");
    }
    qs_platform_linux::pointer::move_by(5, 5);
    let devices = std::fs::read_to_string("/proc/bus/input/devices").unwrap();
    assert!(devices.contains("QS Launcher controller mouse"), "{devices}");
}

/// The keyboard the launcher types with inside gamescope: what `type_text` types arrives as the
/// right key presses, Shift included.
#[test]
fn typed_text_arrives_as_key_presses() {
    use std::io::Read;
    if OpenOptions::new().write(true).open("/dev/uinput").is_err() {
        return skip("/dev/uinput isn't writable");
    }
    // Makes the device.
    qs_platform_linux::pointer::type_text("").unwrap();
    let devices = std::fs::read_to_string("/proc/bus/input/devices").unwrap();
    let block = devices.split("\n\n").find(|b| b.contains("QS Launcher keyboard")).expect("keyboard device");
    let event = block.split_whitespace().find(|w| w.starts_with("event")).expect("event handler");
    std::thread::sleep(Duration::from_millis(300)); // udev applies the device's permissions
    let Ok(mut node) = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(format!("/dev/input/{event}"))
    else {
        return skip("input devices aren't readable");
    };
    qs_platform_linux::pointer::type_text("Hi@1").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let mut buf = vec![0u8; 24 * 64];
    let n = node.read(&mut buf).unwrap_or(0);
    let downs: Vec<u16> = buf[..n]
        .chunks_exact(24)
        .filter(|e| u16::from_ne_bytes([e[16], e[17]]) == 1 && i32::from_ne_bytes([e[20], e[21], e[22], e[23]]) == 1)
        .map(|e| u16::from_ne_bytes([e[18], e[19]]))
        .collect();
    // Shift+H, I, Shift+2, 1.
    assert_eq!(downs, vec![42, 35, 23, 42, 3, 2]);
}
