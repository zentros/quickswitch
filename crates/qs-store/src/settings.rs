//! User settings (`config.toml`) and the persisted session list (`sessions.json`).

use qs_platform::{ProcKey, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn err(op: &'static str) -> impl FnOnce(std::io::Error) -> qs_platform::Error {
    move |e| qs_platform::Error::os(op, e)
}

/// Writes via a temp file + rename so a crash never leaves a half-written file.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(err("create config dir"))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).map_err(err("write temp file"))?;
    fs::rename(&tmp, path).map_err(err("replace file"))
}

/// `$QS_CONFIG_DIR`, else `%APPDATA%\QuickSwitch\config` / `$XDG_CONFIG_HOME/quickswitch`.
pub fn default_config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("QS_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    directories::ProjectDirs::from("", "", "QuickSwitch").expect("no home directory").config_dir().to_path_buf()
}

/// How hard QuickSwitch works to get frozen games out of RAM (Linux).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMode {
    /// Freeze and thaw only. Frozen games stay in RAM; the kernel swaps them if it must.
    Disabled,
    /// Only when RAM is nearly full: move the oldest frozen game's own memory to swap, in small
    /// cancellable steps, never on the freeze or resume path.
    #[default]
    Balanced,
    /// Experimental: move every frozen game to swap right after freezing, including memory
    /// charged outside its cgroup (page by page). Resumes get slower; uses lots of disk I/O.
    Aggressive,
}

/// What to do about video memory when another game starts while one is frozen. Freezing does
/// not free a game's VRAM.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VramGuard {
    /// Say nothing.
    Off,
    /// Warn before starting a game while frozen games hold video memory and free VRAM is below
    /// `vram_reserve_mib`; a second press starts it anyway.
    #[default]
    Warn,
    /// One game at a time: starting another asks to close the frozen one first.
    SingleSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Global shortcut that freezes the game in the foreground, e.g. `Alt+F5`.
    pub hotkey: String,
    /// Move a frozen game's memory to disk (T2). Off = keep it in RAM (T1, faster resume).
    pub evict_on_freeze: bool,
    /// Hide frozen games' windows and taskbar buttons.
    pub hide_frozen_windows: bool,
    /// Start QuickSwitch in the tray when you sign in.
    pub start_with_windows: bool,
    /// Global shortcut that resumes the most recently frozen game, e.g. `Alt+F6`.
    pub resume_hotkey: String,
    /// Mute a game's sound while it is frozen.
    pub mute_frozen: bool,
    /// Show Windows notifications when a game is frozen or resumed.
    pub notifications: bool,
    /// Freeze the game you are playing when the PC goes to sleep, and resume it on wake.
    pub freeze_on_sleep: bool,
    /// Move frozen games out of RAM when memory runs low, and offer to close one when it runs out.
    pub manage_memory: bool,
    /// At sign-in, start QS Launcher (full screen) instead of the QuickSwitch tray app.
    pub boot_into_launcher: bool,
    /// QS Launcher stays full screen behind games (like Steam Big Picture), so the desktop never
    /// shows between games or when one crashes.
    pub launcher_backdrop: bool,
    /// Linux: the runner for Windows games that have none chosen (none: the newest GE-Proton).
    pub default_runner: Option<String>,
    /// Linux: what happens to frozen games' memory. Replaces `evict_on_freeze` there.
    pub memory_mode: MemoryMode,
    /// Video memory safety before starting another game.
    pub vram_guard: VramGuard,
    /// Free VRAM, in MiB, below which starting another game is risky.
    pub vram_reserve_mib: u64,
    /// Controller shortcut that suspends the game in front or resumes the last one (QuickSwitch
    /// service), e.g. `"View+Menu"`. Held for `controller_hold_ms`.
    pub controller_shortcut: String,
    pub controller_hold_ms: u64,
    /// Service, Hyprland: controller shortcut that switches between couch mode and the desktop
    /// (`qs-couch toggle`), held like `controller_shortcut`. Empty: none.
    pub couch_shortcut: String,
    /// Service: a suspended game that Steam brings back to the front (you picked it in Big
    /// Picture) is resumed automatically.
    pub resume_on_focus: bool,
    /// Service: after suspending, ask Steam to show Big Picture.
    pub return_to_steam: bool,
    /// Service, Steam in gamescope (couch mode, Steam's own session): a game is suspended when
    /// Steam's interface comes in front of it (the Guide button, then Home or the library) and
    /// resumed when Steam shows it again (Resume), as on a console. The controller shortcut is
    /// then not used there.
    pub freeze_with_steam: bool,
    /// Service: a Steam game started without the launch wrapper is moved into its own scope
    /// when the shortcut is first used on it (best effort: see docs/FUNCTIONALITY-ONLY.md).
    pub adopt_unwrapped: bool,
    /// Service: thaw every suspended game when the service is stopped on purpose, so stopping
    /// it can never leave a game frozen. A crash or restart keeps them suspended.
    pub thaw_on_exit: bool,
    /// Service: save a picture of each game as it is suspended (gamescope or X11).
    pub previews: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Alt+F5".into(),
            // Moving a game to disk the moment it is frozen made resumes take seconds and kept
            // the disk busy; memory_mode handles memory pressure instead.
            evict_on_freeze: false,
            hide_frozen_windows: true,
            start_with_windows: true,
            resume_hotkey: "Alt+F6".into(),
            mute_frozen: true,
            notifications: true,
            freeze_on_sleep: true,
            manage_memory: true,
            boot_into_launcher: false,
            launcher_backdrop: true,
            default_runner: None,
            memory_mode: MemoryMode::default(),
            vram_guard: VramGuard::default(),
            vram_reserve_mib: 768,
            controller_shortcut: "View+Menu".into(),
            controller_hold_ms: 500,
            couch_shortcut: "View+LB+RB".into(),
            resume_on_focus: true,
            return_to_steam: true,
            freeze_with_steam: true,
            adopt_unwrapped: true,
            thaw_on_exit: true,
            previews: true,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        default_config_dir().join("config.toml")
    }

    /// Missing or unreadable settings fall back to defaults; unknown keys are ignored.
    pub fn load() -> Self {
        fs::read_to_string(Self::path()).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| qs_platform::Error::Other(e.to_string()))?;
        write_atomic(&Self::path(), text.as_bytes())
    }
}

/// A game QuickSwitch knows about. Persisted so frozen games survive a QuickSwitch restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: u64,
    pub title: String,
    /// Executable the game was launched from; relaunching it resumes this session.
    pub exe: PathBuf,
    pub root: ProcKey,
    /// Every process frozen with the game.
    pub members: Vec<ProcKey>,
    /// Windows hidden at freeze time, shown again on resume.
    pub windows: Vec<isize>,
    /// Unix ms when frozen; `None` while running.
    pub frozen_at_ms: Option<u64>,
    pub evicted: bool,
    /// Memory that was moved out of RAM at freeze time.
    pub bytes_evicted: u64,
    /// Never closed by the memory manager.
    #[serde(default)]
    pub pinned: bool,
    /// The game's sound was muted at freeze time; unmute on resume.
    #[serde(default)]
    pub muted: bool,
    /// Frozen because the PC went to sleep; resumed automatically on wake.
    #[serde(default)]
    pub sleep_frozen: bool,
    /// Library id of the game (e.g. `steam:730`) when QS Launcher started it.
    #[serde(default)]
    pub game: Option<String>,
    /// The cgroup the game is frozen as (Linux: its systemd scope). `None` on Windows, where
    /// each process is frozen on its own.
    #[serde(default)]
    pub cgroup: Option<PathBuf>,
}

pub struct SessionStore {
    path: PathBuf,
}

impl SessionStore {
    pub fn open_default() -> Self {
        Self { path: crate::default_state_dir().join("sessions.json") }
    }

    pub fn load(&self) -> Vec<SessionRecord> {
        fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, sessions: &[SessionRecord]) -> Result<()> {
        let data = serde_json::to_vec_pretty(sessions).map_err(|e| qs_platform::Error::Other(e.to_string()))?;
        write_atomic(&self.path, &data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_fill_missing_keys() {
        let s: Settings = toml::from_str("hotkey = \"Ctrl+F9\"").unwrap();
        assert_eq!(s.hotkey, "Ctrl+F9");
        assert!(!s.evict_on_freeze);
        assert_eq!(s.memory_mode, MemoryMode::Balanced);
        assert_eq!(s.vram_guard, VramGuard::Warn);
        assert!(s.hide_frozen_windows);
        assert_eq!(s.resume_hotkey, "Alt+F6");
        assert!(s.mute_frozen && s.freeze_on_sleep && s.manage_memory);
    }

    #[test]
    fn presets_parse() {
        let s: Settings = toml::from_str("memory_mode = \"disabled\"\nvram_guard = \"single_session\"").unwrap();
        assert_eq!(s.memory_mode, MemoryMode::Disabled);
        assert_eq!(s.vram_guard, VramGuard::SingleSession);
        assert_eq!(s.controller_shortcut, "View+Menu");
    }

    #[test]
    fn old_session_files_still_load() {
        let old = r#"[{"id":1,"title":"G","exe":"g.exe","root":{"pid":5,"start_time":6},"members":[],
            "windows":[],"frozen_at_ms":7,"evicted":false,"bytes_evicted":0}]"#;
        let recs: Vec<SessionRecord> = serde_json::from_str(old).unwrap();
        assert!(!recs[0].pinned && !recs[0].muted && !recs[0].sleep_frozen);
    }

    #[test]
    fn sessions_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore { path: dir.path().join("s.json") };
        assert!(store.load().is_empty());
        let rec = SessionRecord {
            id: 1,
            title: "Game".into(),
            exe: "C:/g/game.exe".into(),
            root: ProcKey { pid: 5, start_time: 6 },
            members: vec![ProcKey { pid: 5, start_time: 6 }],
            windows: vec![1234],
            frozen_at_ms: Some(7),
            evicted: true,
            bytes_evicted: 8,
            pinned: true,
            muted: false,
            sleep_frozen: false,
            cgroup: None,
            game: Some("steam:730".into()),
        };
        store.save(std::slice::from_ref(&rec)).unwrap();
        assert_eq!(store.load(), vec![rec]);
    }
}
