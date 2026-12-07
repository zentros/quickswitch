//! Linux: Windows games run with Proton or Wine, picked per game (docs/LINUX.md §5). Proton goes
//! through umu-run when it is installed (the Steam Linux Runtime and protonfixes without the Steam
//! client), otherwise through Proton's own script; Wine runs directly. Each game gets its own
//! prefix. Building the command is plain code, tested on every system.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use qs_library::runners::{self, Kind, Runner};
use qs_store::Compat;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Helpers found on this PC.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    pub umu: Option<PathBuf>,
    pub gamemoderun: Option<PathBuf>,
    /// Steam's folder (Proton's script wants one even without the client running).
    pub steam: Option<PathBuf>,
}

impl Tools {
    /// Looks next to the launcher (a bundled umu-run), then on PATH.
    pub fn find() -> Self {
        let mut dirs: Vec<PathBuf> =
            std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).into_iter().collect();
        if let Some(p) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&p));
        }
        let find = |name: &str| dirs.iter().map(|d| d.join(name)).find(|p| p.is_file());
        Self { umu: find("umu-run"), gamemoderun: find("gamemoderun"), steam: qs_library::steam::steam_dir() }
    }
}

/// Whether a file is a Windows program, which runs through a runner on Linux.
pub fn is_windows_exe(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

/// The runner chosen for the game in QS Launcher, else its store's (Lutris, Heroic), else the
/// default one from Settings, else the newest GE-Proton.
pub fn pick<'a>(all: &'a [Runner], c: &Compat, store: Option<&str>, default: Option<&str>) -> Option<&'a Runner> {
    let by_id = |id: &str| all.iter().find(|r| r.id == id);
    c.runner
        .as_deref()
        .and_then(by_id)
        .or_else(|| store.and_then(by_id))
        .or_else(|| default.and_then(by_id))
        .or_else(|| runners::recommended(all))
}

/// What to run: the program and its arguments (the game's own launch arguments go after), and
/// the environment to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub argv: Vec<OsString>,
    pub env: Vec<(String, OsString)>,
}

pub fn plan(runner: &Runner, exe: &Path, prefix: &Path, steam_app: Option<&str>, c: &Compat, t: &Tools) -> Plan {
    let mut argv: Vec<OsString> = Vec::new();
    let mut env: Vec<(String, OsString)> = vec![("WINEPREFIX".into(), prefix.into())];
    if c.gamemode
        && let Some(g) = &t.gamemoderun
    {
        argv.push(g.into());
    }
    if c.fsr {
        set(&mut env, "WINE_FULLSCREEN_FSR", "1");
    }
    if c.mangohud {
        set(&mut env, "MANGOHUD", "1");
    }
    match runner.kind {
        Kind::Proton => {
            if !c.dxvk {
                set(&mut env, "PROTON_USE_WINED3D", "1");
            }
            if !c.sync {
                set(&mut env, "PROTON_NO_ESYNC", "1");
                set(&mut env, "PROTON_NO_FSYNC", "1");
            }
            match &t.umu {
                Some(umu) => {
                    set(&mut env, "GAMEID", steam_app.map_or("umu-0".into(), |a| format!("umu-{a}")));
                    set(&mut env, "PROTONPATH", &runner.path);
                    argv.push(umu.into());
                }
                None => {
                    // Proton keeps the prefix in `<data>/pfx`; `prepare` links that to the
                    // prefix itself, so both ways share one prefix.
                    set(&mut env, "STEAM_COMPAT_DATA_PATH", prefix);
                    let client = t.steam.clone().unwrap_or_else(|| prefix.to_path_buf());
                    set(&mut env, "STEAM_COMPAT_CLIENT_INSTALL_PATH", &client);
                    let id = steam_app.unwrap_or("0");
                    set(&mut env, "SteamAppId", id);
                    set(&mut env, "SteamGameId", id);
                    argv.push(runner.path.join("proton").into());
                    argv.push("run".into());
                }
            }
        }
        Kind::Wine => {
            if c.sync {
                set(&mut env, "WINEESYNC", "1");
                set(&mut env, "WINEFSYNC", "1");
            }
            argv.push(runner.path.clone().into());
        }
    }
    argv.push(exe.into());
    Plan { argv, env }
}

fn set(env: &mut Vec<(String, OsString)>, k: &str, v: impl AsRef<std::ffi::OsStr>) {
    env.push((k.into(), v.as_ref().to_owned()));
}

/// Starts a Windows game with its runner, in its own prefix.
#[cfg(target_os = "linux")]
pub fn start(game: &qs_library::Game, exe: &Path, args: &str, dir: Option<&Path>) -> Result<(), String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME isn't set")?);
    let c = qs_store::GamePrefs::load().get(&game.id).compat;
    let all = runners::find(&runners::Roots::for_home(&home));
    let default = qs_store::Settings::load().default_runner;
    let store = game.wine.as_ref().and_then(|w| w.runner.as_deref());
    let r = pick(&all, &c, store, default.as_deref()).ok_or("no Proton or Wine found: download one in Settings")?;
    // The store's prefix (Lutris, Heroic), so saves and settings stay where they were.
    let prefix =
        game.wine.as_ref().and_then(|w| w.prefix.clone()).unwrap_or_else(|| runners::prefix_dir(&home, &game.id));
    prepare(&prefix, r.kind == Kind::Proton).map_err(|e| format!("couldn't make its Wine prefix: {e}"))?;
    let steam_app = game.id.strip_prefix("steam:");
    let mut p = plan(r, exe, &prefix, steam_app, &c, &Tools::find());
    // The store's own variables first, so the switches chosen here win.
    if let Some(w) = &game.wine {
        let store_env = w.env.iter().map(|(k, v)| (k.clone(), std::ffi::OsString::from(v)));
        p.env = store_env.chain(p.env).collect();
    }
    eprintln!("QS Launcher: {} with {}", game.title, r.name);
    crate::os::shell::start_command(&p.argv, args, &p.env, dir).map_err(|e| e.to_string())
}

/// Steam games: the Proton build chosen in QS Launcher goes into Steam's own settings
/// (`CompatToolMapping`), so Steam runs the game with it. Steam rewrites that file while it runs,
/// so Steam is closed first (the game's launch starts it again). Nothing changes when no runner
/// is chosen here, or Steam already has it.
#[cfg(target_os = "linux")]
pub fn apply_to_steam(game: &qs_library::Game, say: impl Fn(String)) -> Result<(), String> {
    use qs_library::steam;
    let Some(app) = game.id.strip_prefix("steam:") else { return Ok(()) };
    let Some(id) = qs_store::GamePrefs::load().get(&game.id).compat.runner else { return Ok(()) };
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME isn't set")?);
    let all = runners::find(&runners::Roots::for_home(&home));
    let r = all.iter().find(|r| r.id == id).ok_or("its Proton build isn't installed any more")?;
    let tool = runners::steam_tool_name(r).ok_or_else(|| format!("Steam can't use {}", r.name))?;
    let cfg = steam::steam_dir().ok_or("Steam isn't installed")?.join("config/config.vdf");
    let read = || std::fs::read_to_string(&cfg).unwrap_or_default();
    if steam::compat_tool_of(&read(), app).as_deref() == Some(tool.as_str()) {
        return Ok(());
    }
    if steam_running() {
        say(format!("Closing Steam to run {} with {}", game.title, r.name));
        crate::os::shell::open_uri("steam://exit")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        while steam_running() {
            if std::time::Instant::now() > deadline {
                return Err("Steam didn't close".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    // Read again: Steam saves the file as it exits.
    let text = read();
    let backup = cfg.with_extension("vdf.qs-backup");
    if !text.is_empty() && !backup.exists() {
        std::fs::write(&backup, &text).map_err(|e| e.to_string())?;
    }
    std::fs::write(&cfg, steam::with_compat_tool(&text, app, &tool)).map_err(|e| e.to_string())
}

/// Whether the Steam client is running (a process named `steam`).
#[cfg(target_os = "linux")]
fn steam_running() -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten().any(|e| std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "steam"))
}

/// Makes the prefix folder; for Proton, with `pfx` pointing at itself (Proton keeps the Wine
/// prefix in `pfx`; a prefix that already has one is left alone).
#[cfg(target_os = "linux")]
fn prepare(prefix: &Path, proton: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(prefix)?;
    let pfx = prefix.join("pfx");
    if proton && std::fs::symlink_metadata(&pfx).is_err() {
        std::os::unix::fs::symlink(".", &pfx)?;
    }
    Ok(())
}

// ---- Downloads (Settings, Compatibility tools) ----

/// A runner build the launcher can download: GitHub repository, archive type, and a line about it.
pub const DOWNLOADS: [(&str, &str, &str, &str); 2] = [
    ("GE-Proton", "GloriousEggroll/proton-ge-custom", ".tar.gz", "Newest release, for most games"),
    ("Wine-GE", "GloriousEggroll/wine-ge-custom", ".tar.xz", "Plain Wine for Lutris-style games (no longer updated)"),
];

/// One release's archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub file: String,
    pub url: String,
    pub size: u64,
    /// Its `.sha512sum`, when the release has one.
    pub sum_url: Option<String>,
}

/// Reads GitHub's "latest release" JSON: the asset ending in `ext`, and its checksum file.
pub fn parse_release(json: &str, ext: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let assets = v["assets"].as_array()?;
    let name = |a: &serde_json::Value| a["name"].as_str().unwrap_or_default().to_string();
    let a = assets.iter().find(|a| name(a).ends_with(ext))?;
    let file = name(a);
    let sum_name = format!("{}.sha512sum", file.strip_suffix(ext).unwrap_or(&file));
    Some(Release {
        tag: v["tag_name"].as_str()?.to_string(),
        url: a["browser_download_url"].as_str()?.to_string(),
        size: a["size"].as_u64().unwrap_or(0),
        sum_url: assets
            .iter()
            .find(|a| name(a) == sum_name)
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from),
        file,
    })
}

/// The newest release of `repo` (through curl, which every distribution has).
#[cfg(target_os = "linux")]
pub fn latest(repo: &str, ext: &str) -> Result<Release, String> {
    let out = std::process::Command::new("curl")
        .args(["-fsSL", "-H", "Accept: application/vnd.github+json"])
        .arg(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .output()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    if !out.status.success() {
        return Err("couldn't reach GitHub".into());
    }
    parse_release(&String::from_utf8_lossy(&out.stdout), ext).ok_or_else(|| "no download in the newest release".into())
}

/// Downloads a release into `dest` (reporting bytes so far), checks it against its sha512 sum,
/// and unpacks it there.
#[cfg(target_os = "linux")]
pub fn install(rel: &Release, dest: &Path, progress: impl Fn(u64)) -> Result<(), String> {
    use std::process::Command;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let part = dest.join(format!(".{}.part", rel.file));
    let mut child = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&part)
        .arg(&rel.url)
        .spawn()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    let ok = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st.success();
        }
        progress(std::fs::metadata(&part).map_or(0, |m| m.len()));
        std::thread::sleep(std::time::Duration::from_millis(300));
    };
    let result = (|| {
        if !ok {
            return Err("the download failed".to_string());
        }
        if let Some(sum) = &rel.sum_url {
            let want = Command::new("curl").args(["-fsSL", sum]).output().map_err(|e| e.to_string())?;
            let got = Command::new("sha512sum").arg(&part).output().map_err(|e| e.to_string())?;
            let first = |o: &[u8]| String::from_utf8_lossy(o).split_whitespace().next().unwrap_or_default().to_string();
            if first(&want.stdout).is_empty() || first(&want.stdout) != first(&got.stdout) {
                return Err("the download is damaged (checksum)".into());
            }
        }
        let st = Command::new("tar").arg("-xf").arg(&part).arg("-C").arg(dest).status().map_err(|e| e.to_string())?;
        if !st.success() {
            return Err("couldn't unpack it".into());
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&part);
    result
}

/// The folder of a downloaded runner (Proton: the runner's folder; Wine: two up from `bin/wine`).
pub fn runner_dir(r: &Runner) -> PathBuf {
    match r.kind {
        Kind::Proton => r.path.clone(),
        Kind::Wine => r.path.parent().and_then(Path::parent).map_or_else(|| r.path.clone(), Path::to_path_buf),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner(kind: Kind) -> Runner {
        Runner { id: "x".into(), name: "x".into(), kind, path: "/r".into(), from: "Custom" }
    }

    fn has(p: &Plan, k: &str, v: &str) -> bool {
        p.env.iter().any(|(a, b)| a == k && b == v)
    }

    #[test]
    fn proton_through_umu() {
        let t = Tools { umu: Some("/u/umu-run".into()), gamemoderun: Some("/u/gamemoderun".into()), steam: None };
        let c = Compat { dxvk: false, sync: false, fsr: true, mangohud: true, gamemode: true, ..Compat::default() };
        let p = plan(&runner(Kind::Proton), Path::new("/g/game.exe"), Path::new("/pfx"), Some("730"), &c, &t);
        assert_eq!(p.argv, ["/u/gamemoderun", "/u/umu-run", "/g/game.exe"].map(OsString::from));
        for (k, v) in [
            ("WINEPREFIX", "/pfx"),
            ("GAMEID", "umu-730"),
            ("PROTONPATH", "/r"),
            ("PROTON_USE_WINED3D", "1"),
            ("PROTON_NO_FSYNC", "1"),
            ("WINE_FULLSCREEN_FSR", "1"),
            ("MANGOHUD", "1"),
        ] {
            assert!(has(&p, k, v), "{k}={v}");
        }
    }

    #[test]
    fn proton_script_and_wine() {
        let t = Tools::default();
        let c = Compat::default();
        let p = plan(&runner(Kind::Proton), Path::new("/g/game.exe"), Path::new("/pfx"), None, &c, &t);
        let script = Path::new("/r").join("proton");
        assert_eq!(p.argv, [script.as_os_str(), "run".as_ref(), "/g/game.exe".as_ref()]);
        assert!(has(&p, "STEAM_COMPAT_DATA_PATH", "/pfx") && has(&p, "SteamAppId", "0"));
        assert!(!has(&p, "PROTON_USE_WINED3D", "1"));
        let w = plan(&runner(Kind::Wine), Path::new("/g/game.exe"), Path::new("/pfx"), None, &c, &t);
        assert_eq!(w.argv, ["/r", "/g/game.exe"].map(OsString::from));
        assert!(has(&w, "WINEESYNC", "1") && has(&w, "WINEPREFIX", "/pfx"));
    }

    #[test]
    fn picks_the_chosen_runner_then_the_default() {
        let mk = |id: &str| Runner { id: id.into(), ..runner(Kind::Proton) };
        let all = [mk("proton:A"), mk("proton:GE-Proton10-4"), mk("wine:system")];
        let mut c = Compat::default();
        assert_eq!(pick(&all, &c, None, Some("wine:system")).unwrap().id, "wine:system");
        assert_eq!(pick(&all, &c, Some("proton:A"), Some("wine:system")).unwrap().id, "proton:A");
        c.runner = Some("proton:A".into());
        assert_eq!(pick(&all, &c, Some("wine:system"), Some("wine:system")).unwrap().id, "proton:A");
        c.runner = Some("gone".into());
        assert_eq!(pick(&all, &c, None, None).unwrap().id, "proton:A");
        assert!(is_windows_exe(Path::new("/g/Game.EXE")) && !is_windows_exe(Path::new("/g/game.sh")));
    }

    #[test]
    fn reads_the_newest_release() {
        let json = r#"{"tag_name":"GE-Proton10-4","assets":[
            {"name":"GE-Proton10-4.sha512sum","size":151,"browser_download_url":"https://x/GE-Proton10-4.sha512sum"},
            {"name":"GE-Proton10-4.tar.gz","size":492000000,"browser_download_url":"https://x/GE-Proton10-4.tar.gz"}]}"#;
        let r = parse_release(json, ".tar.gz").unwrap();
        assert_eq!(r.tag, "GE-Proton10-4");
        assert_eq!(r.file, "GE-Proton10-4.tar.gz");
        assert_eq!(r.size, 492_000_000);
        assert_eq!(r.sum_url.as_deref(), Some("https://x/GE-Proton10-4.sha512sum"));
        assert!(parse_release(json, ".tar.xz").is_none());
        let wine = Runner { kind: Kind::Wine, path: "/o/wine-ge/bin/wine".into(), ..runner(Kind::Wine) };
        assert_eq!(runner_dir(&wine), Path::new("/o/wine-ge"));
    }
}
