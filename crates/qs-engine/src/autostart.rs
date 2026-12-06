//! Start at sign-in: one value under HKCU\...\Run (no admin rights needed). It starts either the
//! QuickSwitch tray app or QS Launcher, as the settings say; both live in the same folder.

use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "QuickSwitch";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command to run at sign-in for these settings, or `None` when nothing should start.
pub fn command(settings: &qs_store::Settings) -> Option<String> {
    if !settings.start_with_windows {
        return None;
    }
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    Some(if settings.boot_into_launcher {
        format!("\"{}\"", dir.join("QS Launcher.exe").display())
    } else {
        format!("\"{}\" --background", dir.join("QuickSwitch.exe").display())
    })
}

/// Makes the Run value match the settings.
pub fn apply(settings: &qs_store::Settings) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let name = wide(VALUE);
    match command(settings) {
        Some(cmd) => {
            let cmd = wide(&cmd);
            // SAFETY: all strings are NUL-terminated; the size includes the terminator, in bytes.
            let rc = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    cmd.as_ptr().cast(),
                    (cmd.len() * 2) as u32,
                )
            };
            if rc != 0 {
                return Err(format!("couldn't set up start at sign-in (error {rc})"));
            }
        }
        None => {
            // SAFETY: as above. A missing value is fine.
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        }
    }
    Ok(())
}
