//! Lutris (Linux): installed games from `lutris --list-games --installed --json`, which prints
//! the game database without opening a window, and cover art from Lutris's own folders.
//!
//! Wine and native Linux games run without Lutris: QS Launcher reads the game's Lutris YAML
//! (`<slug>-<timestamp>.yml`: exe, arguments, prefix, Wine version, environment) and starts it
//! itself (docs/LINUX.md §5). Other runners (emulators...) still start through
//! `lutris:rungameid/<id>`.

use super::*;
use serde_json::Value;
use std::collections::HashMap;

/// The Lutris data and cache folders that hold cover art and banners (native, then Flatpak).
fn art_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/share/lutris"),
        home.join(".cache/lutris"),
        home.join(".var/app/net.lutris.Lutris/data/lutris"),
        home.join(".var/app/net.lutris.Lutris/cache/lutris"),
    ]
}

fn find_art(home: &Path, kind: &str, slug: &str) -> Option<PathBuf> {
    art_dirs(home)
        .iter()
        .flat_map(|d| ["jpg", "png"].map(|x| d.join(kind).join(format!("{slug}.{x}"))))
        .find(|p| p.exists())
}

/// "2026-12-06 21:14:03" (local time) as Unix seconds; close enough for "most recently played".
fn parse_time(s: &str) -> u64 {
    let n: Vec<i64> =
        s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect();
    let [y, mo, d, h, mi, se, ..] = n[..] else { return 0 };
    // Days from 1970-01-01 to y-mo-d (Howard Hinnant's days_from_civil).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + se).unwrap_or(0)
}

/// Lutris's game configs (native, then Flatpak; older versions kept them in ~/.config).
fn config_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/share/lutris/games"),
        home.join(".config/lutris/games"),
        home.join(".var/app/net.lutris.Lutris/data/lutris/games"),
    ]
}

/// A game's YAML: `<slug>-<timestamp>.yml`, the newest if there are several.
fn find_config(home: &Path, slug: &str) -> Option<PathBuf> {
    if slug.is_empty() {
        return None;
    }
    config_dirs(home)
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stamp = name.strip_suffix(".yml")?.strip_prefix(slug)?.strip_prefix('-')?;
            let n: u64 = stamp.parse().ok()?;
            Some((n, e.path()))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

/// The block-style YAML Lutris writes, as `section.key` → value (lists and multi-line values are
/// skipped; the launcher only needs plain values).
pub fn read_yaml(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut path: Vec<(usize, String)> = Vec::new();
    for line in text.lines() {
        let body = line.trim_start();
        if body.is_empty() || body.starts_with('#') || body.starts_with("- ") || body == "-" {
            continue;
        }
        let indent = line.len() - body.len();
        let Some((key, value)) = split_key(body) else { continue };
        while path.last().is_some_and(|(i, _)| *i >= indent) {
            path.pop();
        }
        let full = path.iter().map(|(_, k)| k.as_str()).chain([key.as_str()]).collect::<Vec<_>>().join(".");
        match value {
            None => path.push((indent, key)),
            Some(v) => {
                if !matches!(v.as_str(), "null" | "~" | "|" | ">" | "|-" | ">-") {
                    out.insert(full, v);
                }
            }
        }
    }
    out
}

/// `key: value` → (key, Some(value)); `key:` → (key, None).
fn split_key(body: &str) -> Option<(String, Option<String>)> {
    let (k, rest) = if let Some(q) = body.strip_prefix(['\'', '"']) {
        let quote = body.as_bytes()[0] as char;
        let end = q.find(quote)?;
        (q[..end].to_string(), q[end + 1..].strip_prefix(':')?)
    } else if let Some(i) = body.find(": ") {
        (body[..i].to_string(), &body[i + 1..])
    } else {
        (body.strip_suffix(':')?.to_string(), "")
    };
    let v = rest.trim();
    Some((k, (!v.is_empty()).then(|| unquote(v))))
}

fn unquote(v: &str) -> String {
    if let Some(inner) = v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        inner.replace("''", "'")
    } else if let Some(inner) = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        v.to_string()
    }
}

/// How to start a Lutris game without Lutris, from its YAML: Wine games with their prefix and
/// Wine version, native ones directly. `None` for other runners or a config without an exe.
pub fn launch_of(
    runner: &str,
    yaml: &HashMap<String, String>,
    dir: Option<&Path>,
) -> Option<(Launch, Option<WineSetup>)> {
    let get = |k: &str| yaml.get(k).filter(|v| !v.is_empty());
    let exe = PathBuf::from(get("game.exe")?);
    // Relative paths are inside the game's folder.
    let exe = match dir {
        Some(d) if exe.is_relative() => d.join(exe),
        _ => exe,
    };
    let args = get("game.args").cloned().unwrap_or_default();
    let work = get("game.working_dir").map(PathBuf::from).or_else(|| exe.parent().map(Path::to_path_buf));
    let launch = Launch::Exe { path: exe, args, dir: work };
    match runner {
        "linux" => Some((launch, None)),
        "wine" => {
            let mut env: Vec<(String, String)> = yaml
                .iter()
                .filter_map(|(k, v)| Some((k.strip_prefix("system.env.")?.to_string(), v.clone())))
                .collect();
            env.sort();
            let wine = WineSetup {
                prefix: get("game.prefix").map(PathBuf::from),
                runner: get("wine.version").map(|v| format!("wine:{v}")),
                env,
            };
            Some((launch, Some(wine)))
        }
        _ => None,
    }
}

/// Games from the JSON Lutris prints; `home` is where to look for their pictures and configs.
pub fn read_list(json: &str, home: &Path) -> Vec<Game> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|g| {
            let id = g.get("id")?.as_u64()?;
            let name = g.get("name")?.as_str()?.to_string();
            let slug = g.get("slug").and_then(Value::as_str).unwrap_or_default();
            let dir = g.get("directory").and_then(Value::as_str).filter(|d| !d.is_empty()).map(PathBuf::from);
            let runner = g.get("runner").and_then(Value::as_str).unwrap_or_default();
            let own = find_config(home, slug)
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|t| launch_of(runner, &read_yaml(&t), dir.as_deref()));
            let (launch, wine) = own.unwrap_or_else(|| (Launch::Uri(format!("lutris:rungameid/{id}")), None));
            Some(Game {
                id: format!("lutris:{id}"),
                title: name,
                source: Source::Lutris,
                install_dir: dir,
                launch,
                cover: find_art(home, "coverart", slug),
                banner: find_art(home, "banners", slug),
                hero: None,
                logo: None,
                last_played: g.get("lastplayed").and_then(Value::as_str).map_or(0, parse_time),
                installed: true,
                genres: Vec::new(),
                wine,
            })
        })
        .collect()
}

/// Installed Lutris games; empty if Lutris isn't installed.
pub fn scan() -> Vec<Game> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let args = ["--list-games", "--installed", "--json"];
    let run = |cmd: &mut std::process::Command| {
        cmd.stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
    };
    let out = run(std::process::Command::new("lutris").args(args))
        .or_else(|| run(std::process::Command::new("flatpak").args(["run", "net.lutris.Lutris"]).args(args)));
    // Lutris may log lines before the JSON.
    let text = out.map(|o| String::from_utf8_lossy(&o).into_owned()).unwrap_or_default();
    let json = text.find('[').map_or("", |i| &text[i..]);
    read_list(json, &home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lutris_list_becomes_games() {
        let json = r#"[{"id": 7, "slug": "witcher-3", "name": "The Witcher 3", "runner": "wine",
            "platform": "Windows", "year": 2015, "directory": "/games/witcher3", "playtime": "2 hours",
            "lastplayed": "2026-12-06 21:14:03"},
            {"id": 9, "slug": "x", "name": "No Dir", "directory": "", "lastplayed": ""}]"#;
        let games = read_list(json, Path::new("/nonexistent"));
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].id, "lutris:7");
        assert_eq!(games[0].launch, Launch::Uri("lutris:rungameid/7".into()));
        assert_eq!(games[0].install_dir, Some(PathBuf::from("/games/witcher3")));
        assert_eq!(games[0].last_played, 1_796_591_643);
        assert_eq!(games[1].install_dir, None);
        assert_eq!(games[1].last_played, 0);
        assert!(read_list("not json", Path::new("/")).is_empty());
    }

    const WITCHER: &str = "game:\n  args: -skipIntro\n  exe: drive_c/GOG Games/The Witcher 3/bin/x64/witcher3.exe\n  \
        prefix: /home/u/Games/witcher3\n  working_dir: null\ngame_slug: witcher-3\nname: The Witcher 3\n\
        requires: null\nscript:\n  files:\n  - setup: x.exe\nsystem:\n  env:\n    DXVK_HUD: fps\n    \
        'WINE LARGE': \"it's \\\"big\\\"\"\n  disable_compositor: true\nwine:\n  dxvk: true\n  \
        version: lutris-GE-Proton8-26-x86_64\n";

    #[test]
    fn lutris_yaml_runs_without_lutris() {
        let y = read_yaml(WITCHER);
        assert_eq!(y["game.args"], "-skipIntro");
        assert_eq!(y["wine.version"], "lutris-GE-Proton8-26-x86_64");
        assert_eq!(y["system.env.WINE LARGE"], "it's \"big\"");
        assert!(!y.contains_key("game.working_dir"));
        let dir = Path::new("/home/u/Games/witcher3");
        let (launch, wine) = launch_of("wine", &y, Some(dir)).unwrap();
        let exe = dir.join("drive_c/GOG Games/The Witcher 3/bin/x64/witcher3.exe");
        assert_eq!(
            launch,
            Launch::Exe { path: exe.clone(), args: "-skipIntro".into(), dir: exe.parent().map(Path::to_path_buf) }
        );
        let wine = wine.unwrap();
        assert_eq!(wine.prefix.as_deref(), Some(dir));
        assert_eq!(wine.runner.as_deref(), Some("wine:lutris-GE-Proton8-26-x86_64"));
        assert_eq!(wine.env[0], ("DXVK_HUD".to_string(), "fps".to_string()));
        assert!(launch_of("dosbox", &y, Some(dir)).is_none());
        assert!(launch_of("wine", &read_yaml("game:\n  prefix: /p\n"), None).is_none());
    }

    #[test]
    fn finds_the_newest_config_by_slug() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join(".local/share/lutris/games");
        std::fs::create_dir_all(&d).unwrap();
        for f in ["witcher-3-1700000000.yml", "witcher-3-1800000000.yml", "witcher-3-extra-1900000000.yml"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        assert_eq!(find_config(t.path(), "witcher-3"), Some(d.join("witcher-3-1800000000.yml")));
        assert_eq!(find_config(t.path(), ""), None);
    }
}
