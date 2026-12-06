//! Per-process audio mute through the Windows audio session API (the volume mixer).
//!
//! A frozen game's audio stream stops being fed, which some drivers play as a short crackle or a
//! looping buzz. Muting the game's sessions before freezing avoids that; they are unmuted on resume.

use qs_platform::{Error, Result};
use std::collections::HashSet;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::Interface;

fn os(op: &'static str) -> impl FnOnce(windows::core::Error) -> Error {
    move |e| Error::Other(format!("{op}: {e}"))
}

/// Mutes (or unmutes) every audio session, on every output device, that belongs to `pids`.
/// Returns how many sessions were changed.
pub fn set_muted(pids: &[u32], muted: bool) -> Result<usize> {
    let pids: HashSet<u32> = pids.iter().copied().collect();
    // SAFETY: COM calls on interfaces we own; CoInitializeEx may report that the thread already
    // joined an apartment, which is fine for these free-threaded objects.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(os("MMDeviceEnumerator"))?;
        let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(os("EnumAudioEndpoints"))?;
        let mut changed = 0;
        for d in 0..list.GetCount().map_err(os("GetCount"))? {
            let Ok(device) = list.Item(d) else { continue };
            let Ok(mgr) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(sessions) = mgr.GetSessionEnumerator() else { continue };
            for i in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(ctl) = sessions.GetSession(i) else { continue };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else { continue };
                if !ctl2.GetProcessId().is_ok_and(|p| pids.contains(&p)) {
                    continue;
                }
                if let Ok(vol) = ctl.cast::<ISimpleAudioVolume>()
                    && vol.SetMute(muted, std::ptr::null()).is_ok()
                {
                    changed += 1;
                }
            }
        }
        Ok(changed)
    }
}
