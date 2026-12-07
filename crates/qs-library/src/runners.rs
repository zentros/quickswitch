//! Proton and Wine builds for running Windows games on Linux (docs/LINUX.md §5): the ones Steam
//! installed, custom Proton builds (GE-Proton...), Lutris's Wine runners, the system Wine, and the
//! ones QS Launcher downloaded. Plain folder scans, so they work (and are tested) anywhere.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A Proton build: a folder with the `proton` script.
    Proton,
    /// A Wine build: the `wine` binary.
    Wine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    /// Saved per game: `proton:<folder>`, `wine:<folder>` or `wine:system`.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Proton: its folder. Wine: the `wine` binary.
    pub path: PathBuf,
    /// Where it came from: Steam, Custom, Lutris, System or Downloaded.
    pub from: &'static str,
}

/// Where to look.
#[derive(Debug, Clone)]
pub struct Roots {
    /// Steam library folders (each has `steamapps/common/Proton*`).
    pub steam_libraries: Vec<PathBuf>,
    /// `compatibilitytools.d` folders.
    pub compat_tools: Vec<PathBuf>,
    pub lutris_wine: PathBuf,
    /// Heroic's `tools` folders (with `proton/` and `wine/` in them).
    pub heroic_tools: Vec<PathBuf>,
    pub system_wine: Vec<PathBuf>,
    /// The launcher's own downloads.
    pub own: PathBuf,
}

impl Roots {
    /// The usual places under a home folder.
    pub fn for_home(home: &Path) -> Self {
        let steams: Vec<PathBuf> =
            crate::steam::linux_dirs(home).into_iter().filter(|d| d.join("steamapps").is_dir()).collect();
        let mut steam_libraries = Vec::new();
        for s in &steams {
            for l in crate::steam::library_dirs(s) {
                if !steam_libraries.iter().any(|x: &PathBuf| same_dir(x, &l)) {
                    steam_libraries.push(l);
                }
            }
        }
        let mut compat_tools: Vec<PathBuf> = Vec::new();
        for d in crate::steam::linux_dirs(home) {
            let c = d.join("compatibilitytools.d");
            if c.is_dir() && !compat_tools.iter().any(|x| same_dir(x, &c)) {
                compat_tools.push(c);
            }
        }
        Self {
            steam_libraries,
            compat_tools,
            lutris_wine: home.join(".local/share/lutris/runners/wine"),
            heroic_tools: crate::heroic::config_dirs(home).into_iter().map(|d| d.join("tools")).collect(),
            system_wine: vec![PathBuf::from("/usr/bin/wine"), PathBuf::from("/usr/local/bin/wine")],
            own: own_dir(home),
        }
    }
}

/// Marks a runner QS Launcher downloaded (in Steam's `compatibilitytools.d`, where Steam can use
/// it too).
pub const DOWNLOADED: &str = ".qs-downloaded";

/// The name Steam knows a Proton build by, if Steam can use it: builds in a
/// `compatibilitytools.d`, named in their `compatibilitytool.vdf` (else by their folder).
/// Steam's own Proton builds are picked in Steam.
pub fn steam_tool_name(r: &Runner) -> Option<String> {
    if r.kind != Kind::Proton || r.path.parent()?.file_name()? != "compatibilitytools.d" {
        return None;
    }
    let text = std::fs::read_to_string(r.path.join("compatibilitytool.vdf")).unwrap_or_default();
    crate::vdf::keys_in(&text, &["compatibilitytools", "compat_tools"])
        .into_iter()
        .next()
        .or_else(|| Some(file_name(&r.path)))
}

/// `~/.local/share/qs-launcher/runners`: runners the launcher downloads.
pub fn own_dir(home: &Path) -> PathBuf {
    home.join(".local/share/qs-launcher/runners")
}

/// A game's own Wine prefix: `~/.local/share/qs-launcher/prefixes/<game>`. A game added by hand
/// (`manual:<n>:<title>`) goes by its title, since its number changes when a game above it in
/// `library.toml` is removed.
pub fn prefix_dir(home: &Path, game_id: &str) -> PathBuf {
    let key = match game_id.strip_prefix("manual:").and_then(|r| r.split_once(':')) {
        Some((_, title)) => format!("manual:{title}"),
        None => game_id.to_string(),
    };
    let name: String =
        key.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    home.join(".local/share/qs-launcher/prefixes").join(name)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Every runner found: Proton first (custom and downloaded builds, then Steam's), newest first.
pub fn find(roots: &Roots) -> Vec<Runner> {
    let mut out: Vec<Runner> = Vec::new();
    let mut add = |r: Runner| {
        // The same build reached twice (a link, or two Steam folders): keep the first.
        if !out.iter().any(|x| x.id == r.id || same_dir(&x.path, &r.path)) {
            out.push(r);
        }
    };
    for (dir, from) in roots
        .compat_tools
        .iter()
        .map(|d| (d.clone(), "Custom"))
        .chain([(roots.own.clone(), "Downloaded")])
        .chain(roots.heroic_tools.iter().map(|t| (t.join("proton"), "Heroic")))
        .chain(roots.steam_libraries.iter().map(|l| (l.join("steamapps/common"), "Steam")))
    {
        for d in subdirs(&dir) {
            let name = file_name(&d);
            // Builds QS Launcher downloaded into Steam's folder are marked.
            let from = if d.join(DOWNLOADED).exists() { "Downloaded" } else { from };
            if d.join("proton").is_file() && (from != "Steam" || name.starts_with("Proton")) {
                add(Runner { id: format!("proton:{name}"), name, kind: Kind::Proton, path: d, from });
            }
        }
    }
    let wine_dirs = [(roots.own.clone(), "Downloaded"), (roots.lutris_wine.clone(), "Lutris")]
        .into_iter()
        .chain(roots.heroic_tools.iter().map(|t| (t.join("wine"), "Heroic")));
    for (dir, from) in wine_dirs {
        for d in subdirs(&dir) {
            let wine = d.join("bin/wine");
            if wine.is_file() {
                let name = file_name(&d);
                add(Runner { id: format!("wine:{name}"), name, kind: Kind::Wine, path: wine, from });
            }
        }
    }
    if let Some(w) = roots.system_wine.iter().find(|w| w.is_file()) {
        add(Runner {
            id: "wine:system".into(),
            name: "System Wine".into(),
            kind: Kind::Wine,
            path: w.clone(),
            from: "System",
        });
    }
    out.sort_by(|a, b| {
        (a.kind == Kind::Wine)
            .cmp(&(b.kind == Kind::Wine))
            .then_with(|| (a.from == "Steam").cmp(&(b.from == "Steam")))
            .then_with(|| (a.id == "wine:system").cmp(&(b.id == "wine:system")))
            .then_with(|| natural_cmp(&b.name, &a.name))
    });
    out
}

/// The runner to use when a game has none chosen: the newest GE-Proton, else the newest
/// Proton (not Experimental), else whatever there is.
pub fn recommended(runners: &[Runner]) -> Option<&Runner> {
    runners
        .iter()
        .find(|r| r.kind == Kind::Proton && r.name.starts_with("GE-Proton"))
        .or_else(|| runners.iter().find(|r| r.kind == Kind::Proton && !r.name.contains("Experimental")))
        .or_else(|| runners.first())
}

fn subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Compares names with numbers in them by value: `GE-Proton10-4` after `GE-Proton9-27`.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let va = std::str::from_utf8(&a[..na]).unwrap_or("0").trim_start_matches('0');
                let vb = std::str::from_utf8(&b[..nb]).unwrap_or("0").trim_start_matches('0');
                let o = va.len().cmp(&vb.len()).then_with(|| va.cmp(vb));
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (&a[na..], &b[nb..]);
            }
            (Some(x), Some(y)) => {
                let o = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
    }

    #[test]
    fn finds_runners_newest_first() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let steam = home.join(".local/share/Steam");
        touch(&steam.join("steamapps/libraryfolders.vdf"));
        touch(&steam.join("steamapps/common/Proton 9.0 (Beta)/proton"));
        touch(&steam.join("steamapps/common/Proton - Experimental/proton"));
        touch(&steam.join("steamapps/common/SomeGame/game.exe"));
        touch(&steam.join("compatibilitytools.d/GE-Proton9-27/proton"));
        touch(&steam.join("compatibilitytools.d/GE-Proton10-4/proton"));
        touch(&home.join(".local/share/lutris/runners/wine/wine-ge-8-26-x86_64/bin/wine"));
        touch(&own_dir(home).join("GE-Proton10-1/proton"));
        touch(&home.join(".config/heroic/tools/wine/Wine-GE-8-26/bin/wine"));
        touch(&home.join(".config/heroic/tools/proton/GE-Proton10-4/proton"));
        let mut roots = Roots::for_home(home);
        roots.system_wine = vec![home.join("usr/bin/wine")];
        touch(&roots.system_wine[0]);
        let ids: Vec<String> = find(&roots).into_iter().map(|r| r.id).collect();
        assert_eq!(
            ids,
            [
                "proton:GE-Proton10-4",
                "proton:GE-Proton10-1",
                "proton:GE-Proton9-27",
                "proton:Proton 9.0 (Beta)",
                "proton:Proton - Experimental",
                "wine:wine-ge-8-26-x86_64",
                "wine:Wine-GE-8-26",
                "wine:system",
            ]
        );
        let all = find(&roots);
        assert_eq!(recommended(&all).unwrap().id, "proton:GE-Proton10-4");
        assert_eq!(all.iter().find(|r| r.id == "proton:GE-Proton10-1").unwrap().from, "Downloaded");
        // Steam can use the builds in its compatibilitytools.d, by their own name.
        let tools = steam.join("compatibilitytools.d");
        fs::write(
            tools.join("GE-Proton10-4/compatibilitytool.vdf"),
            "\"compatibilitytools\" { \"compat_tools\" { \"GE-Proton10-4-Custom\" { \"install_path\" \".\" } } }",
        )
        .unwrap();
        touch(&tools.join("GE-Proton9-27").join(DOWNLOADED));
        let all = find(&roots);
        let by = |id: &str| all.iter().find(|r| r.id == id).unwrap();
        assert_eq!(steam_tool_name(by("proton:GE-Proton10-4")).as_deref(), Some("GE-Proton10-4-Custom"));
        assert_eq!(steam_tool_name(by("proton:GE-Proton9-27")).as_deref(), Some("GE-Proton9-27"));
        assert_eq!(by("proton:GE-Proton9-27").from, "Downloaded");
        assert_eq!(steam_tool_name(by("proton:Proton 9.0 (Beta)")), None);
        assert_eq!(steam_tool_name(by("proton:GE-Proton10-1")), None);
        assert_eq!(steam_tool_name(by("wine:system")), None);
    }

    #[test]
    fn numbers_compare_by_value() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("GE-Proton10-4", "GE-Proton9-27"), Greater);
        assert_eq!(natural_cmp("GE-Proton10-4", "GE-Proton10-10"), Less);
        assert_eq!(natural_cmp("a", "A"), Equal);
        assert_eq!(
            prefix_dir(Path::new("/h"), "manual:0:My Game"),
            Path::new("/h/.local/share/qs-launcher/prefixes/manual_My_Game")
        );
        assert_eq!(prefix_dir(Path::new("/h"), "gog:12"), Path::new("/h/.local/share/qs-launcher/prefixes/gog_12"));
    }
}
