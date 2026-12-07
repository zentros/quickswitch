//! The controller mouse on Linux: a virtual mouse (and, for the launcher's on-screen keyboard
//! inside gamescope, a virtual keyboard) made through `/dev/uinput`. gamescope, X11 and Wayland
//! desktops all treat them like real devices.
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
const KEY_LEFTSHIFT: u16 = 42;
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

fn create(name: &str, product: u16, keys: &[u16], rel: bool) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
    ioctl(&f, UI_SET_EVBIT, EV_KEY.into())?;
    for k in keys {
        ioctl(&f, UI_SET_KEYBIT, (*k).into())?;
    }
    if rel {
        ioctl(&f, UI_SET_EVBIT, EV_REL.into())?;
        for r in [REL_X, REL_Y, REL_WHEEL] {
            ioctl(&f, UI_SET_RELBIT, r.into())?;
        }
    }
    let mut setup = UinputSetup {
        id: InputId { bustype: BUS_VIRTUAL, vendor: 0x5153, product, version: 1 },
        name: [0; 80],
        ff_effects_max: 0,
    };
    setup.name[..name.len()].copy_from_slice(name.as_bytes());
    ioctl(&f, UI_DEV_SETUP, &setup as *const UinputSetup as libc::c_ulong)?;
    ioctl(&f, UI_DEV_CREATE, 0)?;
    // The desktop needs a moment to notice the new device before the first event.
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(f)
}

/// The virtual mouse, made on first use; `None` if `/dev/uinput` can't be used.
fn mouse() -> Option<&'static Mutex<File>> {
    static DEV: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    DEV.get_or_init(|| create("QS Launcher controller mouse", 1, &[BTN_LEFT, BTN_RIGHT], true).ok().map(Mutex::new))
        .as_ref()
}

/// The virtual keyboard, made on first use.
fn keyboard() -> Option<&'static Mutex<File>> {
    static DEV: OnceLock<Option<Mutex<File>>> = OnceLock::new();
    DEV.get_or_init(|| {
        let keys: Vec<u16> = (1..=88).collect(); // the main block of a US keyboard
        create("QS Launcher keyboard", 2, &keys, false).ok().map(Mutex::new)
    })
    .as_ref()
}

fn send_to(dev: Option<&Mutex<File>>, events: &[(u16, u16, i32)]) -> bool {
    let Some(dev) = dev else { return false };
    let mut bytes = Vec::with_capacity((events.len() + 1) * size_of::<InputEvent>());
    for &(kind, code, value) in events.iter().chain([&(EV_SYN, SYN_REPORT, 0)]) {
        let ev = InputEvent { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, kind, code, value };
        // SAFETY: InputEvent is plain old data, read as bytes.
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts((&ev as *const InputEvent).cast::<u8>(), size_of::<InputEvent>())
        });
    }
    dev.lock().unwrap().write_all(&bytes).is_ok()
}

fn send(events: &[(u16, u16, i32)]) {
    send_to(mouse(), events);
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

/// Whether the launcher shows its own keyboard for the controller mouse (`type_text` types what
/// it gives): inside gamescope, where no other on-screen keyboard can be shown over a game.
pub fn own_keyboard() -> bool {
    crate::shell::owns_session()
}

/// The key (Linux input code) and whether Shift is held, for a character on a US keyboard.
pub fn key_for(c: char) -> Option<(u16, bool)> {
    const ROWS: [(&str, u16); 3] = [("qwertyuiop", 16), ("asdfghjkl", 30), ("zxcvbnm", 44)];
    let lower = c.to_ascii_lowercase();
    if let Some(code) = ROWS.iter().find_map(|(row, first)| row.find(lower).map(|i| first + i as u16)) {
        return Some((code, c.is_ascii_uppercase()));
    }
    Some(match c {
        '1'..='9' => (c as u16 - '1' as u16 + 2, false),
        '0' => (11, false),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '\'' => (40, false),
        '"' => (40, true),
        ',' => (51, false),
        '.' => (52, false),
        '/' => (53, false),
        '?' => (53, true),
        ';' => (39, false),
        ':' => (39, true),
        ' ' => (57, false),
        '\n' => (28, false),
        '!' => (2, true),
        '@' => (3, true),
        '#' => (4, true),
        '$' => (5, true),
        '%' => (6, true),
        '&' => (8, true),
        '*' => (9, true),
        '(' => (10, true),
        ')' => (11, true),
        _ => return None,
    })
}

/// Types `text` into the window that has the keyboard, through the virtual keyboard.
/// Characters a US keyboard can't type are skipped.
pub fn type_text(text: &str) -> qs_platform::Result<()> {
    let dev =
        keyboard().ok_or_else(|| qs_platform::Error::Unsupported("the on-screen keyboard needs /dev/uinput".into()))?;
    for (code, shift) in text.chars().filter_map(key_for) {
        let mut down = Vec::new();
        if shift {
            down.push((EV_KEY, KEY_LEFTSHIFT, 1));
        }
        down.push((EV_KEY, code, 1));
        send_to(Some(dev), &down);
        let mut up = vec![(EV_KEY, code, 0)];
        if shift {
            up.push((EV_KEY, KEY_LEFTSHIFT, 0));
        }
        send_to(Some(dev), &up);
        // Programs read key events in batches; a short gap keeps every press separate.
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    Ok(())
}

/// Shows or hides an on-screen keyboard on a desktop: Onboard (it never takes focus, so typing
/// goes to the window underneath). Inside gamescope the launcher shows its own (`own_keyboard`).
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

#[cfg(test)]
mod tests {
    use super::key_for;

    #[test]
    fn characters_map_to_us_keys() {
        assert_eq!(key_for('q'), Some((16, false)));
        assert_eq!(key_for('L'), Some((38, true)));
        assert_eq!(key_for('m'), Some((50, false)));
        assert_eq!(key_for('1'), Some((2, false)));
        assert_eq!(key_for('9'), Some((10, false)));
        assert_eq!(key_for('0'), Some((11, false)));
        assert_eq!(key_for('&'), Some((8, true)));
        assert_eq!(key_for('@'), Some((3, true)));
        assert_eq!(key_for('é'), None);
    }
}
