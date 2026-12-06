//! Processes QuickSwitch must never freeze (SPEC R-06).

/// Names compared case-insensitively, with and without a `.exe` suffix.
const PROTECTED: &[&str] = &[
    // Windows core
    "system",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "dwm",
    "explorer",
    "fontdrvhost",
    "sihost",
    "ctfmon",
    "audiodg",
    "conhost",
    "taskmgr",
    "searchhost",
    "startmenuexperiencehost",
    "shellexperiencehost",
    "textinputhost",
    "runtimebroker",
    "securityhealthservice",
    "msmpeng",
    "memory compression",
    // Linux core
    "systemd",
    "init",
    "dbus-daemon",
    "dbus-broker",
    "xorg",
    "xwayland",
    "gnome-shell",
    "kwin_wayland",
    "kwin_x11",
    "plasmashell",
    "sway",
    "hyprland",
    "mutter",
    "weston",
    "gamescope",
    "pipewire",
    "pipewire-pulse",
    "wireplumber",
    "pulseaudio",
    "sshd",
    "login",
    // Launchers and our own tools (freezing these breaks other games / ourselves)
    "steam",
    "steamwebhelper",
    "steamservice",
    "epicgameslauncher",
    "galaxyclient",
    "qs",
    "qs-agent",
    "qs-overlay",
    "qs-broker",
];

/// Why a process is protected, or `None` if QuickSwitch may freeze it.
pub fn protected(name: &str, pid: u32, own_pid: u32) -> Option<&'static str> {
    if pid == own_pid {
        return Some("that's QuickSwitch itself");
    }
    if pid <= 4 {
        return Some("system process");
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    PROTECTED.contains(&stem).then_some("system, desktop or launcher process (freezing it would hang other apps)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_and_self() {
        assert!(protected("explorer.EXE", 1234, 1).is_some());
        assert!(protected("pipewire", 1234, 1).is_some());
        assert!(protected("game.exe", 99, 99).is_some());
        assert!(protected("anything", 4, 1).is_some());
    }

    #[test]
    fn allows_games() {
        assert!(protected("eldenring.exe", 1234, 1).is_none());
        assert!(protected("hl2_linux", 1234, 1).is_none());
    }
}
