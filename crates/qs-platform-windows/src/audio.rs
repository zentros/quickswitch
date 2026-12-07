//! Sound: per-process mute through the audio session API (the volume mixer), the list of outputs,
//! choosing the default output, and its volume.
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

/// A sound output (speakers, headphones, a TV over HDMI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: see set_muted.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(os("MMDeviceEnumerator"))
    }
}

/// Every active sound output, the default one marked.
pub fn outputs() -> Result<Vec<Output>> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::eConsole;
    use windows::Win32::System::Com::STGM_READ;
    let devices = enumerator()?;
    // SAFETY: COM calls on interfaces we own; strings Windows allocates are freed by the wrappers.
    unsafe {
        let default_id = devices.GetDefaultAudioEndpoint(eRender, eConsole).and_then(|d| d.GetId()).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
            s
        });
        let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).map_err(os("EnumAudioEndpoints"))?;
        let mut out = Vec::new();
        for i in 0..list.GetCount().map_err(os("GetCount"))? {
            let Ok(device) = list.Item(i) else { continue };
            let Ok(pid) = device.GetId() else { continue };
            let id = pid.to_string().unwrap_or_default();
            windows::Win32::System::Com::CoTaskMemFree(Some(pid.0 as _));
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_default();
            let default = default_id.as_deref() == Some(id.as_str());
            out.push(Output { id, name: if name.is_empty() { "Speakers".into() } else { name }, default });
        }
        Ok(out)
    }
}

/// Windows' undocumented (but long stable) interface for choosing the default device; it is
/// what the Sound settings page uses. Only `SetDefaultEndpoint` is called; the methods before it
/// are declared only to keep the table in order.
mod policy {
    #![allow(non_snake_case)]
    #[windows::core::interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: windows::core::IUnknown {
        fn GetMixFormat(&self, id: windows::core::PCWSTR, fmt: *mut *mut u8) -> windows::core::HRESULT;
        fn GetDeviceFormat(&self, id: windows::core::PCWSTR, default: i32, fmt: *mut *mut u8)
        -> windows::core::HRESULT;
        fn ResetDeviceFormat(&self, id: windows::core::PCWSTR) -> windows::core::HRESULT;
        fn SetDeviceFormat(&self, id: windows::core::PCWSTR, a: *mut u8, b: *mut u8) -> windows::core::HRESULT;
        fn GetProcessingPeriod(
            &self,
            id: windows::core::PCWSTR,
            d: i32,
            a: *mut i64,
            b: *mut i64,
        ) -> windows::core::HRESULT;
        fn SetProcessingPeriod(&self, id: windows::core::PCWSTR, p: *mut i64) -> windows::core::HRESULT;
        fn GetShareMode(&self, id: windows::core::PCWSTR, m: *mut u8) -> windows::core::HRESULT;
        fn SetShareMode(&self, id: windows::core::PCWSTR, m: *mut u8) -> windows::core::HRESULT;
        fn GetPropertyValue(&self, id: windows::core::PCWSTR, k: *const u8, v: *mut u8) -> windows::core::HRESULT;
        fn SetPropertyValue(&self, id: windows::core::PCWSTR, k: *const u8, v: *mut u8) -> windows::core::HRESULT;
        fn SetDefaultEndpoint(&self, id: windows::core::PCWSTR, role: i32) -> windows::core::HRESULT;
    }

    /// Calls `SetDefaultEndpoint` for one role (inside this module, where the method is visible).
    pub fn set_default(p: &IPolicyConfig, id: windows::core::PCWSTR, role: i32) -> windows::core::Result<()> {
        // SAFETY: the caller passes a live interface and a NUL-terminated id.
        unsafe { p.SetDefaultEndpoint(id, role).ok() }
    }
}
use policy::IPolicyConfig;

const POLICY_CONFIG_CLIENT: windows::core::GUID =
    windows::core::GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Makes `id` the default output for games, music and calls.
pub fn set_default_output(id: &str) -> Result<()> {
    let _ = enumerator()?; // initialises COM on this thread
    let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: a COM object created and used here; `wide` outlives the calls.
    unsafe {
        let p: IPolicyConfig =
            CoCreateInstance(&POLICY_CONFIG_CLIENT, None, CLSCTX_ALL).map_err(os("PolicyConfigClient"))?;
        for role in 0..3 {
            policy::set_default(&p, windows::core::PCWSTR(wide.as_ptr()), role).map_err(os("SetDefaultEndpoint"))?;
        }
    }
    Ok(())
}

fn endpoint_volume() -> Result<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    use windows::Win32::Media::Audio::eConsole;
    let devices = enumerator()?;
    // SAFETY: COM calls on interfaces we own.
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).map_err(os("GetDefaultAudioEndpoint"))?;
        device.Activate(CLSCTX_ALL, None).map_err(os("IAudioEndpointVolume"))
    }
}

/// The default output's volume (0.0–1.0) and whether it is muted.
pub fn volume() -> Result<(f32, bool)> {
    let v = endpoint_volume()?;
    // SAFETY: COM calls on an interface we own.
    unsafe {
        let level = v.GetMasterVolumeLevelScalar().map_err(os("GetMasterVolumeLevelScalar"))?;
        let muted = v.GetMute().map_err(os("GetMute"))?.as_bool();
        Ok((level, muted))
    }
}

/// Sets the default output's volume (0.0–1.0); any change unmutes it.
pub fn set_volume(level: f32) -> Result<()> {
    let v = endpoint_volume()?;
    // SAFETY: COM calls on an interface we own.
    unsafe {
        v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
            .map_err(os("SetMasterVolumeLevelScalar"))?;
        v.SetMute(false, std::ptr::null()).map_err(os("SetMute"))
    }
}

pub fn set_output_muted(muted: bool) -> Result<()> {
    let v = endpoint_volume()?;
    // SAFETY: COM call on an interface we own.
    unsafe { v.SetMute(muted, std::ptr::null()).map_err(os("SetMute")) }
}
