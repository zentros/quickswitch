//! What QS Launcher does, independent of drawing: window modes, console mode, the Guide button,
//! resuming and starting games. Runs on whatever thread the input came from (controller thread,
//! hotkey thread, UI thread); every step that touches games goes through the engine's core.

use qs_engine::{Core, Why};
use qs_library::steam::Download;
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
    GetWindowRect, HWND_BOTTOM, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOW, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};

/// How long to wait for a started game to open its window (Steam may need to start first).
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a message stays on screen.
const STATUS_FOR: Duration = Duration::from_secs(5);
/// How long to wait for Steam's install dialog to be answered.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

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

/// Sound outputs, volume and the controller's battery, read every few seconds on the library
/// thread so drawing never waits for Windows.
#[derive(Debug, Clone, Default)]
pub struct Devices {
    /// Real outputs only (Steam's streaming speakers are left out).
    pub outputs: Vec<qs_platform_windows::audio::Output>,
    pub volume: f32,
    pub muted: bool,
    pub battery: Option<qs_platform_windows::battery::Battery>,
}

pub struct Shell {
    pub core: Arc<Mutex<Core>>,
    pub games: Mutex<Vec<Game>>,
    mode: Mutex<Mode>,
    /// When `mode` last changed (controller presses from before then are dropped).
    mode_at: Mutex<Instant>,
    /// Set when the resume behind a `Resuming` screen has finished.
    resumed: Mutex<Option<Result<u32, String>>>,
    status: Mutex<(String, Instant)>,
    /// Console mode: the taskbar stays hidden until "Return to desktop".
    console: AtomicBool,
    /// Held while Guide is being handled, so a double press can't run it twice at once.
    guide_busy: Mutex<()>,
    hwnd: AtomicIsize,
    /// The game last seen in front while the launcher was away (to notice it closing or crashing).
    front: Mutex<Option<u64>>,
    /// While a game starts: the user asked to see the store's window (sign-in, updates), so the
    /// launcher stops pulling itself back in front until Guide is pressed.
    launch_aside: AtomicBool,
    /// The library should be read again (done on the library thread, off the UI's path).
    refresh_wanted: AtomicBool,
    /// Steam downloads in progress, newest reading.
    pub downloads: Mutex<Vec<Download>>,
    /// For the download Steam is working on: what Steam had written to disk, and how far the
    /// download was, when it was first seen (Steam saves no progress until it finishes).
    download_base: Mutex<Option<(String, u64, u64)>>,
    /// Pointer mode was turned on by the launcher (for a store's window), not by the user.
    pointer_auto: AtomicBool,
    pub devices: Mutex<Devices>,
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
            mode_at: Mutex::new(Instant::now()),
            resumed: Mutex::new(None),
            status: Mutex::new((String::new(), Instant::now())),
            console: AtomicBool::new(false),
            guide_busy: Mutex::new(()),
            hwnd: AtomicIsize::new(0),
            front: Mutex::new(None),
            launch_aside: AtomicBool::new(false),
            refresh_wanted: AtomicBool::new(false),
            downloads: Mutex::new(Vec::new()),
            download_base: Mutex::new(None),
            pointer_auto: AtomicBool::new(false),
            devices: Mutex::new(Devices::default()),
            repaint: Box::new(repaint),
        })
    }

    pub fn window(&self) -> isize {
        self.hwnd.load(Ordering::Relaxed)
    }

    pub fn set_window(&self, hwnd: isize) {
        self.hwnd.store(hwnd, Ordering::Relaxed);
    }

    pub fn mode(&self) -> Mode {
        self.mode.lock().unwrap().clone()
    }

    fn set_mode(&self, m: Mode) {
        {
            let mut mode = self.mode.lock().unwrap();
            if *mode != m {
                *self.mode_at.lock().unwrap() = Instant::now();
            }
            *mode = m;
        }
        (self.repaint)();
    }

    /// When the mode last changed.
    pub fn mode_at(&self) -> Instant {
        *self.mode_at.lock().unwrap()
    }

    /// Whether controller presses are meant for the launcher right now. The panel and the resume
    /// screen are on top of everything; Home and the launch screen only count while the launcher
    /// is the foreground window, so playing a game with Home behind it never presses Home's buttons.
    pub fn wants_input(&self) -> bool {
        match self.mode() {
            Mode::Away => false,
            Mode::Panel { .. } | Mode::Resuming { .. } => true,
            Mode::Home | Mode::Launching { .. } => {
                desktop::foreground().is_none_or(|(pid, _, _)| pid == std::process::id())
            }
        }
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
        let games = qs_library::scan(&library_file());
        *self.games.lock().unwrap() = games;
        (self.repaint)();
    }

    /// Reads the library again soon, on the library thread.
    pub fn refresh_soon(&self) {
        self.refresh_wanted.store(true, Ordering::Relaxed);
    }

    /// The library thread: rereads the library when asked, and follows Steam downloads, saying
    /// when one finishes. Never returns.
    pub fn library_loop(&self) {
        let mut last_poll = Instant::now() - Duration::from_secs(10);
        let mut last_battery = Instant::now() - Duration::from_secs(60);
        loop {
            if self.refresh_wanted.swap(false, Ordering::Relaxed) {
                self.refresh_library();
            }
            if last_poll.elapsed() >= Duration::from_secs(2) {
                last_poll = Instant::now();
                self.poll_downloads();
                let battery = last_battery.elapsed() >= Duration::from_secs(20);
                if battery {
                    last_battery = Instant::now();
                }
                self.poll_devices(battery);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Steam writes a game's files as it downloads and only saves its progress at the end: count
    /// what Steam has written since the download was first seen.
    fn estimate_progress(&self, downloads: &mut [Download]) {
        let mut base = self.download_base.lock().unwrap();
        let Some(d) = downloads.iter_mut().find(|d| d.active && d.total > 0) else {
            *base = None;
            return;
        };
        let Some(written) = qs_platform_windows::system::bytes_written_by("steam.exe") else { return };
        match &*base {
            Some((id, w0, done0)) if *id == d.id && written >= *w0 => {
                let estimate = done0 + (written - w0);
                // Never 100 % before Steam says it's done.
                d.done = d.done.max(estimate.min(d.total.saturating_sub(1)));
            }
            _ => *base = Some((d.id.clone(), written, d.done)),
        }
    }

    /// Reads sound outputs and volume (and the battery when `battery`).
    pub fn poll_devices(&self, battery: bool) {
        use qs_platform_windows::audio;
        let outputs: Vec<audio::Output> =
            audio::outputs().unwrap_or_default().into_iter().filter(|o| !o.name.contains("Steam Streaming")).collect();
        let (volume, muted) = audio::volume().unwrap_or((1.0, false));
        let battery = battery.then(qs_platform_windows::battery::controller);
        let mut d = self.devices.lock().unwrap();
        d.outputs = outputs;
        d.volume = volume;
        d.muted = muted;
        if let Some(b) = battery {
            d.battery = b;
        }
    }

    fn poll_downloads(&self) {
        let mut now = qs_library::steam::downloads();
        self.estimate_progress(&mut now);
        let finished: Vec<Download> = {
            let mut prev = self.downloads.lock().unwrap();
            let gone = prev.iter().filter(|d| !now.iter().any(|n| n.id == d.id)).cloned().collect();
            if *prev != now {
                *prev = now;
                (self.repaint)();
            }
            gone
        };
        if finished.is_empty() {
            return;
        }
        self.refresh_library();
        let games = self.games.lock().unwrap().clone();
        for d in finished {
            if games.iter().any(|g| g.id == d.id && g.installed) {
                let msg =
                    if d.update { format!("{} is updated", d.title) } else { format!("{} is ready to play", d.title) };
                self.say(msg.clone());
                qs_engine::notify::send(msg, "Open it from QS Launcher");
            }
        }
    }

    // ---- Pointer mode ----

    pub fn pointer(&self) -> bool {
        crate::pad::POINTER.load(Ordering::Relaxed)
    }

    /// Turns the controller pointer on or off. `auto`: the launcher did it (for a store's window)
    /// and turns it off again when it comes back.
    pub fn set_pointer(&self, on: bool, auto: bool) {
        crate::pad::POINTER.store(on, Ordering::Relaxed);
        self.pointer_auto.store(on && auto, Ordering::Relaxed);
        (self.repaint)();
    }

    /// A game is coming to the front: the controller is the game's again.
    fn pointer_off_for_game(&self) {
        if self.pointer() {
            self.set_pointer(false, false);
        }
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
        self.hide_window();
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
        self.refresh_soon();
        if self.pointer_auto.load(Ordering::Relaxed) {
            self.set_pointer(false, false);
        }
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

    /// Whether the launcher stays full screen behind games (Steam Big Picture style).
    pub fn backdrop(&self) -> bool {
        self.console() && self.core.lock().unwrap().settings.launcher_backdrop
    }

    /// Gets out of the way of a game. As a backdrop the launcher stays full screen just behind
    /// `under` (or behind everything), so the desktop never shows; otherwise it hides.
    pub fn hide(&self) {
        self.hide_under(None);
    }

    fn hide_under(&self, under: Option<WindowId>) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w == 0 {
            return;
        }
        if !self.backdrop() {
            return self.hide_window();
        }
        let after = under.map_or(HWND_BOTTOM, |u| u as HWND);
        let r = monitor_of(w);
        // SAFETY: our own window; full screen, shown, never activated (the game keeps focus).
        unsafe {
            SetWindowPos(w as HWND, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            SetWindowPos(
                w as HWND,
                after,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Whether the launcher's window is showing and fills its monitor.
    fn covers_screen(&self) -> bool {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w == 0 {
            return true;
        }
        let m = monitor_of(w);
        // SAFETY: RECT is plain old data.
        let mut r: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: our own window; r is a local output.
        let ok = unsafe { IsWindowVisible(w as HWND) != 0 && GetWindowRect(w as HWND, &mut r) != 0 };
        ok && (r.left, r.top, r.right, r.bottom) == (m.left, m.top, m.right, m.bottom)
    }

    fn hide_window(&self) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w != 0 {
            // SAFETY: as above.
            unsafe { ShowWindow(w as HWND, SW_HIDE) };
        }
    }

    /// Every 1.5 s while a game is in front, like a console: the game in front is the only one
    /// running (others get paused), and if it closes or crashes, Home comes back.
    pub fn watch(self: &Arc<Self>) {
        if self.mode() != Mode::Away || !self.console() {
            *self.front.lock().unwrap() = None;
            return;
        }
        let Ok(_busy) = self.guide_busy.try_lock() else { return };
        match self.game_in_front() {
            Some(id) => {
                *self.front.lock().unwrap() = Some(id);
                self.freeze_running(Some(id));
                // Keep the backdrop full screen right behind the game (it can come up small or
                // hidden, e.g. when the launcher starts while a game is being played).
                if self.backdrop() && !self.covers_screen() {
                    self.hide_under(desktop::foreground().map(|(_, w, _)| w));
                }
            }
            None => {
                let last = *self.front.lock().unwrap();
                let gone = last.is_some_and(|id| !self.core.lock().unwrap().sessions.iter().any(|s| s.rec.id == id));
                if gone {
                    *self.front.lock().unwrap() = None;
                    self.show_home();
                }
            }
        }
    }

    // ---- Guide button ----

    /// Guide / Alt+F5. Over a game: freeze it in place and open the panel. On the panel: back to
    /// the game. Anywhere else: Home.
    pub fn guide(self: &Arc<Self>) {
        let Ok(_busy) = self.guide_busy.try_lock() else { return };
        // Controller mouse on: Guide turns it off. Over the launcher's own screens that's all it
        // does; over a store's window it also brings the launcher back.
        if self.pointer() {
            self.set_pointer(false, false);
            let ours = desktop::foreground().is_some_and(|f| f.0 == std::process::id());
            if matches!(self.mode(), Mode::Panel { .. }) || (self.mode() == Mode::Home && ours) {
                return;
            }
        }
        match self.mode() {
            Mode::Panel { id } => self.back_to_game(id),
            // Starting a game: back to the launch screen (from a store window in front).
            Mode::Launching { .. } => {
                self.launch_aside.store(false, Ordering::Relaxed);
                if self.pointer_auto.load(Ordering::Relaxed) {
                    self.set_pointer(false, false);
                }
                self.place_full(false);
            }
            Mode::Resuming { .. } => {}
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
                self.pointer_off_for_game();
                self.set_mode(Mode::Away);
                if self.backdrop() {
                    self.not_topmost();
                } else {
                    self.hide_window();
                }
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
                    let w = desktop::visible_windows(&pids).first().copied();
                    if let Some(w) = w {
                        desktop::focus(w);
                    }
                    me.hide_under(w);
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
            let dir = core.sessions.iter().find(|s| s.rec.id == id).and_then(|s| s.rec.game.clone()).and_then(|g| {
                self.games.lock().unwrap().iter().find(|x| x.id == g).and_then(|x| x.install_dir.clone())
            });
            let r = core.quit_game(id);
            // Copies of the game QuickSwitch never tracked (a second launch, a helper process).
            if let Some(dir) = dir {
                let me = std::process::id();
                let mut pids: Vec<u32> = desktop::top_windows()
                    .into_iter()
                    .map(|(_, pid)| pid)
                    .filter(|pid| *pid != me && desktop::exe_path(*pid).is_some_and(|e| qs_library::path_in(&e, &dir)))
                    .collect();
                pids.sort_unstable();
                pids.dedup();
                for pid in pids {
                    core.terminate_pid(pid);
                }
            }
            r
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
        if self.mode() != Mode::Home {
            return; // already launching or resuming something
        }
        if let Some(id) = self.session_of_game(game) {
            return self.begin_resume(id);
        }
        // Already running without QuickSwitch knowing (started elsewhere, or a launch that was
        // cancelled): adopt that copy instead of starting a second one.
        if let Some((_, pid)) = game.install_dir.as_deref().and_then(running_in) {
            let tracked = self.core.lock().unwrap().track(pid, game.title.clone(), Some(game.id.clone()));
            match tracked {
                Ok(id) => return self.begin_resume(id),
                Err(e) => return self.say(e),
            }
        }
        self.launch_aside.store(false, Ordering::Relaxed);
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
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        while Instant::now() < deadline {
            // A cancelled launch can't stop the store from starting the game, so keep watching:
            // the game still gets tracked (and shows under Running), it just doesn't take over.
            let cancelled = self.mode() != launching;
            if let Some((window, pid)) = running_in(&dir) {
                let tracked = self.core.lock().unwrap().track(pid, game.title.clone(), Some(game.id.clone()));
                if let Err(e) = tracked {
                    self.say(e);
                }
                if !cancelled {
                    self.pointer_off_for_game();
                    self.set_mode(Mode::Away);
                    desktop::focus(window);
                    self.hide_under(Some(window));
                }
                return;
            }
            // Stores (Steam, the Rockstar launcher, ...) open their own windows on top while the
            // game starts; pull the launch screen back in front so the controller keeps working.
            if !cancelled && !self.launch_aside.load(Ordering::Relaxed) {
                let ours = std::process::id();
                if desktop::foreground().is_some_and(|(pid, _, _)| pid != ours) {
                    self.place_full(false);
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if self.mode() == launching {
            self.say(format!("{} didn't open a window", game.title));
            self.show_home();
        }
    }

    /// While starting a game: get out of the way of the store's window (to sign in, accept an
    /// update...). Guide brings the launch screen back.
    pub fn show_store(&self) {
        if matches!(self.mode(), Mode::Launching { .. }) {
            self.launch_aside.store(true, Ordering::Relaxed);
            // The controller drives the mouse in the store's window until Guide.
            if !self.pointer() {
                self.set_pointer(true, true);
            }
            let w = self.hwnd.load(Ordering::Relaxed);
            if w != 0 {
                // SAFETY: our own window; position and size unchanged, not activated.
                unsafe { SetWindowPos(w as HWND, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            }
            if let Some((window, _)) = desktop::top_windows()
                .into_iter()
                .find(|(_, pid)| *pid != std::process::id() && !desktop::visible_windows(&[*pid]).is_empty())
            {
                desktop::focus(window);
            }
        }
    }

    /// Installs a game the store has but this PC doesn't: opens the store's install dialog with
    /// the controller driving the mouse, and comes back to Home once the download starts (or on
    /// Guide). The download shows on Home, and a notification says when it's done.
    pub fn install(self: &Arc<Self>, game: &Game) {
        if self.mode() != Mode::Home {
            return;
        }
        if let Err(e) = start(&game.launch) {
            return self.say(format!("Couldn't open {}: {e}", game.source.label()));
        }
        if !self.pointer() {
            self.set_pointer(true, true);
        }
        self.step_aside();
        self.say("Choose a drive and Install. Guide comes back.");
        let me = self.clone();
        let game = game.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + INSTALL_TIMEOUT;
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(700));
                // Guide (or anything else) brought the launcher back: stop waiting.
                if me.mode() != Mode::Away {
                    return;
                }
                let started = qs_library::steam::downloads().iter().any(|d| d.id == game.id);
                if started {
                    me.show_home();
                    me.say(format!("Downloading {}", game.title));
                    return;
                }
            }
        });
    }

    pub fn cancel_launch(&self) {
        if matches!(self.mode(), Mode::Launching { .. }) {
            self.set_mode(Mode::Home);
        }
    }

    /// Sleep from the power menu. The game in front stays frozen (like a console); Windows'
    /// own sleep path is used, see `qs_platform_windows::system::sleep`.
    pub fn sleep(&self) -> Result<(), String> {
        let w = self.hwnd.load(Ordering::Relaxed);
        qs_platform_windows::system::sleep(w).map_err(|e| e.to_string())
    }

    /// Hides the launcher without leaving console mode (for example to show Notepad).
    pub fn step_aside(&self) {
        self.set_mode(Mode::Away);
        self.hide();
    }
}

/// A window (and its process) belonging to a program inside `dir`, other than the launcher.
fn running_in(dir: &std::path::Path) -> Option<(WindowId, u32)> {
    let me = std::process::id();
    desktop::top_windows()
        .into_iter()
        .filter(|(_, pid)| *pid != me)
        .find(|(_, pid)| desktop::exe_path(*pid).is_some_and(|exe| qs_library::path_in(&exe, dir)))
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
