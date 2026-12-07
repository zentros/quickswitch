//! Installed games for QS Launcher, from every store on the PC plus games added by hand.
//!
//! Sources: Steam (`libraryfolders.vdf` + `appmanifest_*.acf`, cover art from Steam's local
//! library cache), Epic (`.item` manifests) and GOG (registry) on Windows, Lutris and Heroic on
//! Linux, and `library.toml` in the config folder for manual entries and hidden games.

pub mod appinfo;
pub mod heroic;
pub mod lutris;
pub mod runners;
pub mod vdf;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Steam,
    Epic,
    Gog,
    Lutris,
    Heroic,
    Manual,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Steam => "Steam",
            Source::Epic => "Epic",
            Source::Gog => "GOG",
            Source::Lutris => "Lutris",
            Source::Heroic => "Heroic",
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
    /// False for a game you own but haven't installed (its launch installs it).
    #[serde(default = "yes")]
    pub installed: bool,
    /// Genres, as the store names them ("Action", "Racing"...).
    #[serde(default)]
    pub genres: Vec<String>,
    /// Linux: how its store set up a Windows game (Lutris, Heroic), so the launcher can run it
    /// the same way without the store.
    #[serde(default)]
    pub wine: Option<WineSetup>,
}

/// A store's Wine setup for one game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WineSetup {
    /// Its prefix (Proton-style ones have the Wine prefix in `pfx`).
    pub prefix: Option<PathBuf>,
    /// The store's runner, as a [`runners::Runner`] id (`wine:lutris-GE-Proton8-26-x86_64`).
    pub runner: Option<String>,
    /// Environment variables the store sets for it.
    pub env: Vec<(String, String)>,
}

fn yes() -> bool {
    true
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<PathBuf>,
}

impl UserLibrary {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    /// Adds a game by hand: a `[[game]]` block at the end of the file (the rest, comments
    /// included, stays as it is). Returns its id (`manual:<n>:<title>`).
    pub fn add_game(path: &Path, title: &str, exe: &Path) -> Result<String, String> {
        let n = Self::load(path).games.len();
        let entry = ManualGame { title: title.to_string(), exe: exe.to_path_buf(), args: String::new(), cover: None };
        let block = toml::to_string(&entry).map_err(|e| e.to_string())?;
        let mut text = std::fs::read_to_string(path).unwrap_or_default();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text += &format!("\n[[game]]\n{block}");
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text).map_err(|e| e.to_string())?;
        Ok(format!("manual:{n}:{title}"))
    }

    /// Takes a game added by hand (`manual:<n>:<title>`) out of the file. The file is rewritten,
    /// so its comments go. Returns the games below it, whose numbers went down by one: (old id,
    /// new id).
    pub fn remove_game(path: &Path, id: &str) -> Result<Vec<(String, String)>, String> {
        let mut lib = Self::load(path);
        let (n, title) = id.strip_prefix("manual:").and_then(|r| r.split_once(':')).ok_or("it wasn't added by hand")?;
        let i: usize = n.parse().map_err(|_| "it wasn't added by hand")?;
        if lib.games.get(i).is_none_or(|g| g.title != title) {
            return Err("library.toml changed; refresh the library".into());
        }
        lib.games.remove(i);
        let text = toml::to_string_pretty(&lib).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())?;
        let moved = lib.games.iter().enumerate().skip(i);
        Ok(moved.map(|(j, g)| (format!("manual:{}:{}", j + 1, g.title), format!("manual:{j}:{}", g.title))).collect())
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
    // QS_NO_STORES: only games added by hand (UI previews compare the same library everywhere).
    if std::env::var_os("QS_NO_STORES").is_none() {
        games.extend(steam::scan());
        #[cfg(windows)]
        {
            games.extend(epic::scan());
            games.extend(gog::scan());
        }
        #[cfg(target_os = "linux")]
        {
            games.extend(lutris::scan());
            games.extend(heroic::scan());
        }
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
            installed: true,
            genres: Vec::new(),
            wine: None,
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

    #[cfg(windows)]
    pub fn steam_dir() -> Option<PathBuf> {
        if let Some(p) = reg::string(reg::HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath") {
            return Some(PathBuf::from(p.replace('/', "\\")));
        }
        let default = PathBuf::from(r"C:\Program Files (x86)\Steam");
        default.exists().then_some(default)
    }

    /// Where Steam keeps each game's compatibility tool (Proton build) in `config/config.vdf`.
    pub const COMPAT_MAPPING: [&str; 5] = ["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"];

    /// The compatibility tool Steam runs a game with, if one is set for it.
    pub fn compat_tool_of(config: &str, appid: &str) -> Option<String> {
        let v = vdf::parse(config);
        let path = COMPAT_MAPPING.iter().map(|k| k.to_ascii_lowercase()).chain([appid.to_string()]);
        let m = path.into_iter().try_fold(&v, |v, k| v.get(&k))?;
        m.str("name").filter(|n| !n.is_empty()).map(String::from)
    }

    /// `config.vdf` with a game's compatibility tool set to `tool` (as Steam's own picker does).
    pub fn with_compat_tool(config: &str, appid: &str, tool: &str) -> String {
        vdf::set_block(config, &COMPAT_MAPPING, appid, Some(&[("name", tool), ("config", ""), ("priority", "250")]))
    }

    /// Native Steam (`~/.steam/steam` links to wherever it lives), then the Flatpak and Snap ones.
    #[cfg(not(windows))]
    pub fn steam_dir() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        linux_dirs(&home).into_iter().find(|d| d.join("steamapps").is_dir())
    }

    /// Where Steam keeps its files on Linux, most common first.
    pub fn linux_dirs(home: &Path) -> Vec<PathBuf> {
        vec![
            home.join(".steam/steam"),
            home.join(".local/share/Steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
            home.join("snap/steam/common/.local/share/Steam"),
        ]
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

    pub fn library_dirs(steam: &Path) -> Vec<PathBuf> {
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
            installed: true,
            genres: Vec::new(),
            wine: None,
        })
    }

    /// Every `appmanifest_*.acf` in every library folder: (library folder, file text).
    fn manifests(steam: &Path) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for lib in library_dirs(steam) {
            let Ok(entries) = std::fs::read_dir(lib.join("steamapps")) else { continue };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("appmanifest_")
                    && name.ends_with(".acf")
                    && let Ok(text) = std::fs::read_to_string(e.path())
                {
                    out.push((lib.clone(), text));
                }
            }
        }
        out
    }

    fn genres(info: Option<&appinfo::AppInfo>) -> Vec<String> {
        info.map(|a| a.genres.iter().filter_map(|g| appinfo::genre_name(*g)).map(str::to_string).collect())
            .unwrap_or_default()
    }

    /// Apps the accounts on this PC have played or set up: everything in `localconfig.vdf`'s app
    /// list. Steam's license list itself is encrypted, and its other caches (the store's pictures in
    /// `appcache/librarycache`, library pages in `config/librarycache`) also hold games that were
    /// only looked at or are shared by family, so they aren't used. A game bought but never started
    /// shows once it has been started (or installed) once.
    pub fn owned_ids(steam: &Path) -> std::collections::HashSet<String> {
        let mut ids = std::collections::HashSet::new();
        let Ok(users) = std::fs::read_dir(steam.join("userdata")) else { return ids };
        for user in users.flatten() {
            let config = user.path().join("config");
            if let Ok(text) = std::fs::read_to_string(config.join("localconfig.vdf")) {
                let v = vdf::parse(&text);
                let apps = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]
                    .iter()
                    .try_fold(&v, |node, key| node.get(key));
                if let Some(apps) = apps.and_then(vdf::Value::map) {
                    ids.extend(apps.keys().cloned());
                }
            }
        }
        ids
    }

    /// Installed games, then games in the Steam library that aren't installed (from
    /// [`owned_ids`]; `appinfo.vdf` says which of those are games and what they're called).
    pub fn scan() -> Vec<Game> {
        let Some(steam) = steam_dir() else { return Vec::new() };
        let info = appinfo::load(&steam);
        let mut games: Vec<Game> = Vec::new();
        let mut known: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (lib, text) in manifests(&steam) {
            // Anything with a manifest (installed or downloading) isn't offered for install.
            if let Some(id) = vdf::parse(&text).get("AppState").and_then(|a| a.str("appid")) {
                known.insert(id.to_string());
            }
            if let Some(mut g) = read_manifest(&steam, &lib, &text)
                && !games.iter().any(|x| x.id == g.id)
            {
                let appid = g.id.trim_start_matches("steam:").parse().ok();
                g.genres = genres(appid.and_then(|a| info.get(&a)));
                games.push(g);
            }
        }
        let mut owned: Vec<String> = owned_ids(&steam).into_iter().collect();
        owned.sort();
        for id in owned {
            let Ok(appid) = id.parse::<u32>() else { continue };
            let Some(app) = info.get(&appid) else { continue };
            // A store page that moved keeps its old app under this name.
            let moved = app.name.contains("Migrated to Another");
            if app.kind != "game" || app.name.is_empty() || known.contains(&id) || is_tool(&app.name) || moved {
                continue;
            }
            let Art { cover, banner, hero, logo } = art(&steam, &id);
            games.push(Game {
                id: format!("steam:{id}"),
                title: app.name.clone(),
                source: Source::Steam,
                install_dir: None,
                launch: Launch::Uri(format!("steam://install/{id}")),
                cover,
                banner,
                hero,
                logo,
                last_played: 0,
                installed: false,
                genres: genres(Some(app)),
                wine: None,
            });
        }
        games
    }

    /// A Steam download or update in progress.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Download {
        pub id: String,
        pub title: String,
        pub done: u64,
        pub total: u64,
        pub paused: bool,
        /// An update to a game that is already installed (it stays playable meanwhile).
        pub update: bool,
        /// Steam is working on it now (not queued or paused).
        pub active: bool,
    }

    /// Reads one manifest's download state, or `None` if nothing is being downloaded.
    pub fn read_download(text: &str) -> Option<Download> {
        let v = vdf::parse(text);
        let app = v.get("AppState")?;
        let flags: u32 = app.str("StateFlags").and_then(|f| f.parse().ok()).unwrap_or(0);
        // Update running / started, preallocating, downloading, staging, committing.
        const ACTIVE: u32 = 256 | 1024 | 524_288 | 1_048_576 | 2_097_152 | 4_194_304;
        let installed = flags & 4 != 0;
        // A new install shows even while queued or paused; an update to an installed game only
        // while Steam is actually working on it (Steam keeps many updates waiting).
        if installed && (flags & ACTIVE == 0 || flags & 512 != 0) {
            return None;
        }
        let num = |k: &str| app.str(k).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        // Size on disk (staged) is the honest total; what's downloaded is compressed and smaller.
        let (done, total) = if num("BytesToStage") > 0 {
            (num("BytesStaged"), num("BytesToStage"))
        } else {
            (num("BytesDownloaded"), num("BytesToDownload"))
        };
        let name = app.str("name").unwrap_or("A game").to_string();
        if is_tool(&name) {
            return None;
        }
        Some(Download {
            id: format!("steam:{}", app.str("appid")?),
            title: name,
            done,
            total,
            paused: flags & 512 != 0,
            // Downloading, staging or started (Steam is working on it, not just queued).
            active: flags & 512 == 0 && flags & (1024 | 1_048_576 | 2_097_152) != 0,
            update: installed,
        })
    }

    /// Everything Steam is downloading or has queued.
    pub fn downloads() -> Vec<Download> {
        let Some(steam) = steam_dir() else { return Vec::new() };
        manifests(&steam).iter().filter_map(|(_, t)| read_download(t)).collect()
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
            installed: true,
            genres: Vec::new(),
            wine: None,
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
    #[allow(unused_imports)] // only the Windows scan uses it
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
                installed: true,
                genres: Vec::new(),
                wine: None,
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
        let library = Path::new("SteamLibrary");
        let g = steam::read_manifest(Path::new("Steam"), library, text).unwrap();
        assert_eq!(g.id, "steam:730");
        assert_eq!(g.launch, Launch::Uri("steam://rungameid/730".into()));
        assert_eq!(
            g.install_dir.unwrap(),
            library.join("steamapps").join("common").join("Counter-Strike Global Offensive")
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
    fn steam_downloads_are_read() {
        let m = |flags: &str| {
            format!(
                r#""AppState" {{ "appid" "9" "name" "Game" "StateFlags" "{flags}"
                "BytesToDownload" "1000" "BytesDownloaded" "250" }}"#
            )
        };
        let d = steam::read_download(&m("1026")).unwrap();
        assert_eq!((d.done, d.total, d.paused, d.update, d.active), (250, 1000, false, false, true));
        assert!(steam::read_download(&m("4")).is_none());
        assert!(steam::read_download(&m("1538")).unwrap().paused); // new install, paused
        assert!(steam::read_download(&m("6")).is_none()); // update waiting
        assert!(steam::read_download(&m("1542")).is_none()); // update paused
        assert!(steam::read_download(&m("1030")).unwrap().update); // update downloading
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
            installed: true,
            genres: Vec::new(),
            wine: None,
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

    #[test]
    fn steam_compat_tool_round_trips() {
        let cfg = "\"InstallConfigStore\"
{
	\"Software\"
	{
		\"Valve\"
		{
			\"Steam\"
			{
				\"SentryFile\"		\"x\"
			}
		}
	}
}
";
        assert_eq!(steam::compat_tool_of(cfg, "730"), None);
        let set = steam::with_compat_tool(cfg, "730", "GE-Proton10-4");
        assert_eq!(steam::compat_tool_of(&set, "730").as_deref(), Some("GE-Proton10-4"));
        assert_eq!(steam::compat_tool_of(&set, "731"), None);
        assert!(set.contains("\"SentryFile\"		\"x\""));
        let again = steam::with_compat_tool(&set, "730", "proton_9");
        assert_eq!(steam::compat_tool_of(&again, "730").as_deref(), Some("proton_9"));
        assert_eq!(again.matches("\"730\"").count(), 1);
    }

    #[test]
    fn adds_a_game_keeping_the_comments() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("library.toml");
        UserLibrary::create_example(&p).unwrap();
        let exe = dir.path().join("Game \"X\"").join("x.exe");
        assert_eq!(UserLibrary::add_game(&p, "X: The Game", &exe).unwrap(), "manual:0:X: The Game");
        assert_eq!(UserLibrary::add_game(&p, "Y", Path::new("/y/y.exe")).unwrap(), "manual:1:Y");
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# QS Launcher library"));
        let lib = UserLibrary::load(&p);
        assert_eq!(lib.games.len(), 2);
        assert_eq!(lib.games[0].title, "X: The Game");
        assert_eq!(lib.games[0].exe, exe);
        let ids: Vec<String> = scan_ids(&p);
        assert_eq!(ids, ["manual:0:X: The Game", "manual:1:Y"]);
    }

    fn scan_ids(p: &Path) -> Vec<String> {
        let lib = UserLibrary::load(p);
        lib.games.iter().enumerate().map(|(i, g)| format!("manual:{i}:{}", g.title)).collect()
    }

    #[test]
    fn removes_a_game_added_by_hand() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("library.toml");
        std::fs::write(
            &p,
            "hidden = [\"steam:1\"]
[[game]]
title = \"A\"
exe = 'a.exe'
[[game]]
title = \"B\"
exe = 'b.exe'
",
        )
        .unwrap();
        assert!(UserLibrary::remove_game(&p, "manual:1:A").is_err());
        assert!(UserLibrary::remove_game(&p, "steam:1").is_err());
        let moved = UserLibrary::remove_game(&p, "manual:0:A").unwrap();
        assert_eq!(moved, [("manual:1:B".to_string(), "manual:0:B".to_string())]);
        let lib = UserLibrary::load(&p);
        assert_eq!(lib.hidden, vec!["steam:1"]);
        assert_eq!(lib.games.len(), 1);
        assert_eq!(lib.games[0].title, "B");
    }
}
