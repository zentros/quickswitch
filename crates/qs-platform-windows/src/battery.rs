//! Controller battery levels. XInput reports nothing for Bluetooth controllers, but Windows keeps
//! the level Bluetooth devices report as a device property (what Settings > Bluetooth shows).

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDevicePropertyW,
};
use windows_sys::Win32::Devices::Properties::DEVPROPTYPE;
use windows_sys::Win32::Foundation::{DEVPROPKEY, INVALID_HANDLE_VALUE};
use windows_sys::core::GUID;

const BATTERY_GUID: GUID = GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5);
/// Percent (a byte).
const BATTERY_LEVEL: DEVPROPKEY = DEVPROPKEY { fmtid: BATTERY_GUID, pid: 2 };
/// When the level was last reported.
const BATTERY_TIME: DEVPROPKEY = DEVPROPKEY { fmtid: BATTERY_GUID, pid: 7 };
const FRIENDLY_NAME: DEVPROPKEY =
    DEVPROPKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
const DEVICE_DESC: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 2 };

/// A controller's battery, in percent, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub name: String,
    pub percent: u8,
}

fn property(set: HDEVINFO, dev: &SP_DEVINFO_DATA, key: &DEVPROPKEY, buf: &mut [u8]) -> Option<usize> {
    let mut kind: DEVPROPTYPE = 0;
    let mut size = 0u32;
    // SAFETY: `buf` is a valid output buffer of the given length.
    let ok = unsafe {
        SetupDiGetDevicePropertyW(set, dev, key, &mut kind, buf.as_mut_ptr(), buf.len() as u32, &mut size, 0)
    };
    (ok != 0).then_some(size as usize)
}

fn text(set: HDEVINFO, dev: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut buf = [0u8; 512];
    let n = property(set, dev, key, &mut buf)?;
    let units: Vec<u16> =
        buf[..n].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    Some(String::from_utf16_lossy(&units))
}

/// The controller that most recently reported its battery level.
pub fn controller() -> Option<Battery> {
    // SAFETY: the device list is destroyed before returning; every buffer is local.
    unsafe {
        let set = SetupDiGetClassDevsW(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        );
        if set as isize == INVALID_HANDLE_VALUE as isize {
            return None;
        }
        let mut best: Option<(u64, Battery)> = None;
        for i in 0.. {
            let mut dev: SP_DEVINFO_DATA = std::mem::zeroed();
            dev.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(set, i, &mut dev) == 0 {
                break;
            }
            let mut level = [0u8; 4];
            if property(set, &dev, &BATTERY_LEVEL, &mut level).is_none() {
                continue;
            }
            let name = text(set, &dev, &FRIENDLY_NAME).or_else(|| text(set, &dev, &DEVICE_DESC)).unwrap_or_default();
            let n = name.to_lowercase();
            if !(n.contains("controller") || n.contains("gamepad")) {
                continue;
            }
            let mut time = [0u8; 8];
            let when = property(set, &dev, &BATTERY_TIME, &mut time).map_or(0, |_| u64::from_le_bytes(time));
            if best.as_ref().is_none_or(|(t, _)| when > *t) {
                best = Some((when, Battery { name, percent: level[0].min(100) }));
            }
        }
        SetupDiDestroyDeviceInfoList(set);
        best.map(|(_, b)| b)
    }
}
