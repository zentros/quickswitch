//! Heroic Games Launcher (Linux): installed Epic (Legendary), GOG, Amazon (Nile) and side-loaded
//! games, from Heroic's config folder (native or Flatpak).
//!
//! Games start through `heroic://launch?appName=..&runner=..` for now; QS Launcher runs them
//! itself in a later phase (docs/LINUX.md §5).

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
            games.push(game("gog", app, title, str_of(g, &["install_path"])));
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
            games.push(game("sideload", app, title, str_of(g, &["folder_name"])));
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
}
