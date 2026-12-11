//! Windows and focus through X11 (docs/LINUX.md §3).
//!
//! Inside gamescope, gamescope decides which window is on screen. It publishes the windows it
//! could show on the root window (`GAMESCOPE_FOCUSABLE_WINDOWS`: window, app id and pid for each)
//! and the one it shows (`GAMESCOPE_FOCUSED_WINDOW`), and lets one program steer it, as Steam
//! does: `GAMESCOPECTRL_BASELAYER_WINDOW` names the window to show and
//! `GAMESCOPECTRL_BASELAYER_APPID` lists app ids to fall back on, in order.
//!
//! In this mode (`gamescope -e`) gamescope only considers windows that carry an app id in
//! `STEAM_GAME` (Steam's in-game library sets it for Steam games). The launcher tags every
//! top-level window itself, a few times a second: its own with [`LAUNCHER_APPID`], every other
//! with its process id (asked of the X server through the X-Resource extension), so a game's
//! next window (or, when the game is gone, the launcher) shows instead of a black screen.
//!
//! On a regular X11 desktop the same functions use the window manager's EWMH properties.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat, MapState, PropMode, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// The launcher's app id inside gamescope ("QS" and two zero bytes: above any process id, and not
/// Steam's 769, which gamescope treats specially).
pub const LAUNCHER_APPID: u32 = 0x5153_0000;

struct Atoms {
    focusable: u32,
    focused: u32,
    ctrl_window: u32,
    ctrl_appid: u32,
    steam_game: u32,
    net_wm_pid: u32,
    net_wm_name: u32,
    utf8: u32,
    net_active: u32,
    net_stacking: u32,
}

pub struct X {
    c: RustConnection,
    root: Window,
    atoms: Atoms,
    /// Running inside gamescope.
    pub gamescope: bool,
    /// Windows already tagged (or seen with a tag), so each is looked at once.
    tagged: Mutex<HashSet<u32>>,
}

/// One window: (window, app id, pid). The app id is 0 outside gamescope; the pid is 0 when unknown.
pub type Win = (u32, u32, u32);

/// Look, don't touch: no `STEAM_GAME` tags and no steering gamescope's focus. For a program that
/// runs next to Steam (the QuickSwitch service): in Steam's own gamescope session, Steam's tags
/// and Steam's focus requests decide what is on screen, and any of ours would fight them. Call
/// before the first use of [`x`].
static PASSIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_passive() {
    PASSIVE.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn passive() -> bool {
    PASSIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The X server the launcher runs on (`DISPLAY`), if any.
pub fn x() -> Option<&'static X> {
    static X: OnceLock<Option<X>> = OnceLock::new();
    X.get_or_init(|| {
        std::env::var_os("DISPLAY")?;
        let (c, screen) = x11rb::connect(None).ok()?;
        let root = c.setup().roots.get(screen)?.root;
        // gamescope keeps its list of windows on the root window. The atom alone proves nothing:
        // anything that asks for it by name creates it (this file does, below), and atoms live
        // as long as the X server, so a desktop's Xwayland has it after the first run.
        let focusable = intern(&c, true, "GAMESCOPE_FOCUSABLE_WINDOWS");
        let gamescope = focusable != 0
            && c.get_property(false, root, focusable, AtomEnum::ANY, 0, 0)
                .ok()
                .and_then(|r| r.reply().ok())
                .is_some_and(|r| r.type_ != 0);
        let atoms = Atoms {
            focusable: intern(&c, false, "GAMESCOPE_FOCUSABLE_WINDOWS"),
            focused: intern(&c, false, "GAMESCOPE_FOCUSED_WINDOW"),
            ctrl_window: intern(&c, false, "GAMESCOPECTRL_BASELAYER_WINDOW"),
            ctrl_appid: intern(&c, false, "GAMESCOPECTRL_BASELAYER_APPID"),
            steam_game: intern(&c, false, "STEAM_GAME"),
            net_wm_pid: intern(&c, false, "_NET_WM_PID"),
            net_wm_name: intern(&c, false, "_NET_WM_NAME"),
            utf8: intern(&c, false, "UTF8_STRING"),
            net_active: intern(&c, false, "_NET_ACTIVE_WINDOW"),
            net_stacking: intern(&c, false, "_NET_CLIENT_LIST_STACKING"),
        };
        let x = X { c, root, atoms, gamescope, tagged: Mutex::new(HashSet::new()) };
        if gamescope && !passive() {
            std::thread::Builder::new().name("gamescope tags".into()).spawn(tag_loop).ok()?;
        }
        Some(x)
    })
    .as_ref()
}

fn intern(c: &RustConnection, only_if_exists: bool, name: &str) -> u32 {
    c.intern_atom(only_if_exists, name.as_bytes()).ok().and_then(|r| r.reply().ok()).map_or(0, |r| r.atom)
}

/// Tags new windows with an app id, a few times a second, so gamescope can fall back to them.
fn tag_loop() {
    loop {
        if let Some(x) = x() {
            x.tag_new();
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl X {
    fn card32(&self, w: Window, prop: u32) -> Vec<u32> {
        let Ok(cookie) = self.c.get_property(false, w, prop, AtomEnum::ANY, 0, 1 << 16) else { return Vec::new() };
        cookie.reply().ok().and_then(|r| r.value32().map(Iterator::collect)).unwrap_or_default()
    }

    fn set_card32(&self, w: Window, prop: u32, values: &[u32]) {
        let _ = self.c.change_property32(PropMode::REPLACE, w, prop, AtomEnum::CARDINAL, values);
    }

    /// The app ids Steam asked gamescope to show, most wanted first
    /// (GAMESCOPECTRL_BASELAYER_APPID). Empty outside gamescope or when unset.
    pub fn baselayer_appids(&self) -> Vec<u32> {
        self.card32(self.root, self.atoms.ctrl_appid)
    }

    /// gamescope's picture gain (1.0 = as is) for SDR and HDR content: it scales the whole
    /// screen, whatever the display. A float, sent as its bits in a CARDINAL on the root window.
    pub fn set_gain(&self, gain: f32) -> bool {
        if !self.gamescope {
            return false;
        }
        for name in ["GAMESCOPE_SDR_INPUT_GAIN", "GAMESCOPE_HDR_INPUT_GAIN"] {
            let atom = intern(&self.c, false, name);
            self.set_card32(self.root, atom, &[gain.to_bits()]);
        }
        self.c.flush().is_ok()
    }

    /// Windows that can be shown, the one in front first.
    pub fn windows(&self) -> Vec<Win> {
        let mut v: Vec<Win> = if self.gamescope {
            // gamescope lists 0 for a window that doesn't say its pid: ask the X server then.
            self.card32(self.root, self.atoms.focusable)
                .chunks_exact(3)
                .map(|t| (t[0], t[1], if t[2] != 0 { t[2] } else { self.client_pid(t[0]).unwrap_or(0) }))
                .collect()
        } else {
            let mut list = self.card32(self.root, self.atoms.net_stacking);
            list.reverse(); // the stacking list is bottom first
            list.into_iter()
                .filter(|w| self.mapped(*w) == Some(true))
                .map(|w| (w, 0, self.card32(w, self.atoms.net_wm_pid).first().copied().unwrap_or(0)))
                .collect()
        };
        if let Some(f) = self.focused()
            && let Some(i) = v.iter().position(|w| w.0 == f)
        {
            let w = v.remove(i);
            v.insert(0, w);
        }
        v
    }

    /// The window on screen (gamescope) or with focus (desktop).
    pub fn focused(&self) -> Option<u32> {
        let prop = if self.gamescope { self.atoms.focused } else { self.atoms.net_active };
        self.card32(self.root, prop).first().copied().filter(|w| *w != 0)
    }

    pub fn pid(&self, w: u32) -> Option<u32> {
        if self.gamescope
            && let Some(p) = self.windows().iter().find(|t| t.0 == w).map(|t| t.2).filter(|p| *p != 0)
        {
            return Some(p);
        }
        self.client_pid(w)
    }

    /// The app id gamescope gives a window, from its list (0 if it isn't listed or has none).
    fn listed_app(&self, w: u32) -> u32 {
        let list = self.card32(self.root, self.atoms.focusable);
        list.chunks_exact(3).find(|t| t[0] == w).map_or(0, |t| t[1])
    }

    /// The process that made a window: `_NET_WM_PID` if it says, otherwise the X server's own
    /// record of the client (X-Resource; it works for every local client).
    fn client_pid(&self, w: u32) -> Option<u32> {
        if let Some(p) = self.card32(w, self.atoms.net_wm_pid).first().copied().filter(|p| *p != 0) {
            return Some(p);
        }
        let spec = ClientIdSpec { client: w, mask: ClientIdMask::LOCAL_CLIENT_PID };
        let r = self.c.res_query_client_ids(&[spec]).ok()?.reply().ok()?;
        r.ids.iter().find_map(|id| id.value.first().copied()).filter(|p| *p != 0)
    }

    pub fn title(&self, w: u32) -> String {
        for (prop, kind) in
            [(self.atoms.net_wm_name, self.atoms.utf8), (AtomEnum::WM_NAME.into(), AtomEnum::STRING.into())]
        {
            let r = self.c.get_property(false, w, prop, kind, 0, 1024).ok().and_then(|c| c.reply().ok());
            if let Some(r) = r
                && !r.value.is_empty()
            {
                return String::from_utf8_lossy(&r.value).into_owned();
            }
        }
        String::new()
    }

    /// Whether the window is mapped; `None` if it doesn't exist.
    pub fn mapped(&self, w: u32) -> Option<bool> {
        let a = self.c.get_window_attributes(w).ok()?.reply().ok()?;
        Some(a.map_state == MapState::VIEWABLE)
    }

    /// The app id a window is shown under, tagging it first if it has none.
    fn app_of(&self, w: u32) -> u32 {
        if let Some(id) = self.card32(w, self.atoms.steam_game).first().copied().filter(|id| *id != 0) {
            return id;
        }
        // gamescope found one itself (a Steam game's app id).
        let listed = self.listed_app(w);
        if listed != 0 {
            return listed;
        }
        let pid = self.client_pid(w).unwrap_or(0);
        let id = tag_for(pid);
        if id != 0 {
            self.set_card32(w, self.atoms.steam_game, &[id]);
        }
        id
    }

    /// Tags the top-level windows that have no app id yet. gamescope doesn't reparent windows,
    /// so the root's children are the programs' own windows.
    fn tag_new(&self) {
        let Some(tree) = self.c.query_tree(self.root).ok().and_then(|c| c.reply().ok()) else { return };
        let mut known = self.tagged.lock().unwrap();
        known.retain(|w| tree.children.contains(w));
        let mut changed = false;
        for w in tree.children {
            if known.contains(&w) {
                continue;
            }
            let Some(a) = self.c.get_window_attributes(w).ok().and_then(|c| c.reply().ok()) else { continue };
            if a.class == WindowClass::INPUT_ONLY || a.map_state != MapState::VIEWABLE {
                continue; // looked at again once it is shown
            }
            known.insert(w);
            // Tagged already, or gamescope has an app id for it (a Steam game's): another tag
            // would only clash with it.
            if self.card32(w, self.atoms.steam_game).first().is_some_and(|id| *id != 0) || self.listed_app(w) != 0 {
                continue;
            }
            let id = tag_for(self.client_pid(w).unwrap_or(0));
            if id != 0 {
                self.set_card32(w, self.atoms.steam_game, &[id]);
                changed = true;
            }
        }
        if changed {
            let _ = self.c.flush();
        }
    }

    /// Shows `w` (gamescope) or activates it (desktop).
    pub fn focus(&self, w: u32) -> bool {
        if self.mapped(w).is_none() {
            return false;
        }
        if self.gamescope && passive() {
            return false;
        }
        if self.gamescope {
            let app = self.app_of(w);
            let mut apps = vec![app];
            if app != LAUNCHER_APPID {
                apps.push(LAUNCHER_APPID);
            }
            apps.retain(|a| *a != 0);
            self.set_card32(self.root, self.atoms.ctrl_appid, &apps);
            self.set_card32(self.root, self.atoms.ctrl_window, &[w]);
        } else {
            // Source 2: a pager, which window managers obey without focus-stealing checks.
            let ev = ClientMessageEvent::new(32, w, self.atoms.net_active, [2u32, 0, 0, 0, 0]);
            let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
            let _ = self.c.send_event(false, self.root, mask, ev);
        }
        self.c.flush().is_ok()
    }

    /// The launcher steps aside: unless something else is put on screen within a moment (the
    /// launcher usually shows the game it is going to right after), gamescope is left to show the
    /// newest window, such as a store's dialog that is about to open. Releasing straight away
    /// would flash whatever window is newest, possibly another, frozen game.
    pub fn release_soon(&'static self, launcher: u32) {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            if self.card32(self.root, self.atoms.ctrl_window).first() == Some(&launcher) {
                self.release();
            }
        });
    }

    /// Stops steering gamescope: it shows the newest window (the launcher if there is none).
    pub fn release(&self) {
        if self.gamescope {
            let _ = self.c.delete_property(self.root, self.atoms.ctrl_window);
            let _ = self.c.delete_property(self.root, self.atoms.ctrl_appid);
            let _ = self.c.flush();
        }
    }

    /// The window's pixels, as RGBA.
    pub fn capture(&self, w: u32) -> Option<(u32, u32, Vec<u8>)> {
        let g = self.c.get_geometry(w).ok()?.reply().ok()?;
        let (width, height) = (g.width, g.height);
        if width == 0 || height == 0 {
            return None;
        }
        let img = self.c.get_image(ImageFormat::Z_PIXMAP, w, 0, 0, width, height, !0).ok()?.reply().ok()?;
        let n = usize::from(width) * usize::from(height);
        if img.data.len() < n * 4 {
            return None; // not a 24/32-bit window
        }
        // BGRX, little-endian.
        let mut rgba = Vec::with_capacity(n * 4);
        for px in img.data.chunks_exact(4).take(n) {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        Some((width.into(), height.into(), rgba))
    }
}

/// The app id for a process's windows: the launcher's own; for a game Steam started, its Steam
/// app id (what gamescope gives it too: a different one makes gamescope log "appid clash" and
/// switch the window's app id under the launcher); otherwise the pid.
fn tag_for(pid: u32) -> u32 {
    match pid {
        0 => 0,
        p if p == std::process::id() => LAUNCHER_APPID,
        p => steam_app_of(p).unwrap_or(p),
    }
}

/// The Steam app id a process runs under: Steam starts every game through its reaper,
/// `reaper SteamLaunch AppId=<id> -- ...`, so it is in the command line of the process or one
/// of its parents. gamescope looks it up the same way.
pub fn steam_app_of(pid: u32) -> Option<u32> {
    let mut p = pid;
    for _ in 0..64 {
        if p <= 1 {
            return None;
        }
        if let Ok(cmd) = std::fs::read(format!("/proc/{p}/cmdline"))
            && let Some(id) = steam_launch_app(&cmd)
        {
            return Some(id);
        }
        p = parent_of(p)?;
    }
    None
}

/// The app id in a `SteamLaunch AppId=<id>` command line (arguments separated by NUL bytes).
pub fn steam_launch_app(cmdline: &[u8]) -> Option<u32> {
    let args: Vec<&[u8]> = cmdline.split(|b| *b == 0).collect();
    let launch = args.iter().position(|a| *a == b"SteamLaunch")?;
    args[launch + 1..].iter().take_while(|a| *a != b"--").find_map(|a| {
        let id = a.strip_prefix(b"AppId=")?;
        std::str::from_utf8(id).ok()?.parse().ok().filter(|id| *id != 0)
    })
}

fn parent_of(pid: u32) -> Option<u32> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    s[s.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn steam_launch_app_ids() {
        let cmd = b"/home/u/.steam/steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=1174180\0--\0/x/proton\0";
        assert_eq!(super::steam_launch_app(cmd), Some(1174180));
        assert_eq!(super::steam_launch_app(b"reaper\0SteamLaunch\0--\0AppId=5\0"), None);
        assert_eq!(super::steam_launch_app(b"game.exe\0AppId=5\0"), None);
        assert_eq!(super::steam_launch_app(b""), None);
    }
}
