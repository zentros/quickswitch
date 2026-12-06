//! Installed games for QS Launcher, from every store on the PC plus games added by hand.
//!
//! Sources: Steam (`libraryfolders.vdf` + `appmanifest_*.acf`, cover art from Steam's local
//! library cache), Epic (`.item` manifests), GOG (registry), and `library.toml` in the config
//! folder for manual entries and hidden games.

pub mod vdf;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Steam,
    Epic,
    Gog,
    Manual,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Steam => "Steam",
            Source::Epic => "Epic",
            Source::Gog => "GOG",
            Source::Manual => "Added",
        }
    }
}

/// How to start a game.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Launch {
    /// Opened with the shell, e.g. `steam://rungameid/730`. The store starts the game.
    Uri(String),
    /// Started directly.
    Exe { path: PathBuf, args: String, dir: Option<PathBuf> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    /// Stable id: `steam:730`, `epic:<AppName>`, `gog:<id>`, `manual:<title>`.
    pub id: String,
    pub title: String,
    pub source: Source,
    /// Where the game's files are. Its running processes are found by this folder.
    pub install_dir: Option<PathBuf>,
    pub launch: Launch,
    /// Portrait cover (2:3), if there is one on disk.
    pub cover: Option<PathBuf>,
    /// Wide banner, used when there is no cover.
    pub banner: Option<PathBuf>,
    /// Large wide key art for the background behind the selected game.
    #[serde(default)]
    pub hero: Option<PathBuf>,
    /// The game's logo (transparent PNG), drawn over the hero art.
    #[serde(default)]
    pub logo: Option<PathBuf>,
    /// Unix seconds; 0 = never or unknown.
    pub last_played: u64,
}

/// `library.toml`: games added by hand, and games to hide.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserLibrary {
    /// Game ids not to show, e.g. `["steam:993090"]`.
    pub hidden: Vec<String>,
    #[serde(rename = "game")]
    pub games: Vec<ManualGame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualGame {
    pub title: String,
    pub exe: PathBuf,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub cover: Option<PathBuf>,
}

impl UserLibrary {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    /// Writes a commented example if the file doesn't exist yet, so it's easy to edit.
    pub fn create_example(path: &Path) -> std::io::Result<()> {
        if path.exists() {
            return Ok(());
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(
            path,
            "# QS Launcher library: add games by hand, or hide games.\n\
             # hidden = [\"steam:993090\"]\n\
             #\n\
             # [[game]]\n\
             # title = \"My Game\"\n\
             # exe = 'C:\\Games\\My Game\\game.exe'\n\
             # args = \"\"\n\
             # cover = 'C:\\Games\\My Game\\cover.jpg'   # optional, portrait 2:3 looks best\n",
        )
    }
}

/// Everything installed, most recently played first, without hidden games.
pub fn scan(user_library: &Path) -> Vec<Game> {
    let user = UserLibrary::load(user_library);
    let mut games = Vec::new();
    #[cfg(windows)]
    {
        games.extend(steam::scan());
        games.extend(epic::scan());
        games.extend(gog::scan());
    }
    for (i, m) in user.games.iter().enumerate() {
        games.push(Game {
            id: format!("manual:{i}:{}", m.title),
            title: m.title.clone(),
            source: Source::Manual,
            install_dir: m.exe.parent().map(Path::to_path_buf),
            launch: Launch::Exe {
                path: m.exe.clone(),
                args: m.args.clone(),
                dir: m.exe.parent().map(Path::to_path_buf),
            },
            cover: m.cover.clone(),
            banner: None,
            hero: None,
            logo: None,
            last_played: 0,
        });
    }
    games.retain(|g| !user.hidden.contains(&g.id));
    games.sort_by(|a, b| {
        b.last_played.cmp(&a.last_played).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    games
}

/// True if `path` is inside `dir` (case-insensitive, as on Windows).
pub fn path_in(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
        let s = s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s);
        s.trim_end_matches('\\').to_string()
    };
    let (p, d) = (norm(path), norm(dir));
    !d.is_empty() && (p == d || p.starts_with(&(d + "\\")))
}

/// The library entry a running executable belongs to.
pub fn game_for_exe<'a>(games: &'a [Game], exe: &Path) -> Option<&'a Game> {
    games.iter().filter(|g| g.install_dir.as_deref().is_some_and(|d| path_in(exe, d))).max_by_key(|g| {
        // The deepest install folder wins (a game inside another game's folder).
        g.install_dir.as_ref().map(|d| d.as_os_str().len()).unwrap_or(0)
    })
}

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::System::Registry::{HKEY, RRF_RT_REG_SZ, RegGetValueW};
    pub use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A string value, or `None`.
    pub fn string(root: HKEY, key: &str, name: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u16; 2048];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: buf/size describe a valid buffer; strings are NUL-terminated.
        let rc = unsafe {
            RegGetValueW(
                root,
                k.as_ptr(),
                n.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != 0 {
            return None;
        }
        let len = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    /// Names of a key's subkeys.
    pub fn subkeys(root: HKEY, key: &str) -> Vec<String> {
        use windows_sys::Win32::System::Registry::{KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW};
        let k = wide(key);
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: valid out-pointer; the key is closed below.
        if unsafe { RegOpenKeyExW(root, k.as_ptr(), 0, KEY_READ, &mut h) } != 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: name/len describe a valid buffer.
            let rc = unsafe {
                RegEnumKeyExW(
                    h,
                    i,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if rc != 0 {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        // SAFETY: h was opened above.
        unsafe { RegCloseKey(h) };
        out
    }
}

pub mod steam {
    //! Steam: every library folder, every installed app that is a game.
    use super::*;

    /// Apps Steam installs that aren't games.
    fn is_tool(name: &str) -> bool {
        let n = name.to_lowercase();
        ["proton", "steam linux runtime", "steamworks", "steamvr", "steam controller configs"]
            .iter()
            .any(|p| n.starts_with(p))
            || n.ends_with(" sdk")
            || n.contains("dedicated server")
            || n.contains("redistributable")
    }

    pub fn steam_dir() -> Option<PathBuf> {
        #[cfg(windows)]
        if let Some(p) = reg::string(reg::HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath") {
            return Some(PathBuf::from(p.replace('/', "\\")));
        }
        let default = PathBuf::from(r"C:\Program Files (x86)\Steam");
        default.exists().then_some(default)
    }

    /// Pictures from Steam's library cache.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Art {
        pub cover: Option<PathBuf>,
        pub banner: Option<PathBuf>,
        pub hero: Option<PathBuf>,
        pub logo: Option<PathBuf>,
    }

    /// The best pictures in Steam's library cache.
    pub fn art(steam: &Path, appid: &str) -> Art {
        let cache = steam.join("appcache").join("librarycache");
        let mut files = Vec::new();
        let dir = cache.join(appid);
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else { continue };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    files.push(p);
                }
            }
        }
        let find = |names: &[&str]| {
            names
                .iter()
                .find_map(|n| files.iter().find(|f| f.file_name().is_some_and(|x| x.eq_ignore_ascii_case(n))).cloned())
        };
        let old = |suffix: &str| Some(cache.join(format!("{appid}_{suffix}"))).filter(|p| p.exists());
        let cover = find(&["library_600x900.jpg", "library_capsule.jpg"]).or_else(|| old("library_600x900.jpg"));
        let banner = find(&["header.jpg", "library_header.jpg"]).or_else(|| old("header.jpg"));
        let hero = find(&["library_hero.jpg"]).or_else(|| old("library_hero.jpg"));
        let logo = find(&["logo.png"]).or_else(|| old("logo.png"));
        Art { cover, banner, hero, logo }
    }

    fn library_dirs(steam: &Path) -> Vec<PathBuf> {
        let mut dirs = vec![steam.to_path_buf()];
        if let Ok(text) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
            let v = vdf::parse(&text);
            if let Some(folders) = v.get("libraryfolders").and_then(vdf::Value::map) {
                for f in folders.values() {
                    if let Some(p) = f.str("path") {
                        let p = PathBuf::from(p);
                        if !dirs.iter().any(|d| path_in(d, &p) && path_in(&p, d)) {
                            dirs.push(p);
                        }
                    }
                }
            }
        }
        dirs
    }

    /// Reads one `appmanifest_*.acf`.
    pub fn read_manifest(steam: &Path, library: &Path, text: &str) -> Option<Game> {
        let v = vdf::parse(text);
        let app = v.get("AppState")?;
        let appid = app.str("appid")?.to_string();
        let name = app.str("name")?.to_string();
        let flags: u32 = app.str("StateFlags").and_then(|f| f.parse().ok()).unwrap_or(0);
        if flags & 4 == 0 || is_tool(&name) {
            return None; // not fully installed, or not a game
        }
        let install_dir = app.str("installdir").map(|d| library.join("steamapps").join("common").join(d));
        let Art { cover, banner, hero, logo } = art(steam, &appid);
        Some(Game {
            id: format!("steam:{appid}"),
            title: name,
            source: Source::Steam,
            install_dir,
            launch: Launch::Uri(format!("steam://rungameid/{appid}")),
            cover,
            banner,
            hero,
            logo,
            last_played: app.str("LastPlayed").and_then(|t| t.parse().ok()).unwrap_or(0),
        })
    }

    pub fn scan() -> Vec<Game> {
        let Some(steam) = steam_dir() else { return Vec::new() };
        let mut games: Vec<Game> = Vec::new();
        for lib in library_dirs(&steam) {
            let Ok(entries) = std::fs::read_dir(lib.join("steamapps")) else { continue };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(e.path())
                    && let Some(g) = read_manifest(&steam, &lib, &text)
                    && !games.iter().any(|x| x.id == g.id)
                {
                    games.push(g);
                }
            }
        }
        games
    }
}

pub mod epic {
    //! Epic Games Store: `.item` manifests written by the Epic launcher.
    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Item {
        display_name: String,
        install_location: PathBuf,
        #[serde(default)]
        launch_executable: String,
        app_name: String,
        #[serde(default)]
        catalog_namespace: String,
        #[serde(default)]
        catalog_item_id: String,
        #[serde(default)]
        app_categories: Vec<String>,
        #[serde(default, rename = "bIsIncompleteInstall")]
        incomplete: bool,
    }

    pub fn read_item(text: &str) -> Option<Game> {
        let it: Item = serde_json::from_str(text).ok()?;
        if it.incomplete || !it.app_categories.iter().any(|c| c == "games") || it.launch_executable.is_empty() {
            return None; // engine plugins, tools, half-installed games
        }
        let uri = format!(
            "com.epicgames.launcher://apps/{}%3A{}%3A{}?action=launch&silent=true",
            it.catalog_namespace, it.catalog_item_id, it.app_name
        );
        Some(Game {
            id: format!("epic:{}", it.app_name),
            title: it.display_name,
            source: Source::Epic,
            install_dir: Some(it.install_location),
            launch: Launch::Uri(uri),
            cover: None,
            banner: None,
            hero: None,
            logo: None,
            last_played: 0,
        })
    }

    pub fn scan() -> Vec<Game> {
        let dir = PathBuf::from(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "item"))
            .filter_map(|e| read_item(&std::fs::read_to_string(e.path()).ok()?))
            .collect()
    }
}

pub mod gog {
    //! GOG: games register under HKLM\SOFTWARE\WOW6432Node\GOG.com\Games. They are DRM-free, so
    //! they start directly.
    use super::*;

    #[cfg(windows)]
    pub fn scan() -> Vec<Game> {
        const ROOT: &str = r"SOFTWARE\WOW6432Node\GOG.com\Games";
        let mut games = Vec::new();
        for id in reg::subkeys(reg::HKEY_LOCAL_MACHINE, ROOT) {
            let key = format!(r"{ROOT}\{id}");
            let get = |n: &str| reg::string(reg::HKEY_LOCAL_MACHINE, &key, n);
            let (Some(title), Some(exe)) = (get("gameName"), get("exe")) else { continue };
            let dir = get("path").map(PathBuf::from);
            let work = get("workingDir").filter(|s| !s.is_empty()).map(PathBuf::from).or_else(|| dir.clone());
            games.push(Game {
                id: format!("gog:{id}"),
                title,
                source: Source::Gog,
                install_dir: dir,
                launch: Launch::Exe {
                    path: PathBuf::from(exe),
                    args: get("launchParam").unwrap_or_default(),
                    dir: work,
                },
                cover: None,
                banner: None,
                hero: None,
                logo: None,
                last_played: 0,
            });
        }
        games
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_manifest_becomes_a_game() {
        let text = r#""AppState" { "appid" "730" "name" "Counter-Strike 2" "StateFlags" "4"
            "installdir" "Counter-Strike Global Offensive" "LastPlayed" "1796585146" }"#;
        let g = steam::read_manifest(Path::new(r"C:\Steam"), Path::new(r"D:\SteamLibrary"), text).unwrap();
        assert_eq!(g.id, "steam:730");
        assert_eq!(g.launch, Launch::Uri("steam://rungameid/730".into()));
        assert_eq!(
            g.install_dir.unwrap(),
            PathBuf::from(r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive")
        );
        assert_eq!(g.last_played, 1796585146);
    }

    #[test]
    fn steam_tools_and_partial_installs_are_skipped() {
        let m = |name: &str, flags: &str| {
            format!(r#""AppState" {{ "appid" "1" "name" "{name}" "StateFlags" "{flags}" "installdir" "x" }}"#)
        };
        let read = |t: String| steam::read_manifest(Path::new("C:/s"), Path::new("C:/s"), &t);
        assert!(read(m("Proton Experimental", "4")).is_none());
        assert!(read(m("Steam Linux Runtime - Soldier", "4")).is_none());
        assert!(read(m("Steamworks Common Redistributables", "4")).is_none());
        assert!(read(m("Source SDK", "4")).is_none());
        assert!(read(m("BeamNG.drive", "1026")).is_none()); // downloading
        assert!(read(m("BeamNG.drive", "4")).is_some());
    }

    #[test]
    fn epic_plugins_are_skipped_games_kept() {
        let plugin = r#"{"DisplayName":"Fab UE Plugin","InstallLocation":"D:\\UE","LaunchExecutable":"",
            "AppName":"FabPlugin","AppCategories":["plugins"]}"#;
        assert!(epic::read_item(plugin).is_none());
        let game = r#"{"DisplayName":"Fortnite","InstallLocation":"C:\\Epic\\Fortnite","LaunchExecutable":"F.exe",
            "AppName":"Fortnite","CatalogNamespace":"fn","CatalogItemId":"abc","AppCategories":["public","games"]}"#;
        let g = epic::read_item(game).unwrap();
        assert_eq!(g.id, "epic:Fortnite");
        assert!(matches!(g.launch, Launch::Uri(ref u) if u.contains("fn%3Aabc%3AFortnite")));
    }

    #[test]
    fn processes_map_to_games_by_folder() {
        let g = |id: &str, dir: &str| Game {
            id: id.into(),
            title: id.into(),
            source: Source::Manual,
            install_dir: Some(dir.into()),
            launch: Launch::Uri(String::new()),
            cover: None,
            banner: None,
            hero: None,
            logo: None,
            last_played: 0,
        };
        let games = vec![g("a", r"D:\Games\A"), g("ab", r"D:\Games\A\B"), g("c", r"D:\Games\C")];
        let found = |p: &str| game_for_exe(&games, Path::new(p)).map(|g| g.id.as_str());
        assert_eq!(found(r"d:\games\a\bin\a.exe"), Some("a"));
        assert_eq!(found(r"D:\Games\A\B\b.exe"), Some("ab"));
        assert_eq!(found(r"D:\Games\AB\x.exe"), None);
        assert_eq!(found(r"\\?\D:\Games\C\c.exe"), Some("c"));
    }

    #[test]
    fn user_library_hides_and_adds() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("library.toml");
        UserLibrary::create_example(&p).unwrap();
        assert!(UserLibrary::load(&p).games.is_empty());
        std::fs::write(&p, "hidden = [\"steam:1\"]\n[[game]]\ntitle = \"Mine\"\nexe = 'C:\\G\\mine.exe'\n").unwrap();
        let lib = UserLibrary::load(&p);
        assert_eq!(lib.hidden, vec!["steam:1"]);
        assert_eq!(lib.games[0].title, "Mine");
    }
}
