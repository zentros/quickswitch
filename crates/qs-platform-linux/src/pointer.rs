//! The controller mouse on Linux: a virtual mouse made through `/dev/uinput`. gamescope, X11
//! and Wayland desktops all treat it like a real mouse.
//!
//! `/dev/uinput` must be writable by the user. Steam's udev rules (the `steam-devices` package,
//! installed with Steam on most distros) already allow it for the signed-in user.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::sync::{Mutex, OnceLock};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const SYN_REPORT: u16 = 0;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_WHEEL: u16 = 8;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BUS_VIRTUAL: u16 = 0x06;

// ioctl numbers from <linux/uinput.h> (`_IOW('U', n, int)` and friends).
const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputEvent {
    time: libc::timeval,
    kind: u16,
    code: u16,
    value: i32,
}

fn ioctl(f: &File, req: libc::c_ulong, arg: libc::c_ulong) -> std::io::Result<()> {
    // SAFETY: plain ioctl on a uinput descriptor we own; pointer arguments point at live values.
    if unsafe { libc::ioctl(f.as_raw_fd(), req as _, arg) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn create() -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
    ioctl(&f, UI_SET_EVBIT, EV_KEY.into())?;
    ioctl(&f, UI_SET_KEYBIT, BTN_LEFT.into())?;
    ioctl(&f, UI_SET_KEYBIT, BTN_RIGHT.into())?;
    ioctl(&f, UI_SET_EVBIT, EV_REL.into())?;
    for rel in [REL_X, REL_Y, REL_WHEEL] {
        ioctl(&f, UI_SET_RELBIT, rel.into())?;
    }
    let mut setup = UinputSetup {
        id: InputId { bustype: BUS_VIRTUAL, vendor: 0x5153, product: 0x0001, version: 1 },
        name: [0; 80],
        ff_effects_max: 0,
    };
    let name = b"QS Launcher controller mouse";
    setup.name[..name.len()].copy_from_slice(name);
    ioctl(&f, UI_DEV_SETUP, &setup as *const UinputSetup as libc::c_ulong)?;
    ioctl(&f, UI_DEV_CREATE, 0)?;
    // The desktop needs a moment to notice the new device before the first event.
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(f)
}

/// The virtual mouse, made on first use; `None` if `/dev/uinput` can't be used.
fn device() -> Option<&'static Mutex<File>> {
    static DEV: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    DEV.get_or_init(|| create().ok().map(Mutex::new)).as_ref()
}

fn send(events: &[(u16, u16, i32)]) {
    let Some(dev) = device() else { return };
    let mut bytes = Vec::with_capacity((events.len() + 1) * size_of::<InputEvent>());
    for &(kind, code, value) in events.iter().chain([&(EV_SYN, SYN_REPORT, 0)]) {
        let ev = InputEvent { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, kind, code, value };
        // SAFETY: InputEvent is plain old data, read as bytes.
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts((&ev as *const InputEvent).cast::<u8>(), size_of::<InputEvent>())
        });
    }
    let _ = dev.lock().unwrap().write_all(&bytes);
}

/// Moves the pointer by `dx`, `dy` pixels.
pub fn move_by(dx: i32, dy: i32) {
    if dx != 0 || dy != 0 {
        send(&[(EV_REL, REL_X, dx), (EV_REL, REL_Y, dy)]);
    }
}

/// Presses or releases the left or right button.
pub fn button(right: bool, down: bool) {
    send(&[(EV_KEY, if right { BTN_RIGHT } else { BTN_LEFT }, i32::from(down))]);
}

/// Scrolls by `amount` wheel steps (positive: up).
pub fn scroll(amount: i32) {
    if amount != 0 {
        send(&[(EV_REL, REL_WHEEL, amount)]);
    }
}

/// Shows or hides an on-screen keyboard. On a desktop this toggles Onboard (it never takes focus,
/// so typing goes to the window underneath). Inside the gamescope session the launcher brings its
/// own (docs/LINUX.md, phase 4).
pub fn toggle_keyboard() -> qs_platform::Result<()> {
    use qs_platform::Error;
    use std::process::{Command, Stdio};
    let running =
        Command::new("pgrep").args(["-x", "onboard"]).stdout(Stdio::null()).status().is_ok_and(|s| s.success());
    let result = if running {
        Command::new("pkill").args(["-x", "onboard"]).status().map(drop)
    } else {
        Command::new("onboard").stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
    };
    result.map(drop).map_err(|_| Error::Unsupported("install Onboard for an on-screen keyboard".into()))
}
