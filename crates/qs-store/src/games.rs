//! What you chose for each library game in QS Launcher (favourite, hidden, launch arguments),
//! by game id, in `games.toml` next to the settings. The same file on Windows and Linux.

use crate::settings::{default_config_dir, write_atomic};
use qs_platform::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameOptions {
    /// First in Home's Quick picks, and in the Library's Favourites filter.
    pub favourite: bool,
    /// Off Home and the Library, except the Library's Hidden filter.
    pub hidden: bool,
    /// Extra arguments for the game.
    pub args: String,
    /// Linux: how a Windows game runs.
    pub compat: Compat,
}

/// Linux: the runner (Proton or Wine) for a Windows game and its switches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Compat {
    /// A runner id (`proton:GE-Proton10-4`); none = the default runner.
    pub runner: Option<String>,
    /// DXVK / VKD3D for Direct3D (off: WineD3D). Proton only.
    pub dxvk: bool,
    /// Esync / Fsync.
    pub sync: bool,
    /// AMD FSR upscaling when the game runs below the screen's resolution.
    pub fsr: bool,
    /// The MangoHud overlay.
    pub mangohud: bool,
    /// Feral GameMode (`gamemoderun`).
    pub gamemode: bool,
}

impl Default for Compat {
    fn default() -> Self {
        Self { runner: None, dxvk: true, sync: true, fsr: false, mangohud: false, gamemode: false }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamePrefs {
    pub games: BTreeMap<String, GameOptions>,
}

impl GamePrefs {
    pub fn path() -> PathBuf {
        default_config_dir().join("games.toml")
    }

    /// A missing or unreadable file is an empty one.
    pub fn load() -> Self {
        fs::read_to_string(Self::path()).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| qs_platform::Error::Other(e.to_string()))?;
        write_atomic(&Self::path(), text.as_bytes())
    }

    /// A game's options (defaults if it has none).
    pub fn get(&self, id: &str) -> GameOptions {
        self.games.get(id).cloned().unwrap_or_default()
    }

    /// Changes a game's options; games back at the defaults are left out of the file.
    pub fn update(&mut self, id: &str, f: impl FnOnce(&mut GameOptions)) {
        let mut o = self.get(id);
        f(&mut o);
        if o == GameOptions::default() {
            self.games.remove(id);
        } else {
            self.games.insert(id.to_string(), o);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_not_stored_and_toml_round_trips() {
        let mut p = GamePrefs::default();
        p.update("steam:730", |o| o.favourite = true);
        p.update("manual:0:X", |o| o.args = "-dx11".into());
        p.update("manual:0:X", |o| o.args.clear());
        assert_eq!(p.games.len(), 1);
        let text = toml::to_string_pretty(&p).unwrap();
        let back: GamePrefs = toml::from_str(&text).unwrap();
        assert_eq!(back, p);
        assert!(back.get("steam:730").favourite);
        assert!(!back.get("epic:x").hidden);
    }
}
