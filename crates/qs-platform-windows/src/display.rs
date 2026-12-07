//! Screen brightness that works on any display, TVs included: a darker gamma ramp on the
//! monitor a window is on. (TVs over HDMI rarely accept brightness commands, and a laptop's own
//! backlight setting doesn't reach them.) HDR displays ignore gamma ramps.

use qs_platform::{Error, Result};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows_sys::Win32::UI::ColorSystem::SetDeviceGammaRamp;

/// Windows refuses ramps much darker than this.
pub const MIN_BRIGHTNESS: f32 = 0.5;

/// Sets the brightness (`MIN_BRIGHTNESS`–1.0) of the monitor `window` is on.
pub fn set_brightness(window: isize, level: f32) -> Result<()> {
    let level = level.clamp(MIN_BRIGHTNESS, 1.0);
    let mut ramp = [[0u16; 256]; 3];
    for (i, v) in ramp[0].iter_mut().enumerate() {
        *v = ((i as f32 * 257.0) * level) as u16;
    }
    ramp[1] = ramp[0];
    ramp[2] = ramp[0];
    // SAFETY: plain FFI with local buffers; the DC is deleted before returning.
    unsafe {
        let mon = MonitorFromWindow(window as HWND, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(mon, (&raw mut mi).cast::<MONITORINFO>()) == 0 {
            return Err(Error::Other("GetMonitorInfo failed".into()));
        }
        let dc = CreateDCW(mi.szDevice.as_ptr(), mi.szDevice.as_ptr(), std::ptr::null(), std::ptr::null());
        if dc.is_null() {
            return Err(Error::Other("CreateDC failed".into()));
        }
        let ok = SetDeviceGammaRamp(dc, ramp.as_ptr().cast()) != 0;
        DeleteDC(dc);
        if ok { Ok(()) } else { Err(Error::Other("this display doesn't allow dimming".into())) }
    }
}
