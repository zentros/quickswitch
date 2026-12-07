//! Tap to click in the QS Launcher session (docs/LINUX.md §3).
//!
//! Inside the session gamescope reads the touchpad itself, through libinput, and never changes
//! a device's settings, so tapping keeps libinput's default: off on every touchpad that has
//! buttons. A tap then does nothing; only pressing the pad down clicks. On Windows and on a
//! desktop, a tap clicks.
//!
//! `qs-launcher-session` preloads this library into gamescope (`LD_PRELOAD`, for gamescope only).
//! It wraps `libinput_get_event`: when libinput reports a new device that can tap, it turns
//! tapping on, with libinput's defaults for the rest (one finger left, two right, three middle;
//! tap and drag). Everything else goes through untouched. libinput is looked up at run time, so
//! this library doesn't link to it and does nothing in a program without it.

#[cfg(target_os = "linux")]
mod preload {
    use std::ffi::{CStr, c_int, c_void};
    use std::sync::OnceLock;

    /// `LIBINPUT_EVENT_DEVICE_ADDED` in `enum libinput_event_type`.
    const DEVICE_ADDED: c_int = 1;
    /// `LIBINPUT_CONFIG_TAP_ENABLED`.
    const TAP_ENABLED: c_int = 1;

    type GetEvent = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type EventType = unsafe extern "C" fn(*mut c_void) -> c_int;
    type EventDevice = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type FingerCount = unsafe extern "C" fn(*mut c_void) -> c_int;
    type SetTap = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

    struct Libinput {
        get_event: GetEvent,
        event_type: EventType,
        event_device: EventDevice,
        finger_count: FingerCount,
        set_tap: SetTap,
    }

    /// The next definition of `name` after this library: libinput's own.
    fn next(name: &CStr) -> Option<*mut c_void> {
        // SAFETY: `name` is a valid C string; RTLD_NEXT searches the libraries loaded after this one.
        let f = unsafe { libc::dlsym(libc::RTLD_NEXT, name.as_ptr()) };
        (!f.is_null()).then_some(f)
    }

    fn libinput() -> Option<&'static Libinput> {
        static FNS: OnceLock<Option<Libinput>> = OnceLock::new();
        FNS.get_or_init(|| {
            // SAFETY: each symbol is libinput's function of that name, which has the signature
            // its type alias gives (libinput.h).
            unsafe {
                Some(Libinput {
                    get_event: std::mem::transmute::<*mut c_void, GetEvent>(next(c"libinput_get_event")?),
                    event_type: std::mem::transmute::<*mut c_void, EventType>(next(c"libinput_event_get_type")?),
                    event_device: std::mem::transmute::<*mut c_void, EventDevice>(next(c"libinput_event_get_device")?),
                    finger_count: std::mem::transmute::<*mut c_void, FingerCount>(next(
                        c"libinput_device_config_tap_get_finger_count",
                    )?),
                    set_tap: std::mem::transmute::<*mut c_void, SetTap>(next(
                        c"libinput_device_config_tap_set_enabled",
                    )?),
                })
            }
        })
        .as_ref()
    }

    /// libinput's `libinput_get_event`, which turns tapping on for every touchpad it adds.
    ///
    /// # Safety
    /// Called by gamescope as libinput's function: `li` is a libinput context.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn libinput_get_event(li: *mut c_void) -> *mut c_void {
        let Some(l) = libinput() else { return std::ptr::null_mut() };
        // SAFETY: the caller passes a libinput context; libinput returns an event or null, and a
        // device-added event's device is valid while the event is.
        unsafe {
            let event = (l.get_event)(li);
            if !event.is_null() && (l.event_type)(event) == DEVICE_ADDED {
                let device = (l.event_device)(event);
                if super::should_tap((l.finger_count)(device)) {
                    (l.set_tap)(device, TAP_ENABLED);
                }
            }
            event
        }
    }
}

/// A device with this many tap fingers is a touchpad that can tap (libinput reports 0 for mice,
/// keyboards, touch screens and controllers).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn should_tap(finger_count: std::ffi::c_int) -> bool {
    finger_count > 0
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_devices_that_can_tap() {
        assert!(super::should_tap(1) && super::should_tap(3));
        assert!(!super::should_tap(0) && !super::should_tap(-1));
    }
}
