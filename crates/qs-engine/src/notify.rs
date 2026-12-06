//! Windows notifications ("toasts"), shown as coming from QuickSwitch.
//!
//! An unpackaged app needs an AppUserModelID registered under HKCU\Software\Classes\AppUserModelId
//! with a display name and icon; no admin rights or installer are involved.

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};

pub const APP_ID: &str = "QuickSwitch.App";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_value(key: &str, name: &str, value: &str) {
    let (k, n, v) = (wide(key), wide(name), wide(value));
    // SAFETY: NUL-terminated strings; the size is in bytes and includes the terminator.
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32)
    };
}

/// Registers the app's name and icon for notifications. Cheap; called at every start.
pub fn register(icon_png: &std::path::Path) {
    let key = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
    set_value(&key, "DisplayName", "QuickSwitch");
    set_value(&key, "IconUri", &icon_png.display().to_string());
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn show(title: &str, body: &str) -> windows::core::Result<()> {
    // SAFETY: joining the multithreaded apartment on this short-lived thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual>\
         <audio silent=\"true\"/></toast>",
        escape(title),
        escape(body)
    );
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)
}

/// Shows a notification without blocking the caller. Failures are ignored: notifications are
/// a nicety, and Windows hides them anyway while a game is in fullscreen (Do Not Disturb).
pub fn send(title: impl Into<String>, body: impl Into<String>) {
    let (title, body) = (title.into(), body.into());
    std::thread::spawn(move || {
        let _ = show(&title, &body);
    });
}
