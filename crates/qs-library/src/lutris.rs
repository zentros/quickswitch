//! Lutris (Linux): installed games from `lutris --list-games --installed --json`, which prints
//! the game database without opening a window, and cover art from Lutris's own folders.
//!
//! Games start through `lutris:rungameid/<id>` for now; QS Launcher runs them itself, without
//! Lutris, in a later phase (docs/LINUX.md §5).

use super::*;
use serde_json::Value;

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

/// Games from the JSON Lutris prints; `home` is where to look for their pictures.
pub fn read_list(json: &str, home: &Path) -> Vec<Game> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|g| {
            let id = g.get("id")?.as_u64()?;
            let name = g.get("name")?.as_str()?.to_string();
            let slug = g.get("slug").and_then(Value::as_str).unwrap_or_default();
            let dir = g.get("directory").and_then(Value::as_str).filter(|d| !d.is_empty()).map(PathBuf::from);
            Some(Game {
                id: format!("lutris:{id}"),
                title: name,
                source: Source::Lutris,
                install_dir: dir,
                launch: Launch::Uri(format!("lutris:rungameid/{id}")),
                cover: find_art(home, "coverart", slug),
                banner: find_art(home, "banners", slug),
                hero: None,
                logo: None,
                last_played: g.get("lastplayed").and_then(Value::as_str).map_or(0, parse_time),
                installed: true,
                genres: Vec::new(),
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
}
