//! Controller input end to end: a virtual Xbox 360 pad made through uinput is read back by the
//! launcher's gamepad reader, and the controller mouse shows up as an input device.
//!
//! Needs a writable `/dev/uinput` and readable `/dev/input/event*` (CI sets both up); skipped
//! otherwise.
#![cfg(target_os = "linux")]

use qs_platform_linux::gamepad::{Pads, buttons};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const BTN_TL: u16 = 0x136;
const BTN_TR: u16 = 0x137;
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_MODE: u16 = 0x13c;
const BTN_THUMBL: u16 = 0x13d;
const BTN_THUMBR: u16 = 0x13e;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_Z: u16 = 2;
const ABS_RX: u16 = 3;
const ABS_RY: u16 = 4;
const ABS_RZ: u16 = 5;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;

#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct AbsSetup {
    code: u16,
    _pad: u16,
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
struct Event {
    time: libc::timeval,
    kind: u16,
    code: u16,
    value: i32,
}

fn ioctl(f: &File, req: libc::c_ulong, arg: libc::c_ulong) {
    // SAFETY: uinput ioctls on our own descriptor with live arguments.
    let r = unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg) };
    assert!(r >= 0, "ioctl {req:#x}: {}", std::io::Error::last_os_error());
}

/// A virtual pad with the buttons and axes of a wired Xbox 360 controller (045e:028e).
fn virtual_pad() -> Option<File> {
    let f = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput").ok()?;
    ioctl(&f, UI_SET_EVBIT, EV_KEY.into());
    for k in [
        BTN_SOUTH, BTN_EAST, BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR, BTN_SELECT, BTN_START, BTN_MODE, BTN_THUMBL,
        BTN_THUMBR,
    ] {
        ioctl(&f, UI_SET_KEYBIT, k.into());
    }
    ioctl(&f, UI_SET_EVBIT, EV_ABS.into());
    for (code, min, max) in [
        (ABS_X, -32768, 32767),
        (ABS_Y, -32768, 32767),
        (ABS_RX, -32768, 32767),
        (ABS_RY, -32768, 32767),
        (ABS_Z, 0, 255),
        (ABS_RZ, 0, 255),
        (ABS_HAT0X, -1, 1),
        (ABS_HAT0Y, -1, 1),
    ] {
        ioctl(&f, UI_SET_ABSBIT, code.into());
        let a = AbsSetup { code, _pad: 0, value: 0, minimum: min, maximum: max, fuzz: 0, flat: 0, resolution: 0 };
        ioctl(&f, UI_ABS_SETUP, &a as *const AbsSetup as libc::c_ulong);
    }
    let mut s =
        Setup { bustype: 0x03, vendor: 0x045e, product: 0x028e, version: 0x0114, name: [0; 80], ff_effects_max: 0 };
    let name = b"Microsoft X-Box 360 pad (QS test)";
    s.name[..name.len()].copy_from_slice(name);
    ioctl(&f, UI_DEV_SETUP, &s as *const Setup as libc::c_ulong);
    ioctl(&f, UI_DEV_CREATE, 0);
    Some(f)
}

/// Skips the test, or fails it where the environment promises input works (CI sets QS_REQUIRE_INPUT).
fn skip(why: &str) {
    assert!(std::env::var_os("QS_REQUIRE_INPUT").is_none(), "{why}");
    eprintln!("skipped: {why}");
}

fn emit(f: &mut File, events: &[(u16, u16, i32)]) {
    let mut bytes = Vec::new();
    for &(kind, code, value) in events.iter().chain([&(EV_SYN, 0, 0)]) {
        let e = Event { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, kind, code, value };
        // SAFETY: plain old data, read as bytes.
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts((&e as *const Event).cast::<u8>(), size_of::<Event>())
        });
    }
    f.write_all(&bytes).unwrap();
}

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
