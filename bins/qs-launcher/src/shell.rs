//! What QS Launcher does, independent of drawing: window modes, console mode, the Guide button,
//! resuming and starting games. Runs on whatever thread the input came from (controller thread,
//! hotkey thread, UI thread); every step that touches games goes through the engine's core.

use crate::os;
use os::desktop::{self, WindowId};
use os::system::Shot;
use qs_engine::{Core, Why};
use qs_library::steam::Download;
use qs_library::{Game, Launch};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long to wait for a started game to open its window (Steam may need to start first). On
/// Linux the wait goes on while Steam is still busy starting the game.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(180);
/// How long a started game is watched for at most: it is still picked up when it opens its
/// window after the launch screen gave up (Steam processing shaders, a publisher's launcher).
const WATCH_FOR: Duration = Duration::from_secs(20 * 60);
/// Guide presses this soon after the screen changed are dropped: a second press while the first
/// one is still freezing the game would otherwise close the panel it just opened.
const GUIDE_SETTLE: Duration = Duration::from_millis(600);
/// A Guide press that waited longer than this before it could be handled (something was busy)
/// is dropped: acting on it now would surprise the player, who has likely pressed again.
pub const GUIDE_STALE: Duration = Duration::from_millis(400);
/// How often the window in front is looked up for the input thread's benefit.
const FRONT_EVERY: Duration = Duration::from_millis(120);
/// How long sound readings are ignored after the volume, mute or output was changed here.
const SOUND_HOLD: Duration = Duration::from_millis(2500);
/// How long a message stays on screen.
const STATUS_FOR: Duration = Duration::from_secs(5);
/// How long to wait for Steam's install dialog to be answered.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
/// A second Play within this time after a video memory warning starts the game anyway.
const VRAM_CONFIRM: Duration = Duration::from_secs(8);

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
    /// The controller mouse's keyboard, where the system has none (inside gamescope): the
    /// launcher's keyboard comes up, and Done types the text into `window`. `back` is the mode
    /// to return to.
    Typing { window: WindowId, back: Box<Mode> },
}

/// Sound outputs, volume and the controller's battery, read every few seconds on the library
/// thread so drawing never waits for Windows.
#[derive(Debug, Clone, Default)]
pub struct Devices {
    /// Real outputs only (Steam's streaming speakers are left out).
    pub outputs: Vec<os::audio::Output>,
    pub volume: f32,
    pub muted: bool,
    pub battery: Option<os::battery::Battery>,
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
    /// Held by Guide and by the watch over the game in front while they act on games, so they
    /// take turns. Guide waits for the watch rather than being dropped.
    acting: Mutex<()>,
    hwnd: AtomicIsize,
    /// The window in front and its process, looked up on a thread of their own so routing a
    /// controller press never waits on the display server. `front_known` is false while
    /// nothing is in front.
    front_pid: AtomicU32,
    front_win: AtomicIsize,
    front_known: AtomicBool,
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
    /// Linux: Proton / Wine builds downloading (shown with the Steam downloads).
    runner_downloads: Mutex<Vec<Download>>,
    /// Pointer mode was turned on by the launcher (for a store's window), not by the user.
    pointer_auto: AtomicBool,
    pub devices: Mutex<Devices>,
    /// When sound settings were last changed here: readings taken around then may still show the
    /// old ones, so they don't replace what the menu shows.
    devices_set_at: Mutex<Option<Instant>>,
    /// Volume and mute changes waiting to be applied (only the newest of each matters), and a
    /// lock so they are applied one at a time, in order.
    sound_wanted: Mutex<(Option<f32>, Option<bool>)>,
    sound_busy: Mutex<()>,
    /// The game last warned about low video memory, and when.
    vram_warned: Mutex<Option<(String, Instant)>>,
    repaint: Box<dyn Fn() + Send + Sync>,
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
            acting: Mutex::new(()),
            hwnd: AtomicIsize::new(0),
            front_pid: AtomicU32::new(0),
            front_win: AtomicIsize::new(0),
            front_known: AtomicBool::new(false),
            front: Mutex::new(None),
            launch_aside: AtomicBool::new(false),
            refresh_wanted: AtomicBool::new(false),
            downloads: Mutex::new(Vec::new()),
            download_base: Mutex::new(None),
            runner_downloads: Mutex::new(Vec::new()),
            pointer_auto: AtomicBool::new(false),
            devices: Mutex::new(Devices::default()),
            devices_set_at: Mutex::new(None),
            sound_wanted: Mutex::new((None, None)),
            sound_busy: Mutex::new(()),
            vram_warned: Mutex::new(None),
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
            Mode::Panel { .. } | Mode::Resuming { .. } | Mode::Typing { .. } => true,
            Mode::Home | Mode::Launching { .. } => self.launcher_in_front(),
        }
    }

    /// Whether the launcher's own window is the one in front. On a desktop nothing being in front
    /// (Windows' desktop) counts as the launcher's; inside gamescope something is always on
    /// screen, so a window that can't be told apart is a game's, never the launcher's.
    fn launcher_in_front(&self) -> bool {
        if !self.front_known.load(Ordering::Relaxed) {
            return !os::shell::owns_session();
        }
        self.front_pid.load(Ordering::Relaxed) == std::process::id()
            || self.front_win.load(Ordering::Relaxed) == self.hwnd.load(Ordering::Relaxed)
    }

    /// Keeps the cached window-in-front fresh, forever (run on its own thread).
    pub fn track_front(&self) {
        loop {
            match desktop::foreground() {
                Some((pid, w, _)) => {
                    self.front_pid.store(pid, Ordering::Relaxed);
                    self.front_win.store(w, Ordering::Relaxed);
                    self.front_known.store(true, Ordering::Relaxed);
                }
                None => self.front_known.store(false, Ordering::Relaxed),
            }
            std::thread::sleep(FRONT_EVERY);
        }
    }

    pub fn say(&self, msg: impl Into<String>) {
        let msg = msg.into();
        // Also on stderr, for logs (the launcher has no console on Windows).
        log!("{msg}");
        *self.status.lock().unwrap() = (msg, Instant::now());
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
    ///
    /// While a game is in front (the launcher is away) the sound settings and the controller's
    /// battery aren't read at all (nothing shows them), and downloads only every half minute,
    /// so a finished one is still announced. Coming back reads everything at once.
    pub fn library_loop(&self) {
        let mut last_poll = Instant::now() - Duration::from_secs(10);
        let mut last_battery = Instant::now() - Duration::from_secs(60);
        let mut was_showing = true;
        loop {
            if self.refresh_wanted.swap(false, Ordering::Relaxed) {
                self.refresh_library();
            }
            let showing = self.mode() != Mode::Away;
            if showing && !was_showing {
                last_poll = Instant::now() - Duration::from_secs(60);
                last_battery = last_poll;
            }
            was_showing = showing;
            let every = if showing { Duration::from_secs(2) } else { Duration::from_secs(30) };
            if last_poll.elapsed() >= every {
                last_poll = Instant::now();
                self.poll_downloads();
                if showing {
                    let battery = last_battery.elapsed() >= Duration::from_secs(20);
                    if battery {
                        last_battery = Instant::now();
                    }
                    self.poll_devices(battery);
                }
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
        let Some(written) = os::system::bytes_written_by("steam.exe") else { return };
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
        use os::audio;
        let outputs: Vec<audio::Output> =
            audio::outputs().unwrap_or_default().into_iter().filter(|o| !o.name.contains("Steam Streaming")).collect();
        let (volume, muted) = audio::volume().unwrap_or((1.0, false));
        let battery = battery.then(os::battery::controller);
        let held = self.devices_set_at.lock().unwrap().is_some_and(|t| t.elapsed() < SOUND_HOLD);
        let mut d = self.devices.lock().unwrap();
        if !held {
            d.outputs = outputs;
            d.volume = volume;
            d.muted = muted;
        }
        if let Some(b) = battery {
            d.battery = b;
        }
    }

    /// Sets the volume (0-1) and unmutes. The menu shows it at once; the system gets it on
    /// another thread.
    pub fn set_volume(self: &Arc<Self>, v: f32) {
        self.change_devices(|d| {
            d.volume = v;
            d.muted = false;
        });
        // A volume change after a mute unmutes again.
        *self.sound_wanted.lock().unwrap() = (Some(v), None);
        self.apply_sound();
    }

    pub fn set_muted(self: &Arc<Self>, muted: bool) {
        self.change_devices(|d| d.muted = muted);
        self.sound_wanted.lock().unwrap().1 = Some(muted);
        self.apply_sound();
    }

    /// Switches the sound output.
    pub fn set_output(self: &Arc<Self>, id: String) {
        self.change_devices(|d| {
            for o in &mut d.outputs {
                o.default = o.id == id;
            }
        });
        let me = self.clone();
        std::thread::spawn(move || {
            let _busy = me.sound_busy.lock().unwrap();
            if let Err(e) = os::audio::set_default_output(&id) {
                me.say(format!("Couldn't switch the sound output: {e}"));
            }
            *me.devices_set_at.lock().unwrap() = Some(Instant::now());
        });
    }

    fn change_devices(&self, f: impl FnOnce(&mut Devices)) {
        f(&mut self.devices.lock().unwrap());
        *self.devices_set_at.lock().unwrap() = Some(Instant::now());
        (self.repaint)();
    }

    /// Applies the newest wanted volume and mute, one change at a time: presses in quick
    /// succession end on the last one, never on an older one that happened to finish later.
    fn apply_sound(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || {
            let _busy = me.sound_busy.lock().unwrap();
            let (volume, muted) = std::mem::take(&mut *me.sound_wanted.lock().unwrap());
            if let Some(v) = volume
                && let Err(e) = os::audio::set_volume(v)
            {
                me.say(format!("Couldn't change the volume: {e}"));
            }
            // Setting the volume unmutes; an explicit mute or unmute comes after it.
            let muted = muted.or(volume.map(|_| false));
            if let Some(m) = muted
                && let Err(e) = os::audio::set_output_muted(m)
            {
                me.say(format!("Couldn't mute: {e}"));
            }
            if volume.is_some() || muted.is_some() {
                *me.devices_set_at.lock().unwrap() = Some(Instant::now());
            }
        });
    }

    fn poll_downloads(&self) {
        let mut now = qs_library::steam::downloads();
        self.estimate_progress(&mut now);
        now.extend(self.runner_downloads.lock().unwrap().iter().cloned());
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

    /// The controller mouse's Y where the system has no on-screen keyboard: the launcher's own
    /// keyboard comes up over the window in front, for typing into it.
    pub fn start_typing(&self) {
        let Some((pid, window, _)) = desktop::foreground() else { return };
        let back = self.mode();
        if pid == std::process::id() || matches!(back, Mode::Typing { .. }) {
            return;
        }
        // The controller is the keyboard's until Done (or B); the mouse comes back after.
        crate::pad::POINTER.store(false, Ordering::Relaxed);
        self.set_mode(Mode::Typing { window, back: Box::new(back) });
        self.place_full(true);
    }

    /// Done (`Some`, with the text) or B: back to the window, typing the text into it, with the
    /// controller mouse on again.
    pub fn finish_typing(&self, text: Option<String>) {
        let Mode::Typing { window, back } = self.mode() else { return };
        self.set_mode(*back);
        desktop::focus(window);
        crate::pad::POINTER.store(true, Ordering::Relaxed);
        (self.repaint)();
        if let Some(t) = text.filter(|t| !t.is_empty()) {
            // Let the window take the keyboard first.
            std::thread::sleep(Duration::from_millis(150));
            if let Err(e) = os::pointer::type_text(&t) {
                self.say(e.to_string());
            }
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
        if os::shell::owns_session() {
            // The launcher is the session (gamescope): ending it goes back to the login screen,
            // where the desktop is picked. Frozen games stay frozen, as on a handover.
            let _core = self.core.lock().unwrap();
            self.restore_desktop();
            std::process::exit(0);
        }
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
        os::shell::place_full(w, topmost);
        (self.repaint)();
    }

    /// Home without touching the desktop (preview mode: no console mode, no window placement).
    pub fn preview_home(&self) {
        self.refresh_soon();
        self.set_mode(Mode::Home);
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
        check_front("Home");
    }

    /// Drops "always on top" so a starting game's own windows (store dialogs, splash screens,
    /// publisher launchers) can come to the front.
    fn not_topmost(&self) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w != 0 {
            os::shell::drop_topmost(w);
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
        // Full screen, shown, never activated (the game keeps focus).
        os::shell::place_behind(w, under);
    }

    /// Whether the launcher's window is showing and fills its monitor.
    fn covers_screen(&self) -> bool {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w == 0 {
            return true;
        }
        os::shell::fills_monitor(w)
    }

    fn hide_window(&self) {
        let w = self.hwnd.load(Ordering::Relaxed);
        if w != 0 {
            os::shell::hide(w);
        }
    }

    /// Every 1.5 s while a game is in front, like a console: the game in front is the only one
    /// running (others get paused), and if it closes or crashes, Home comes back.
    pub fn watch(self: &Arc<Self>) {
        if self.mode() != Mode::Away || !self.console() {
            *self.front.lock().unwrap() = None;
            return;
        }
        let Ok(_busy) = self.acting.try_lock() else { return };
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
        self.guide_at(Instant::now());
    }

    /// Guide, pressed at `pressed` (when the controller thread or hotkey saw it). One press is
    /// one action: a press that arrives while the last one is still being handled, or that
    /// waited too long to be handled, is dropped and logged, never kept for later.
    pub fn guide_at(self: &Arc<Self>, pressed: Instant) {
        let waited = pressed.elapsed();
        let Ok(_busy) = self.guide_busy.try_lock() else {
            log!("Guide: dropped, still busy with the last press ({} ms after the press)", waited.as_millis());
            return;
        };
        if waited > GUIDE_STALE {
            log!("Guide: dropped, it waited {} ms before it could be handled", waited.as_millis());
            return;
        }
        if self.mode_at().elapsed() < GUIDE_SETTLE {
            log!("Guide: the screen just changed");
            return;
        }
        // The watch over the game in front may be mid-way; wait for it, but not forever: a press
        // that can't be handled soon is dropped rather than replayed late.
        let t_wait = Instant::now();
        let _acting = loop {
            if let Ok(g) = self.acting.try_lock() {
                break g;
            }
            if pressed.elapsed() > GUIDE_STALE {
                log!("Guide: dropped, the launcher was busy for {} ms", t_wait.elapsed().as_millis());
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        log!(
            "Guide in {:?} ({} ms after the press), in front: {:?}",
            self.mode(),
            pressed.elapsed().as_millis(),
            desktop::foreground()
        );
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
            Mode::Typing { .. } => self.finish_typing(None),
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
        let t0 = Instant::now();
        let Some(id) = self.game_in_front() else {
            log!("Guide: no game in front, Home");
            return self.show_home();
        };
        // Windows captures the game's frame inside the freeze, before the panel covers it. Linux
        // freezes first (milliseconds: the picture stops, and so does any input reaching the
        // game) and then asks gamescope for the frame, which still shows the frozen game, with
        // the engine unlocked.
        let frozen = {
            let mut core = self.core.lock().unwrap();
            log!("Guide: engine free after {} ms", t0.elapsed().as_millis());
            let r = core.freeze_session(id, Why::Panel);
            if r.is_ok() {
                core.on_panel = Some(id);
            }
            r.map(|m| (m, core.frozen_at(id)))
        };
        log!("Guide: {:?} after {} ms", frozen.as_ref().map(|f| &f.0), t0.elapsed().as_millis());
        #[cfg(target_os = "linux")]
        if let Ok((_, at)) = &frozen {
            let t_shot = Instant::now();
            let window = desktop::foreground().map(|f| f.1).unwrap_or(0);
            match os::system::capture_window(window) {
                Some(shot) => {
                    self.core.lock().unwrap().store_shot(id, *at, shot);
                    log!("Guide: picture of the frozen game in {} ms", t_shot.elapsed().as_millis());
                }
                None => log!("Guide: no picture of the frozen game ({} ms)", t_shot.elapsed().as_millis()),
            }
        }
        match frozen {
            Ok(_) => {
                self.set_mode(Mode::Panel { id });
                self.place_full(true);
                check_front("panel");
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
        let t0 = Instant::now();
        log!("resume {id}: start");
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
            log!("resume {id}: {r:?} after {} ms", t0.elapsed().as_millis());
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
                    // A game just thawed can take a moment to show its window again.
                    let mut w = None;
                    for _ in 0..25 {
                        std::thread::sleep(Duration::from_millis(80));
                        w = desktop::visible_windows(&pids).first().copied();
                        if w.is_some() {
                            break;
                        }
                    }
                    match w {
                        Some(w) => {
                            desktop::focus(w);
                            me.hide_under(Some(w));
                            check_front("back in the game");
                        }
                        // Nothing to show: Home, rather than the launcher staying on screen
                        // while it waits for a game that isn't there.
                        None if os::shell::owns_session() => {
                            log!("resumed pid {pid}, but none of {pids:?} has a window");
                            me.show_home();
                        }
                        None => me.hide_under(None),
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
        log!("panel: Home");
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
        // Video memory: a frozen game keeps all of its VRAM, and a second game on a small GPU
        // then crashes or crawls. Warn once (a second Play within a few seconds goes ahead);
        // with one game at a time, the frozen game must be closed first. Nothing is ever closed
        // without the player choosing to.
        let warning = self.core.lock().unwrap().vram_check();
        if let Some(w) = warning {
            let mut last = self.vram_warned.lock().unwrap();
            let repeat = last.as_ref().is_some_and(|(g, at)| *g == game.id && at.elapsed() < VRAM_CONFIRM);
            if w.single_session || !repeat {
                *last = Some((game.id.clone(), Instant::now()));
                let hint = if w.single_session { "" } else { " (press Play again to start anyway)" };
                return self.say(format!("{}{hint}", w.message()));
            }
            log!("starting {} despite low video memory: {}", game.title, w.message());
        }
        self.launch_aside.store(false, Ordering::Relaxed);
        self.set_mode(Mode::Launching { game: game.id.clone(), title: game.title.clone() });
        let me = self.clone();
        let game = game.clone();
        std::thread::spawn(move || {
            me.freeze_running(None);
            #[cfg(target_os = "linux")]
            if let Err(e) = crate::runner::apply_to_steam(&game, |m| me.say(m)) {
                me.say(format!("Couldn't set {}'s Proton: {e}", game.title));
            }
            if let Err(e) = start_game(&game) {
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
        let started = Instant::now();
        // The launch screen gave up waiting (Home is showing again).
        let mut gave_up = false;
        // Steam was seen starting it.
        let mut seen_busy = false;
        let mut store_busy = false;
        let mut round = 0u32;
        while started.elapsed() < WATCH_FOR {
            // A cancelled launch can't stop the store from starting the game, so keep watching:
            // the game still gets tracked (and shows under Running), it just doesn't take over.
            let mode = self.mode();
            let cancelled = match &mode {
                Mode::Typing { back, .. } => **back != launching,
                m => *m != launching,
            };
            // Once Home is back, Steam is asked about the game every 5 s rather than every 0.5 s.
            if !gave_up || round % 10 == 0 {
                store_busy = store_launching(&game);
            }
            round = round.wrapping_add(1);
            seen_busy |= store_busy;
            if let Some((window, pid)) = running_in(&dir) {
                let tracked = self.core.lock().unwrap().track(pid, game.title.clone(), Some(game.id.clone()));
                if let Err(e) = tracked {
                    self.say(e);
                }
                log!("{} opened its window after {:?}", game.title, started.elapsed());
                // After the launch screen gave up, the game still comes to the front if Home is
                // just sitting there.
                if !cancelled || (gave_up && mode == Mode::Home) {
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
            if !gave_up && !store_busy && started.elapsed() > LAUNCH_TIMEOUT {
                gave_up = true;
                if self.mode() == launching {
                    self.say(format!("{} didn't open a window", game.title));
                    self.show_home();
                }
            }
            // Steam started it and is done with it (the game exited) and Home is back.
            if gave_up && seen_busy && !store_busy {
                return;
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
                os::shell::send_to_back(w);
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
    /// own sleep path is used, see `os::system::sleep`.
    pub fn sleep(&self) -> Result<(), String> {
        let w = self.hwnd.load(Ordering::Relaxed);
        os::system::sleep(w).map_err(|e| e.to_string())
    }

    /// Opens a store's own dialog (verify, uninstall) with the controller driving the mouse.
    /// Guide comes back.
    pub fn store_action(&self, uri: &str, tip: &str) {
        if self.mode() != Mode::Home {
            return;
        }
        if let Err(e) = os::shell::open_uri(uri) {
            return self.say(format!("Couldn't open the store: {e}"));
        }
        if !self.pointer() {
            self.set_pointer(true, true);
        }
        self.step_aside();
        self.say(tip);
    }

    /// Linux: downloads the newest build of a runner (`runner::DOWNLOADS[which]`) into the
    /// launcher's own runners folder, showing it with the downloads on Home.
    #[cfg(target_os = "linux")]
    pub fn download_runner(&self, which: usize) {
        let (label, repo, ext, _) = crate::runner::DOWNLOADS[which];
        let id = format!("runner:{label}");
        if self.runner_downloads.lock().unwrap().iter().any(|d| d.id == id) {
            return self.say(format!("{label} is already downloading"));
        }
        self.say(format!("Looking for the newest {label}"));
        let rel = match crate::runner::latest(repo, ext) {
            Ok(r) => r,
            Err(e) => return self.say(format!("Couldn't get {label}: {e}")),
        };
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        // Proton goes where Steam can use it too; Wine (and Proton without Steam) to our own folder.
        let steam = qs_library::steam::steam_dir().filter(|_| repo.contains("proton"));
        let dest = steam.map_or_else(|| qs_library::runners::own_dir(&home), |s| s.join("compatibilitytools.d"));
        let before: Vec<std::path::PathBuf> =
            std::fs::read_dir(&dest).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        let have = qs_library::runners::find(&qs_library::runners::Roots::for_home(&home));
        if have.iter().any(|r| rel.file.contains(&r.name)) {
            return self.say(format!("{} is already here", rel.tag));
        }
        let entry = Download {
            id: id.clone(),
            title: format!("{label} {}", rel.tag),
            done: 0,
            total: rel.size,
            paused: false,
            update: false,
            active: true,
        };
        self.runner_downloads.lock().unwrap().push(entry);
        self.say(format!("Downloading {}", rel.tag));
        let result = crate::runner::install(&rel, &dest, |n| {
            if let Some(d) = self.runner_downloads.lock().unwrap().iter_mut().find(|d| d.id == id) {
                d.done = n;
            }
        });
        self.runner_downloads.lock().unwrap().retain(|d| d.id != id);
        // Mark what came in, so it shows as downloaded (and can be removed here).
        if result.is_ok()
            && let Ok(rd) = std::fs::read_dir(&dest)
        {
            for e in rd.flatten().filter(|e| e.path().is_dir() && !before.contains(&e.path())) {
                let _ = std::fs::write(e.path().join(qs_library::runners::DOWNLOADED), "");
            }
        }
        match result {
            Ok(()) => {
                let msg = format!("{} is ready", rel.tag);
                self.say(msg.clone());
                qs_engine::notify::send(msg, "Pick it in a game's Compatibility");
            }
            Err(e) => self.say(format!("Couldn't download {}: {e}", rel.tag)),
        }
    }

    /// Hides the launcher without leaving console mode (for example to show Notepad).
    pub fn step_aside(&self) {
        self.set_mode(Mode::Away);
        self.hide();
    }
}

/// Whether the game's store is still busy starting it (Linux: Steam's reaper for the game is
/// running), so the launch screen keeps waiting past [`LAUNCH_TIMEOUT`].
/// Logs, half a second after a switch, what is really on screen (gamescope may show another
/// window than the one asked for).
fn check_front(what: &'static str) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        log!("{what}: on screen {:?}", desktop::foreground());
    });
}

fn store_launching(game: &Game) -> bool {
    #[cfg(target_os = "linux")]
    if let Some(app) = game.id.strip_prefix("steam:").and_then(|a| a.parse().ok()) {
        return desktop::steam_launching(app);
    }
    let _ = game;
    false
}

/// A window (and its process) belonging to a program inside `dir`, other than the launcher.
fn running_in(dir: &std::path::Path) -> Option<(WindowId, u32)> {
    let me = std::process::id();
    desktop::top_windows()
        .into_iter()
        .filter(|(_, pid)| *pid != me)
        .find(|(_, pid)| desktop::exe_path(*pid).is_some_and(|exe| qs_library::path_in(&exe, dir)))
}

/// Starts a library game: on Linux a Windows `.exe` runs with its Proton or Wine runner.
fn start_game(game: &Game) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if let Launch::Exe { path, args, dir } = &game.launch
        && crate::runner::is_windows_exe(path)
    {
        return crate::runner::start(game, path, args, dir.as_deref());
    }
    start(&game.launch)
}

/// Starts a game the way its store wants.
fn start(launch: &Launch) -> Result<(), String> {
    match launch {
        Launch::Uri(uri) => os::shell::open_uri(uri),
        Launch::Exe { path, args, dir } => os::shell::start_exe(path, args, dir.as_deref()).map_err(|e| e.to_string()),
    }
}
