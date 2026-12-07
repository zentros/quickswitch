//! Heroic Games Launcher (Linux): installed Epic (Legendary), GOG, Amazon (Nile) and side-loaded
//! games, from Heroic's config folder (native or Flatpak).
//!
//! GOG games for Windows and games added by hand in Heroic run without Heroic: QS Launcher takes
//! the exe (GOG's `goggame-<id>.info`), the prefix and the Wine or Proton build from Heroic's
//! per-game settings (docs/LINUX.md §5). Epic and Amazon games need their store's sign-in, so they
//! still start through `heroic://launch?appName=..&runner=..`.

use super::*;
use serde_json::Value;
use std::collections::HashMap;

/// Heroic's config folder: native, then Flatpak.
pub fn config_dirs(home: &Path) -> Vec<PathBuf> {
    vec![home.join(".config/heroic"), home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic")]
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn str_of<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).filter(|s| !s.is_empty())
}

fn game(runner: &str, app: &str, title: &str, dir: Option<&str>) -> Game {
    Game {
        id: format!("heroic:{runner}:{app}"),
        title: title.to_string(),
        source: Source::Heroic,
        install_dir: dir.map(PathBuf::from),
        launch: Launch::Uri(format!("heroic://launch?appName={app}&runner={runner}")),
        cover: None,
        banner: None,
        hero: None,
        logo: None,
        last_played: 0,
        installed: true,
        genres: Vec::new(),
        wine: None,
    }
}

/// Titles by app name from one of Heroic's store caches (`{"games": [...]}` or `{"library": [...]}`).
fn titles(cache: Option<Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(cache) = cache else { return out };
    for list in ["games", "library"] {
        for g in cache.get(list).and_then(Value::as_array).into_iter().flatten() {
            if let (Some(app), Some(title)) = (str_of(g, &["app_name", "appName"]), str_of(g, &["title"])) {
                out.insert(app.to_string(), title.to_string());
            }
        }
    }
    out
}

/// Heroic's settings for one game (`GamesConfig/<app>.json`): prefix, runner, environment.
pub fn wine_setup(dir: &Path, app: &str) -> Option<WineSetup> {
    let v = read_json(&dir.join("GamesConfig").join(format!("{app}.json")))?;
    let g = v.get(app)?;
    let version = g.get("wineVersion");
    let bin = version.and_then(|w| str_of(w, &["bin"])).map(PathBuf::from);
    let kind = version.and_then(|w| str_of(w, &["type"])).unwrap_or("wine");
    let runner = bin.map(|b| {
        let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        match kind {
            "proton" => format!("proton:{}", name(b.parent()).unwrap_or_default()),
            _ if b.starts_with("/usr") => "wine:system".to_string(),
            _ => format!("wine:{}", name(b.parent().and_then(Path::parent)).unwrap_or_default()),
        }
    });
    let env = g
        .get("enviromentOptions")
        .or_else(|| g.get("environmentOptions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| Some((str_of(e, &["key"])?.to_string(), str_of(e, &["value"]).unwrap_or("").to_string())))
        .collect();
    Some(WineSetup { prefix: str_of(g, &["winePrefix"]).map(PathBuf::from), runner, env })
}

/// A GOG game's main program, from the `goggame-<id>.info` in its folder.
pub fn gog_play_task(install: &Path, app: &str) -> Option<Launch> {
    let info = read_json(&install.join(format!("goggame-{app}.info")))?;
    let tasks = info.get("playTasks")?.as_array()?;
    let t = tasks
        .iter()
        .find(|t| t.get("isPrimary").and_then(Value::as_bool) == Some(true))
        .or_else(|| tasks.iter().find(|t| str_of(t, &["category"]) == Some("game")))?;
    let rel = |k: &str| {
        str_of(t, &[k])
            .map(|p| p.split(['\\', '/']).filter(|s| !s.is_empty()).fold(install.to_path_buf(), |a, s| a.join(s)))
    };
    let path = rel("path")?;
    let dir = rel("workingDir").or_else(|| path.parent().map(Path::to_path_buf));
    Some(Launch::Exe { path, args: str_of(t, &["arguments"]).unwrap_or("").to_string(), dir })
}

/// Installed games in one Heroic config folder.
pub fn read_config(dir: &Path) -> Vec<Game> {
    let mut games = Vec::new();

    // Epic, through Legendary: {"<AppName>": {"title", "install_path", ...}}
    if let Some(Value::Object(m)) = read_json(&dir.join("legendaryConfig/legendary/installed.json")) {
        for (app, g) in &m {
            let title = str_of(g, &["title"]).unwrap_or(app);
            games.push(game("legendary", app, title, str_of(g, &["install_path"])));
        }
    }

    // GOG: {"installed": [{"appName", "install_path"}]}, titles from the store cache.
    let gog_titles = titles(
        read_json(&dir.join("store_cache/gog_library.json")).or_else(|| read_json(&dir.join("gog_store/library.json"))),
    );
    if let Some(list) = read_json(&dir.join("gog_store/installed.json")) {
        for g in list.get("installed").and_then(Value::as_array).into_iter().flatten() {
            let Some(app) = str_of(g, &["appName", "app_name"]) else { continue };
            let title = gog_titles.get(app).map_or(app, String::as_str);
            let mut game = game("gog", app, title, str_of(g, &["install_path"]));
            // Windows builds run here directly; native ones keep going through Heroic.
            let windows = str_of(g, &["platform"]).is_none_or(|p| p.eq_ignore_ascii_case("windows"));
            if windows && let Some(launch) = game.install_dir.as_deref().and_then(|d| gog_play_task(d, app)) {
                game.launch = launch;
                game.wine = Some(wine_setup(dir, app).unwrap_or_default());
            }
            games.push(game);
        }
    }

    // Amazon, through Nile: [{"id", "path"}], titles from the store cache.
    let nile_titles = titles(read_json(&dir.join("store_cache/nile_library.json")));
    if let Some(Value::Array(list)) = read_json(&dir.join("nile_config/nile/installed.json")) {
        for g in &list {
            let Some(app) = str_of(g, &["id", "appName"]) else { continue };
            let title = nile_titles.get(app).map_or(app, String::as_str);
            games.push(game("nile", app, title, str_of(g, &["path", "install_path"])));
        }
    }

    // Added by hand in Heroic: {"games": [{"app_name", "title", "folder_name", "is_installed"}]}
    if let Some(lib) = read_json(&dir.join("sideload_apps/library.json")) {
        for g in lib.get("games").and_then(Value::as_array).into_iter().flatten() {
            if g.get("is_installed").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let (Some(app), Some(title)) = (str_of(g, &["app_name"]), str_of(g, &["title"])) else { continue };
            let mut game = game("sideload", app, title, str_of(g, &["folder_name"]));
            if let Some(exe) = g.get("install").and_then(|i| str_of(i, &["executable"])).map(PathBuf::from) {
                let windows = exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
                let work = exe.parent().map(Path::to_path_buf);
                if game.install_dir.is_none() {
                    game.install_dir.clone_from(&work);
                }
                game.launch = Launch::Exe { path: exe, args: String::new(), dir: work };
                if windows {
                    game.wine = Some(wine_setup(dir, app).unwrap_or_default());
                }
            }
            games.push(game);
        }
    }
    games
}

/// Installed Heroic games; empty if Heroic isn't installed.
pub fn scan() -> Vec<Game> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let mut games: Vec<Game> = Vec::new();
    for dir in config_dirs(&home) {
        for g in read_config(&dir) {
            if !games.iter().any(|x| x.id == g.id) {
                games.push(g);
            }
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heroic_config_becomes_games() {
        let dir = tempfile::tempdir().unwrap();
        let put = |rel: &str, text: &str| {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put(
            "legendaryConfig/legendary/installed.json",
            r#"{"Fortnite": {"app_name": "Fortnite", "title": "Fortnite", "install_path": "/games/Fortnite"}}"#,
        );
        put(
            "gog_store/installed.json",
            r#"{"installed": [{"appName": "1207658924", "install_path": "/games/Witcher"}]}"#,
        );
        put("store_cache/gog_library.json", r#"{"games": [{"app_name": "1207658924", "title": "The Witcher"}]}"#);
        put(
            "sideload_apps/library.json",
            r#"{"games": [{"app_name": "abc", "title": "My Game", "folder_name": "/g/my"}]}"#,
        );
        let games = read_config(dir.path());
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["heroic:legendary:Fortnite", "heroic:gog:1207658924", "heroic:sideload:abc"]);
        assert_eq!(games[1].title, "The Witcher");
        assert_eq!(games[1].install_dir, Some(PathBuf::from("/games/Witcher")));
        assert_eq!(games[0].launch, Launch::Uri("heroic://launch?appName=Fortnite&runner=legendary".into()));
        assert!(read_config(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn gog_and_hand_added_games_run_without_heroic() {
        let dir = tempfile::tempdir().unwrap();
        let games_dir = dir.path().join("games/Witcher");
        let put = |p: &Path, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let cfg = dir.path().join("heroic");
        put(
            &cfg.join("gog_store/installed.json"),
            &format!(
                r#"{{"installed": [{{"appName": "1207658924", "platform": "windows", "install_path": {}}},
                    {{"appName": "42", "platform": "linux", "install_path": "/games/native"}}]}}"#,
                serde_json::to_string(&games_dir).unwrap()
            ),
        );
        put(
            &games_dir.join("goggame-1207658924.info"),
            r#"{"playTasks": [{"category": "document", "path": "manual.pdf"},
                {"isPrimary": true, "category": "game", "path": "bin\\witcher.exe", "arguments": "-fast", "workingDir": "bin"}]}"#,
        );
        put(
            &cfg.join("GamesConfig/1207658924.json"),
            r#"{"1207658924": {"winePrefix": "/home/u/Games/Heroic/Prefixes/Witcher",
                "wineVersion": {"bin": "/home/u/.config/heroic/tools/proton/GE-Proton10-4/proton", "name": "Proton - GE-Proton10-4", "type": "proton"},
                "enviromentOptions": [{"key": "DXVK_ASYNC", "value": "1"}]}}"#,
        );
        put(
            &cfg.join("sideload_apps/library.json"),
            r#"{"games": [{"app_name": "abc", "title": "Mine", "install": {"executable": "/g/mine/Mine.EXE", "platform": "Windows"}}]}"#,
        );
        put(
            &cfg.join("GamesConfig/abc.json"),
            r#"{"abc": {"winePrefix": "/p/abc", "wineVersion": {"bin": "/home/u/.config/heroic/tools/wine/Wine-GE-8-26/bin/wine", "type": "wine"}}}"#,
        );
        let games = read_config(&cfg);
        assert_eq!(games.len(), 3);
        let w = &games[0];
        assert_eq!(
            w.launch,
            Launch::Exe {
                path: games_dir.join("bin").join("witcher.exe"),
                args: "-fast".into(),
                dir: Some(games_dir.join("bin"))
            }
        );
        let wine = w.wine.as_ref().unwrap();
        assert_eq!(wine.prefix.as_deref(), Some(Path::new("/home/u/Games/Heroic/Prefixes/Witcher")));
        assert_eq!(wine.runner.as_deref(), Some("proton:GE-Proton10-4"));
        assert_eq!(wine.env, [("DXVK_ASYNC".to_string(), "1".to_string())]);
        // A native GOG game still starts through Heroic.
        assert!(matches!(games[1].launch, Launch::Uri(_)) && games[1].wine.is_none());
        let m = &games[2];
        assert_eq!(m.install_dir.as_deref(), Some(Path::new("/g/mine")));
        assert_eq!(m.wine.as_ref().unwrap().runner.as_deref(), Some("wine:Wine-GE-8-26"));
    }
}
