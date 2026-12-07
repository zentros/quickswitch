//! The gamescope session end to end (docs/LINUX.md §3, phase 4): QS Launcher runs inside a real
//! gamescope with two games in its library, a virtual Xbox controller drives it, and gamescope's
//! own `GAMESCOPE_FOCUSED_WINDOW` says what is on screen at every step: Home, a game, the Guide
//! panel (with the game frozen), back into the game, a second game, switching between them, and
//! closing one.
//!
//! Runs when `QS_GAMESCOPE_LAUNCHER` names the launcher, `QS_GAMESCOPE_GAME` an X11 program to use
//! as both games, and `DISPLAY` is gamescope's Xwayland (CI starts gamescope headless in a
//! container); skipped otherwise. With `QS_GAMESCOPE_WINE_GAME` (a Windows `.exe`, see
//! `wine-test.c`) a third game runs with Wine (docs/LINUX.md §5): its own prefix and scope, its
//! window found through the Windows program Wine runs, frozen under the Guide panel.
#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Gs {
    c: RustConnection,
    root: u32,
    focused: u32,
    focusable: u32,
}

impl Gs {
    fn connect() -> Gs {
        let (c, screen) = x11rb::connect(None).expect("connect to gamescope's Xwayland");
        let root = c.setup().roots[screen].root;
        let atom = |n: &str| c.intern_atom(true, n.as_bytes()).unwrap().reply().unwrap().atom;
        let (focused, focusable) = (atom("GAMESCOPE_FOCUSED_WINDOW"), atom("GAMESCOPE_FOCUSABLE_WINDOWS"));
        assert!(focusable != 0, "DISPLAY isn't gamescope's");
        Gs { c, root, focused, focusable }
    }

    fn card32(&self, prop: u32) -> Vec<u32> {
        let r = self.c.get_property(false, self.root, prop, AtomEnum::ANY, 0, 1 << 16).unwrap().reply().unwrap();
        r.value32().map(Iterator::collect).unwrap_or_default()
    }

    /// The process whose window gamescope shows.
    fn shown_pid(&self) -> Option<u32> {
        let w = *self.card32(self.focused).first()?;
        self.card32(self.focusable).chunks_exact(3).find(|t| t[0] == w).map(|t| t[2])
    }
}

/// The launcher's state folder, for its activity log.
static STATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// What gamescope and the launcher were doing, when a step times out.
fn dump() {
    let gs = Gs::connect();
    let atom = |n: &str| gs.c.intern_atom(true, n.as_bytes()).unwrap().reply().unwrap().atom;
    eprintln!("shown window: {:x?}", gs.card32(gs.focused));
    for name in ["GAMESCOPECTRL_BASELAYER_WINDOW", "GAMESCOPECTRL_BASELAYER_APPID", "GAMESCOPE_FOCUSED_APP"] {
        eprintln!("{name}: {:x?}", gs.card32(atom(name)));
    }
    let steam_game = atom("STEAM_GAME");
    for t in gs.card32(gs.focusable).chunks_exact(3) {
        let tag = gs.c.get_property(false, t[0], steam_game, AtomEnum::ANY, 0, 1).unwrap().reply().unwrap();
        let tag: Vec<u32> = tag.value32().map(Iterator::collect).unwrap_or_default();
        let cmd = std::fs::read(format!("/proc/{}/cmdline", t[2])).unwrap_or_default();
        eprintln!(
            "window {:x} app {:x} pid {} tag {:x?} exe {:?} (as seen: {:?}) cmdline {:?}",
            t[0],
            t[1],
            t[2],
            tag,
            exe(t[2]),
            qs_platform_linux::desktop::exe_path(t[2]),
            String::from_utf8_lossy(&cmd).replace('\0', " ")
        );
    }
    // Every top-level X window, and the games' processes.
    let tree = gs.c.query_tree(gs.root).unwrap().reply().unwrap();
    for w in tree.children {
        let a = gs.c.get_window_attributes(w).unwrap().reply().unwrap();
        let g = gs.c.get_geometry(w).unwrap().reply().unwrap();
        let class = gs.c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).unwrap().reply().unwrap();
        if a.map_state != x11rb::protocol::xproto::MapState::UNMAPPED {
            eprintln!(
                "x window {w:x} {:?} {}x{} override {} class {:?}",
                a.map_state,
                g.width,
                g.height,
                a.override_redirect,
                String::from_utf8_lossy(&class.value)
            );
        }
    }
    for p in std::fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        if let Some(e) = exe(pid).filter(|e| e.to_string_lossy().contains("qs-gamescope")) {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            eprintln!("game process {pid} {e:?} frozen {} stat {}", frozen(pid), &stat[..stat.len().min(60)]);
        }
    }
    // A picture of what gamescope shows, for the CI artifact (PPM: no image library needed).
    if let (Some(out), Some(&w)) = (std::env::var_os("QS_GAMESCOPE_SHOTS"), gs.card32(gs.focused).first()) {
        let g = gs.c.get_geometry(w).unwrap().reply().unwrap();
        let img =
            gs.c.get_image(x11rb::protocol::xproto::ImageFormat::Z_PIXMAP, w, 0, 0, g.width, g.height, !0)
                .unwrap()
                .reply();
        if let Ok(img) = img {
            let mut ppm = format!("P6 {} {} 255\n", g.width, g.height).into_bytes();
            for px in img.data.chunks_exact(4) {
                ppm.extend_from_slice(&[px[2], px[1], px[0]]);
            }
            let path = Path::new(&out).join(format!("shown-{w:x}.ppm"));
            let _ = std::fs::create_dir_all(&out);
            let _ = std::fs::write(&path, ppm);
            eprintln!("saved {}", path.display());
        }
    }
    if let Some(dir) = STATE.get() {
        for f in ["activity.log", "crash.log"] {
            if let Ok(log) = std::fs::read_to_string(dir.join(f)) {
                eprintln!("--- {f}\n{log}");
            }
        }
    }
}

fn wait_until<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let t0 = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        if t0.elapsed() >= Duration::from_secs(secs) {
            dump();
            panic!("timed out waiting for: {what}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn exe(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// Whether the process's cgroup is frozen.
fn frozen(pid: u32) -> bool {
    let Ok(cg) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) else { return false };
    let path = cg.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("/").to_string();
    std::fs::read_to_string(format!("/sys/fs/cgroup{path}/cgroup.events")).is_ok_and(|e| e.contains("frozen 1"))
}

/// Gone, or a zombie waiting for its parent.
fn ended(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map_or(true, |s| s.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')))
}

const HAT_X: u16 = 0x10;
const HAT_Y: u16 = 0x11;

fn press(pad: &mut File, what: &str) {
    let (kind, code, value) = match what {
        "A" => (EV_KEY, BTN_SOUTH, 1),
        "B" => (EV_KEY, BTN_EAST, 1),
        "Guide" => (EV_KEY, BTN_MODE, 1),
        "Down" => (EV_ABS, HAT_Y, 1),
        "Right" => (EV_ABS, HAT_X, 1),
        _ => panic!("no button {what}"),
    };
    eprintln!("press {what}");
    emit(pad, &[(kind, code, value)]);
    std::thread::sleep(Duration::from_millis(90));
    emit(pad, &[(kind, code, 0)]);
    std::thread::sleep(Duration::from_millis(400));
}

/// Lets an animation (zoom, panel slide) finish before the next press.
fn settle() {
    std::thread::sleep(Duration::from_millis(1500));
}

#[test]
fn launcher_runs_the_gamescope_session() {
    let (Some(bin), Some(game)) = (std::env::var_os("QS_GAMESCOPE_LAUNCHER"), std::env::var_os("QS_GAMESCOPE_GAME"))
    else {
        return eprintln!("skipped: QS_GAMESCOPE_LAUNCHER and QS_GAMESCOPE_GAME aren't set");
    };
    let gs = Gs::connect();
    let dir = std::env::temp_dir().join(format!("qs-gamescope-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (one, two) = (dir.join("games/one/game"), dir.join("games/two/game"));
    for exe in [&one, &two] {
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::copy(&game, exe).unwrap();
    }
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let mut library = format!(
        "[[game]]\ntitle = \"Alpha Test\"\nexe = \"{}\"\n\n[[game]]\ntitle = \"Bravo Test\"\nexe = \"{}\"\n",
        one.display(),
        two.display()
    );
    let wine = std::env::var_os("QS_GAMESCOPE_WINE_GAME").map(|w| {
        let exe = dir.join("games/wine/qs-wine-test.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::copy(w, &exe).unwrap();
        library += &format!("\n[[game]]\ntitle = \"Wine Test\"\nexe = \"{}\"\n", exe.display());
        exe
    });
    std::fs::write(config.join("library.toml"), library).unwrap();

    let Some(mut pad) = virtual_pad() else {
        return skip("/dev/uinput isn't writable");
    };
    let _ = STATE.set(dir.join("state"));
    let start = || {
        Kill(
            Command::new(&bin)
                .env("QS_CONFIG_DIR", &config)
                .env("QS_STATE_DIR", dir.join("state"))
                .env("QS_NO_STORES", "1")
                // A new Wine prefix shouldn't ask to install Mono and Gecko.
                .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
                .env("WINEDEBUG", "-all")
                .spawn()
                .expect("start the launcher"),
        )
    };
    let launcher = start();
    let me = launcher.0.id();
    let is = |p: &Path, pid: u32| exe(pid).is_some_and(|e| e == p);

    wait_until("Home on screen", 60, || (gs.shown_pid() == Some(me)).then_some(()));
    // The launcher finds the controller through udev.
    std::thread::sleep(Duration::from_secs(3));

    // Home: A on the first Quick pick starts Alpha. The controller may not be seen yet on a
    // slow runner, so press again until it is (A while launching does nothing more).
    let mut presses = 0;
    let mut last = Instant::now() - Duration::from_secs(60);
    let alpha = wait_until("Alpha on screen", 60, || {
        if presses < 4 && last.elapsed() >= Duration::from_secs(8) {
            press(&mut pad, "A");
            presses += 1;
            last = Instant::now();
        }
        gs.shown_pid().filter(|p| is(&one, *p))
    });
    // Started in its own scope, so its memory can be moved out of RAM.
    let cg = std::fs::read_to_string(format!("/proc/{alpha}/cgroup")).unwrap();
    assert!(cg.contains("/qs-game-"), "Alpha isn't in its own scope: {cg}");
    settle();

    // Guide: the panel over Alpha, frozen; B goes back into it.
    press(&mut pad, "Guide");
    wait_until("the Guide panel over Alpha", 15, || (gs.shown_pid() == Some(me)).then_some(()));
    wait_until("Alpha frozen", 10, || frozen(alpha).then_some(()));
    settle();
    press(&mut pad, "B");
    wait_until("back in Alpha", 15, || (gs.shown_pid() == Some(alpha)).then_some(()));
    wait_until("Alpha running", 10, || (!frozen(alpha)).then_some(()));
    settle();

    // Guide → Home (second item), then the second Quick pick starts Bravo; Alpha stays frozen.
    press(&mut pad, "Guide");
    wait_until("the Guide panel again", 15, || (gs.shown_pid() == Some(me)).then_some(()));
    settle();
    press(&mut pad, "Down");
    press(&mut pad, "A");
    settle();
    assert_eq!(gs.shown_pid(), Some(me), "Home should be on screen");
    press(&mut pad, "Down");
    press(&mut pad, "Right");
    press(&mut pad, "A");
    let bravo = wait_until("Bravo on screen", 60, || gs.shown_pid().filter(|p| is(&two, *p)));
    assert!(frozen(alpha), "Alpha should stay frozen while Bravo plays");
    settle();

    // Guide over Bravo → "Switch to Alpha" (fourth item): Alpha comes back, Bravo freezes.
    press(&mut pad, "Guide");
    wait_until("the Guide panel over Bravo", 15, || (gs.shown_pid() == Some(me)).then_some(()));
    settle();
    for _ in 0..3 {
        press(&mut pad, "Down");
    }
    press(&mut pad, "A");
    wait_until("switched to Alpha", 20, || (gs.shown_pid() == Some(alpha)).then_some(()));
    wait_until("Bravo frozen", 10, || frozen(bravo).then_some(()));
    assert!(!frozen(alpha), "Alpha should run");
    settle();

    // Guide → Close (third item, pressed twice to confirm): Alpha ends and Home comes back.
    press(&mut pad, "Guide");
    wait_until("the Guide panel over Alpha", 15, || (gs.shown_pid() == Some(me)).then_some(()));
    settle();
    press(&mut pad, "Down");
    press(&mut pad, "Down");
    press(&mut pad, "A");
    press(&mut pad, "A");
    wait_until("Alpha closed", 15, || ended(alpha).then_some(()));
    wait_until("Home after closing", 15, || (gs.shown_pid() == Some(me)).then_some(()));
    assert!(!ended(bravo), "Bravo should still be there, frozen");

    // The launcher crashes: started again (as the session script does), it finds Bravo still
    // frozen, first in the Resume row, and A resumes it.
    drop(launcher);
    assert!(frozen(bravo), "Bravo should stay frozen while the launcher is away");
    let launcher = start();
    let me = launcher.0.id();
    wait_until("Home after the restart", 60, || (gs.shown_pid() == Some(me)).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    press(&mut pad, "A");
    wait_until("Bravo resumed after the restart", 20, || (gs.shown_pid() == Some(bravo)).then_some(()));
    wait_until("Bravo running", 10, || (!frozen(bravo)).then_some(()));
    settle();

    // A Windows game: Guide → Home, then the third Quick pick starts it with Wine (the only
    // runner here), in its own prefix and scope; the Guide panel freezes it like any other.
    let mut wine_pid = None;
    if let Some(wine) = &wine {
        press(&mut pad, "Guide");
        wait_until("the Guide panel over Bravo", 15, || (gs.shown_pid() == Some(me)).then_some(()));
        settle();
        press(&mut pad, "Down");
        press(&mut pad, "A");
        settle();
        assert_eq!(gs.shown_pid(), Some(me), "Home should be on screen");
        press(&mut pad, "Down");
        press(&mut pad, "Right");
        press(&mut pad, "Right");
        press(&mut pad, "A");
        let pid = wait_until("the Wine game on screen", 240, || {
            gs.shown_pid().filter(|p| qs_platform_linux::desktop::exe_path(*p).is_some_and(|e| e == *wine))
        });
        wine_pid = Some(pid);
        let cg = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap();
        assert!(cg.contains("/qs-game-"), "the Wine game isn't in its own scope: {cg}");
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let prefix = home.join(".local/share/qs-launcher/prefixes/manual_Wine_Test");
        assert!(prefix.join("drive_c").is_dir(), "no prefix at {}", prefix.display());
        assert!(frozen(bravo), "Bravo should stay frozen while the Wine game plays");
        settle();
        press(&mut pad, "Guide");
        wait_until("the Guide panel over the Wine game", 15, || (gs.shown_pid() == Some(me)).then_some(()));
        wait_until("the Wine game frozen", 10, || frozen(pid).then_some(()));
        settle();
        press(&mut pad, "B");
        wait_until("back in the Wine game", 15, || (gs.shown_pid() == Some(pid)).then_some(()));
        wait_until("the Wine game running", 10, || (!frozen(pid)).then_some(()));
    }

    drop(launcher);
    for pid in [alpha, bravo] {
        // SAFETY: plain syscall.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    }
    // Wine leaves helpers (wineserver, services...) in the game's scope: end them all.
    if let Some(pid) = wine_pid
        && let Ok(cg) = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
    {
        let path = cg.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("/").to_string();
        let _ = std::fs::write(format!("/sys/fs/cgroup{path}/cgroup.kill"), "1");
    }
}

/// Brightness (docs/LINUX.md §5c): gamescope's picture gain on its root window, as a float.
#[test]
fn brightness_sets_gamescopes_gain() {
    if std::env::var_os("QS_GAMESCOPE_LAUNCHER").is_none() {
        return eprintln!("skipped: not in the gamescope session test");
    }
    let gs = Gs::connect();
    let gain = |name: &str| {
        let atom = gs.c.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let r = gs.c.get_property(false, gs.root, atom, AtomEnum::CARDINAL, 0, 1).unwrap().reply().unwrap();
        r.value32().and_then(|mut v| v.next()).map(f32::from_bits)
    };
    use qs_platform_linux::display::{MIN_BRIGHTNESS, set_brightness};
    set_brightness(0, 0.7).unwrap();
    assert_eq!(gain("GAMESCOPE_SDR_INPUT_GAIN"), Some(0.7));
    assert_eq!(gain("GAMESCOPE_HDR_INPUT_GAIN"), Some(0.7));
    set_brightness(0, 0.1).unwrap();
    assert_eq!(gain("GAMESCOPE_SDR_INPUT_GAIN"), Some(MIN_BRIGHTNESS));
    set_brightness(0, 1.0).unwrap();
    assert_eq!(gain("GAMESCOPE_SDR_INPUT_GAIN"), Some(1.0));
}
