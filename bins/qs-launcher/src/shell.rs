//! What QS Launcher does, independent of drawing: window modes, console mode, the Guide button,
//! resuming and starting games. Runs on whatever thread the input came from (controller thread,
//! hotkey thread, UI thread); every step that touches games goes through the engine's core.

use qs_engine::{Core, Why};
use qs_library::{Game, Launch};
use qs_platform_windows::desktop::{self, WindowId};
use qs_platform_windows::system::Shot;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_NOTOPMOST, HWND_TOPMOST, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};

/// How long to wait for a started game to open its window (Steam may need to start first).
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a message stays on screen.
const STATUS_FOR: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Full screen: Quick Resume row and library.
    Home,
    /// The Guide panel over a game the panel froze in place.
    Panel { id: u64 },
    /// Going back into a game: the launcher shows its last frame (zooming in from Home, or the
    /// panel sliding away) until the game is running and in front.
    Resuming { id: u64, from_panel: bool },
    /// A game is being started; waiting for its window.
    Launching { game: String, title: String },
    /// The launcher is hidden: a game (or the desktop) is in front.
    Away,
}

pub struct Shell {
    pub core: Arc<Mutex<Core>>,
    pub games: Mutex<Vec<Game>>,
    mode: Mutex<Mode>,
    /// Set when the resume behind a `Resuming` screen has finished.
    resumed: Mutex<Option<Result<u32, String>>>,
    status: Mutex<(String, Instant)>,
    /// Console mode: the taskbar stays hidden until "Return to desktop".
    console: AtomicBool,
    /// Held while Guide is being handled, so a double press can't run it twice at once.
    guide_busy: Mutex<()>,
    hwnd: AtomicIsize,
    repaint: Box<dyn Fn() + Send + Sync>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The whole monitor that `w` is on (or the primary one).
fn monitor_of(w: WindowId) -> RECT {
    // SAFETY: plain FFI with local outputs.
    unsafe {
        let mon = MonitorFromWindow(w as HWND, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

pub fn library_file() -> std::path::PathBuf {
    qs_store::settings::default_config_dir().join("library.toml")
}

impl Shell {
    pub fn new(core: Arc<Mutex<Core>>, repaint: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let _ = qs_library::UserLibrary::create_example(&library_file());
        Arc::new(Shell {
            core,
            games: Mutex::new(qs_library::scan(&library_file())),
            mode: Mutex::new(Mode::Home),
            resumed: Mutex::new(None),
            status: Mutex::new((String::new(), Instant::now())),
            console: AtomicBool::new(false),
            guide_busy: Mutex::new(()),
            hwnd: AtomicIsize::new(0),
            repaint: Box::new(repaint),
        })
    }

    pub fn set_window(&self, hwnd: isize) {
        self.hwnd.store(hwnd, Ordering::Relaxed);
    }

    pub fn mode(&self) -> Mode {
        self.mode.lock().unwrap().clone()
    }

    fn set_mode(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
        (self.repaint)();
    }

    pub fn say(&self, msg: impl Into<String>) {
        *self.status.lock().unwrap() = (msg.into(), Instant::now());
        (self.repaint)();
    }

    /// The last message and how long ago it was said, while it is still showing.
    pub fn status(&self) -> Option<(String, f32)> {
        let (msg, at) = &*self.status.lock().unwrap();
        let age = at.elapsed();
        (!msg.is_empty() && age < STATUS_FOR).then(|| (msg.clone(), age.as_secs_f32()))
    }

    pub fn refresh_library(&self) {
        *self.games.lock().unwrap() = qs_library::scan(&library_file());
        (self.repaint)();
    }

    /// The last frame of a game, full size, if QuickSwitch has one.
    pub fn frame(&self, id: u64) -> Option<Arc<Shot>> {
        self.core.lock().unwrap().shot_for(id)
    }

    // ---- Console mode ----

    pub fn console(&self) -> bool {
        self.console.load(Ordering::Relaxed)
    }

    /// Console mode on: the taskbar disappears until "Return to desktop".
    pub fn enter_console(&self) {
        self.console.store(true, Ordering::Relaxed);
        desktop::set_taskbar_visible(false);
    }

    /// Keeps the taskbar hidden in console mode (Explorer shows it again now and then).
    pub fn enforce_console(&self) {
        if self.console() {
            desktop::set_taskbar_visible(false);
        }
    }

    /// "Return to desktop": taskbar back, launcher hidden. Guide or Alt+F5 still work, and
    /// showing Home again returns to console mode.
    pub fn return_to_desktop(&self) {
        self.console.store(false, Ordering::Relaxed);
        desktop::set_taskbar_visible(true);
        self.set_mode(Mode::Away);
        self.hide();
    }

    /// Before the launcher exits for any reason.
    pub fn restore_desktop(&self) {
        desktop::set_taskbar_visible(true);
    }

    // ---- Window placement ----

    fn place_full(&self, topmost: bool) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w == 0 {
            return;
        }
        let r = monitor_of(w);
        let after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: w is our own top-level window.
        unsafe {
            SetWindowPos(w as HWND, after, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_SHOWWINDOW);
            ShowWindow(w as HWND, SW_SHOW);
        }
        desktop::focus(w);
        (self.repaint)();
    }

    /// Home, full screen, in console mode.
    pub fn show_home(&self) {
        self.refresh_library();
        self.enter_console();
        self.set_mode(Mode::Home);
        self.place_full(false);
    }

    /// Drops "always on top" so a starting game's own windows (store dialogs, splash screens,
    /// publisher launchers) can come to the front.
    fn not_topmost(&self) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w != 0 {
            // SAFETY: our own window; position and size unchanged.
            unsafe { SetWindowPos(w as HWND, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
    }

    pub fn hide(&self) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w != 0 {
            // SAFETY: as above.
            unsafe { ShowWindow(w as HWND, SW_HIDE) };
        }
    }

    // ---- Guide button ----

    /// Guide / Alt+F5. Over a game: freeze it in place and open the panel. On the panel: back to
    /// the game. Anywhere else: Home.
    pub fn guide(self: &Arc<Self>) {
        let Ok(_busy) = self.guide_busy.try_lock() else { return };
        match self.mode() {
            Mode::Panel { id } => self.back_to_game(id),
            Mode::Launching { .. } | Mode::Resuming { .. } => {}
            // Home is showing but something else is in front (Alt+Tab): same as Away.
            Mode::Home if desktop::foreground().is_some_and(|f| f.0 != std::process::id()) => self.open_panel(),
            Mode::Home => {}
            Mode::Away => self.open_panel(),
        }
    }

    /// The session of the game in front, adopting it if it's a library game started elsewhere.
    fn game_in_front(&self) -> Option<u64> {
        let (pid, _, _) = desktop::foreground()?;
        if pid == std::process::id() {
            return None;
        }
        let mut core = self.core.lock().unwrap();
        if let Some(id) = core.session_of_pid(pid) {
            return Some(id);
        }
        let exe = desktop::exe_path(pid)?;
        let games = self.games.lock().unwrap();
        let g = qs_library::game_for_exe(&games, &exe)?;
        core.track(pid, g.title.clone(), Some(g.id.clone())).ok()
    }

    /// True if a game QuickSwitch knows (or a library game) is the foreground window.
    pub fn game_is_in_front(&self) -> bool {
        let Some((pid, _, _)) = desktop::foreground() else { return false };
        if self.core.lock().unwrap().session_of_pid(pid).is_some() {
            return true;
        }
        let games = self.games.lock().unwrap();
        desktop::exe_path(pid).is_some_and(|exe| qs_library::game_for_exe(&games, &exe).is_some())
    }

    fn open_panel(&self) {
        let Some(id) = self.game_in_front() else {
            return self.show_home();
        };
        // The game's frame is captured here, before the panel covers it.
        let frozen = {
            let mut core = self.core.lock().unwrap();
            let r = core.freeze_session(id, Why::Panel);
            if r.is_ok() {
                core.on_panel = Some(id);
            }
            r
        };
        match frozen {
            Ok(_) => {
                self.set_mode(Mode::Panel { id });
                self.place_full(true);
            }
            Err(e) => {
                self.say(e);
                self.show_home();
            }
        }
    }

    /// Panel → back into the game.
    pub fn back_to_game(self: &Arc<Self>, id: u64) {
        self.begin_resume(id);
    }

    /// Resumes a game behind a screen showing its last frame. The UI animates (zoom in from
    /// Home, or the panel sliding away) and calls [`Shell::finish_resume`] once the game is
    /// back and the animation is done, so the desktop never shows in between.
    pub fn begin_resume(self: &Arc<Self>, id: u64) {
        let panel = match self.mode() {
            Mode::Panel { id } => Some(id),
            Mode::Resuming { .. } => return,
            _ => None,
        };
        *self.resumed.lock().unwrap() = None;
        self.set_mode(Mode::Resuming { id, from_panel: panel == Some(id) });
        self.place_full(true);
        let me = self.clone();
        std::thread::spawn(move || {
            // The game that was on the panel, if it isn't the one being resumed, goes Home.
            if let Some(current) = panel
                && current != id
            {
                let _ = me.core.lock().unwrap().panel_to_home(current);
            }
            me.freeze_running(Some(id));
            let r = {
                let mut core = me.core.lock().unwrap();
                core.on_panel = None;
                core.resume_uncovered(id)
            };
            *me.resumed.lock().unwrap() = Some(r);
            (me.repaint)();
        });
    }

    /// Whether the resume behind the `Resuming` screen is done.
    pub fn resume_done(&self) -> bool {
        self.resumed.lock().unwrap().is_some()
    }

    /// The game is back and the animation finished: get out of the way and make sure the game
    /// is in front (a full-screen game that comes back without focus minimizes itself).
    pub fn finish_resume(self: &Arc<Self>) {
        let Some(r) = self.resumed.lock().unwrap().take() else { return };
        match r {
            Ok(pid) => {
                self.set_mode(Mode::Away);
                self.hide();
                let me = self.clone();
                std::thread::spawn(move || {
                    let pids: Vec<u32> = {
                        let core = me.core.lock().unwrap();
                        core.sessions
                            .iter()
                            .find(|s| s.rec.members.iter().any(|m| m.pid == pid))
                            .map(|s| s.rec.members.iter().map(|m| m.pid).collect())
                            .unwrap_or_else(|| vec![pid])
                    };
                    std::thread::sleep(Duration::from_millis(80));
                    if let Some(&w) = desktop::visible_windows(&pids).first() {
                        desktop::focus(w);
                    }
                });
            }
            Err(e) => {
                self.say(e);
                self.show_home();
            }
        }
    }

    /// Panel → Home: the game leaves the screen frozen, the library comes up.
    pub fn panel_home(&self, id: u64) {
        let r = {
            let mut core = self.core.lock().unwrap();
            core.on_panel = None;
            core.panel_to_home(id)
        };
        if let Err(e) = r {
            self.say(e);
        }
        self.show_home();
    }

    pub fn close_game(&self, id: u64) {
        let r = {
            let mut core = self.core.lock().unwrap();
            if core.on_panel == Some(id) {
                core.on_panel = None;
            }
            core.quit_game(id)
        };
        if let Err(e) = r {
            self.say(e);
        }
        if matches!(self.mode(), Mode::Panel { .. }) {
            self.show_home();
        }
    }

    /// Alt+F6: the most recently paused game.
    pub fn resume_last(self: &Arc<Self>) {
        let last = {
            let core = self.core.lock().unwrap();
            core.sessions.iter().filter(|s| s.frozen()).max_by_key(|s| s.rec.frozen_at_ms).map(|s| s.rec.id)
        };
        match last {
            Some(id) => self.begin_resume(id),
            None => self.say("No paused games"),
        }
    }

    /// Like the console: starting or resuming a game freezes the one that is running.
    fn freeze_running(&self, except: Option<u64>) {
        let mut core = self.core.lock().unwrap();
        let running: Vec<u64> =
            core.sessions.iter().filter(|s| !s.frozen() && Some(s.rec.id) != except).map(|s| s.rec.id).collect();
        for id in running {
            if let Err(e) = core.freeze_session(id, Why::Home) {
                core.note(e);
            }
        }
    }

    // ---- Starting games ----

    /// The session of a library game, if QuickSwitch has one.
    pub fn session_of_game(&self, game: &Game) -> Option<u64> {
        let core = self.core.lock().unwrap();
        core.sessions.iter().find(|s| s.rec.game.as_deref() == Some(game.id.as_str())).map(|s| s.rec.id)
    }

    /// Plays a library game: resumes it if QuickSwitch has it, otherwise starts it.
    pub fn play(self: &Arc<Self>, game: &Game) {
        if let Some(id) = self.session_of_game(game) {
            return self.begin_resume(id);
        }
        self.set_mode(Mode::Launching { game: game.id.clone(), title: game.title.clone() });
        let me = self.clone();
        let game = game.clone();
        std::thread::spawn(move || {
            me.freeze_running(None);
            if let Err(e) = start(&game.launch) {
                me.say(format!("Couldn't start {}: {e}", game.title));
                return me.set_mode(Mode::Home);
            }
            me.not_topmost();
            me.wait_for_window(game);
        });
    }

    /// Watches for the started game's window (any process inside its install folder), then
    /// tracks it as a session and gets out of the way.
    fn wait_for_window(&self, game: Game) {
        let launching = Mode::Launching { game: game.id.clone(), title: game.title.clone() };
        let Some(dir) = game.install_dir.clone() else {
            self.set_mode(Mode::Away);
            return self.hide();
        };
        let me = std::process::id();
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        while Instant::now() < deadline {
            if self.mode() != launching {
                return; // cancelled
            }
            let found = desktop::top_windows()
                .into_iter()
                .filter(|(_, pid)| *pid != me)
                .find(|(_, pid)| desktop::exe_path(*pid).is_some_and(|exe| qs_library::path_in(&exe, &dir)));
            if let Some((window, pid)) = found {
                let tracked = self.core.lock().unwrap().track(pid, game.title.clone(), Some(game.id.clone()));
                if let Err(e) = tracked {
                    self.say(e);
                }
                self.set_mode(Mode::Away);
                self.hide();
                desktop::focus(window);
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.say(format!("{} didn't open a window", game.title));
        self.show_home();
    }

    pub fn cancel_launch(&self) {
        if matches!(self.mode(), Mode::Launching { .. }) {
            self.set_mode(Mode::Home);
        }
    }

    /// Hides the launcher without leaving console mode (for example to show Notepad).
    pub fn step_aside(&self) {
        self.set_mode(Mode::Away);
        self.hide();
    }
}

/// Starts a game the way its store wants.
fn start(launch: &Launch) -> Result<(), String> {
    match launch {
        Launch::Uri(uri) => {
            let (verb, file) = (wide("open"), wide(uri));
            // SAFETY: NUL-terminated strings; the result is only compared.
            let r = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if (r as isize) > 32 { Ok(()) } else { Err(format!("the store didn't open it (error {})", r as isize)) }
        }
        Launch::Exe { path, args, dir } => {
            let mut cmd = std::process::Command::new(path);
            if !args.trim().is_empty() {
                use std::os::windows::process::CommandExt;
                cmd.raw_arg(args);
            }
            if let Some(d) = dir {
                cmd.current_dir(d);
            }
            cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
    }
}
