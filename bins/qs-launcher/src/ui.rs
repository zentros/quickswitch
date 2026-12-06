//! The QS Launcher window: Home (hero art, Quick Resume row, library row), the Guide panel over a
//! paused game, the zoom back into a game, settings and the power menu. Everything is painted
//! by hand on one full-screen canvas so it can animate, and everything can be driven with a
//! controller, the keyboard or the mouse.

use crate::art::{Art, Pic};
use crate::pad::{self, Button};
use crate::shell::{Mode, Shell, library_file};
use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    TextureHandle, Vec2, ViewportCommand, epaint, pos2, vec2,
};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use qs_engine::server::{self, Hooks};
use qs_engine::{SessionView, autostart, icon, instance, now_ms, shots};
use qs_ipc::{Conn, Reply, Request, pipe};
use qs_library::Game;
use qs_platform::human_bytes;
use qs_platform_windows::desktop;
use qs_platform_windows::system::MemoryStatus;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static GUIDE_KEY: AtomicU32 = AtomicU32::new(0);
static RESUME_KEY: AtomicU32 = AtomicU32::new(0);

// ---- Look ----

const BG: Color32 = Color32::from_rgb(7, 9, 15);
const CARD: Color32 = Color32::from_rgb(24, 28, 40);
const GLASS: Color32 = Color32::from_rgba_premultiplied(13, 16, 25, 236);
const ACCENT: Color32 = Color32::from_rgb(56, 132, 255);
const TEXT: Color32 = Color32::from_rgb(240, 243, 250);
const DIM: Color32 = Color32::from_rgb(150, 158, 176);
const WARN: Color32 = Color32::from_rgb(255, 196, 92);
const RED: Color32 = Color32::from_rgb(235, 87, 87);
const PAD_A: Color32 = Color32::from_rgb(108, 190, 69);
const PAD_B: Color32 = Color32::from_rgb(232, 74, 74);
const PAD_X: Color32 = Color32::from_rgb(60, 141, 232);
const PAD_Y: Color32 = Color32::from_rgb(242, 194, 48);

// Segoe Fluent Icons / Segoe MDL2 Assets.
const I_POWER: &str = "\u{E7E8}";
const I_SETTINGS: &str = "\u{E713}";
const I_PLAY: &str = "\u{E768}";
const I_HOME: &str = "\u{E80F}";
const I_CLOSE: &str = "\u{E711}";
const I_SWITCH: &str = "\u{E8AB}";
const I_DESKTOP: &str = "\u{E7F4}";
const I_SLEEP: &str = "\u{E708}";
const I_RESTART: &str = "\u{E72C}";
const I_EDIT: &str = "\u{E70F}";
const I_REFRESH: &str = "\u{E895}";
const I_SAVE: &str = "\u{E74E}";
const I_BOOT: &str = "\u{E7FC}";
const I_TRAY: &str = "\u{E8A7}";
const I_BACKDROP: &str = "\u{E7F8}";

/// A second press within this time confirms closing a game, restarting or shutting down.
/// Controller presses older than this when the UI gets to them are dropped.
const STALE_PRESS: Duration = Duration::from_millis(600);
const CONFIRM: Duration = Duration::from_secs(4);
/// Panel slide and dim.
const PANEL_T: f32 = 0.30;
/// Zoom from a tile into the game.
const ZOOM_T: f32 = 0.50;

fn repaint() {
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

fn font(size: f32, family: &str) -> FontId {
    FontId::new(size, FontFamily::Name(family.into()))
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

/// Texture coordinates that crop an image to fill `target` (like CSS `object-fit: cover`).
fn cover_uv(img: Vec2, target: Vec2, focus_y: f32) -> Rect {
    let (ia, ta) = (img.x / img.y, target.x / target.y);
    if ia > ta {
        let w = ta / ia;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = ia / ta;
        let top = (1.0 - h) * focus_y;
        Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + h))
    }
}

fn tex_size(t: &TextureHandle) -> Vec2 {
    let [w, h] = t.resolution();
    vec2(w as f32, h as f32)
}

/// An image filling `rect`, cropped, with rounded corners.
fn image(p: &Painter, tex: &TextureHandle, rect: Rect, radius: f32, tint: Color32) {
    let uv = cover_uv(tex_size(tex), rect.size(), 0.3);
    p.add(epaint::RectShape::filled(rect, radius, tint).with_texture(tex.id(), uv));
}

/// An image that fades out towards the bottom (alphas at the top, middle and bottom).
fn image_fading(p: &Painter, tex: &TextureHandle, rect: Rect, alphas: [f32; 3]) {
    let uv = cover_uv(tex_size(tex), rect.size(), 0.25);
    let mut mesh = Mesh::with_texture(tex.id());
    for (i, a) in alphas.iter().enumerate() {
        let f = i as f32 / 2.0;
        let y = rect.top() + rect.height() * f;
        let v = uv.top() + uv.height() * f;
        let c = with_alpha(Color32::WHITE, *a);
        mesh.vertices.push(epaint::Vertex { pos: pos2(rect.left(), y), uv: pos2(uv.left(), v), color: c });
        mesh.vertices.push(epaint::Vertex { pos: pos2(rect.right(), y), uv: pos2(uv.right(), v), color: c });
    }
    for i in 0..2u32 {
        let b = i * 2;
        mesh.add_triangle(b, b + 1, b + 2);
        mesh.add_triangle(b + 1, b + 3, b + 2);
    }
    p.add(Shape::mesh(mesh));
}

/// A rectangle shading from one colour to another, left→right or top→bottom.
fn gradient(p: &Painter, rect: Rect, from: Color32, to: Color32, horizontal: bool) {
    let mut mesh = Mesh::default();
    let (tl, tr, bl, br) = if horizontal { (from, to, from, to) } else { (from, from, to, to) };
    mesh.colored_vertex(rect.left_top(), tl);
    mesh.colored_vertex(rect.right_top(), tr);
    mesh.colored_vertex(rect.left_bottom(), bl);
    mesh.colored_vertex(rect.right_bottom(), br);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    p.add(Shape::mesh(mesh));
}

/// A soft round light: `color` in the middle, nothing at `radius`.
fn blob(p: &Painter, center: Pos2, radius: Vec2, color: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    let n = 48;
    for i in 0..=n {
        let a = i as f32 / n as f32 * TAU;
        mesh.colored_vertex(center + vec2(a.cos() * radius.x, a.sin() * radius.y), Color32::TRANSPARENT);
    }
    for i in 1..=n as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    p.add(Shape::mesh(mesh));
}

/// A coloured glow behind a rounded rectangle.
fn glow(p: &Painter, rect: Rect, radius: f32, color: Color32, blur: f32) {
    let shadow = epaint::Shadow {
        offset: [0, (blur * 0.18) as i8],
        blur: blur.min(255.0) as u8,
        spread: (blur * 0.08) as u8,
        color,
    };
    p.add(shadow.as_shape(rect, radius));
}

/// A spinning arc.
fn spinner(p: &Painter, center: Pos2, r: f32, t: f32, color: Color32) {
    let start = t * 5.0;
    let len = 1.6 + (t * 2.2).sin() * 0.9;
    let pts: Vec<Pos2> = (0..=32)
        .map(|i| {
            let a = start + len * i as f32 / 32.0;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    p.circle_stroke(center, r, Stroke::new(r * 0.16, with_alpha(color, 0.15)));
    p.add(Shape::line(pts, Stroke::new(r * 0.16, color)));
}

fn ago(ms: u64) -> String {
    let s = now_ms().saturating_sub(ms) / 1000;
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

fn clock() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: fills a local SYSTEMTIME.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// A stable colour for a game without art.
fn title_color(title: &str) -> Color32 {
    let h = title.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let hue = (h % 360) as f32 / 360.0;
    egui::ecolor::Hsva::new(hue, 0.55, 0.55, 1.0).into()
}

// ---- State ----

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Focus {
    /// 0 = settings, 1 = power.
    Header(usize),
    Resume(usize),
    Library(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Settings,
    Power,
}

#[derive(Clone, PartialEq, Eq)]
enum Item {
    BackToGame(u64),
    Home(u64),
    Close(u64),
    Switch(u64),
    BootToggle,
    BackdropToggle,
    Refresh,
    EditLibrary,
    TrayApp,
    Desktop,
    Sleep,
    PowerOff,
    Restart,
    ShutDown,
}

/// Something under the mouse this frame, and what clicking it does.
enum Click {
    Focus(Focus),
    Menu(usize),
    Backdrop,
    Dismiss,
}

struct App {
    shell: Arc<Shell>,
    art: Art,
    input: Receiver<(Button, Instant)>,
    _hotkeys: Option<GlobalHotKeyManager>,
    focus: Focus,
    last_resume: usize,
    last_library: usize,
    /// What the focus is on, so it stays on the same game when the rows reorder.
    focus_session: Option<u64>,
    focus_game: Option<String>,
    overlay: Overlay,
    overlay_since: Instant,
    sel: usize,
    armed: Option<(Item, Instant)>,
    views: Vec<SessionView>,
    games: Vec<Game>,
    memory: MemoryStatus,
    boot_into_launcher: bool,
    backdrop: bool,
    /// The controller or keyboard was used since the mouse last moved: hide the cursor.
    hide_cursor: bool,
    mode: Mode,
    mode_since: Instant,
    focus_since: Instant,
    had_focus: bool,
    /// Where each tile was drawn last frame (for the zoom and for the mouse).
    tile_rects: HashMap<Focus, Rect>,
    /// Where the zoom starts.
    zoom_from: Option<Rect>,
    /// Full-size last frames, by session id and freeze time.
    frames: HashMap<u64, (Option<u64>, TextureHandle)>,
    /// Frames asked of the loader thread (by freeze time), and its answers.
    frames_wanted: HashMap<u64, Option<u64>>,
    frame_tx: Sender<u64>,
    frame_rx: Receiver<(u64, egui::ColorImage)>,
    shot_seen: HashMap<u64, Option<u64>>,
    /// Background art cross-fade.
    hero: Option<Pic>,
    hero_prev: Option<Pic>,
    hero_since: Instant,
    /// The glow colour, easing towards the selected game's.
    tint: [f32; 3],
    t0: Instant,
    finishing: bool,
}

impl App {
    fn spawn(&self, f: impl FnOnce(&Arc<Shell>) + Send + 'static) {
        let s = self.shell.clone();
        std::thread::spawn(move || f(&s));
    }

    fn t(&self) -> f32 {
        self.t0.elapsed().as_secs_f32()
    }

    fn is_armed(&self, item: &Item) -> bool {
        self.armed.as_ref().is_some_and(|(a, t)| a == item && t.elapsed() < CONFIRM)
    }

    /// Two presses within a few seconds; true on the second.
    fn confirm(&mut self, item: &Item, what: &str) -> bool {
        if self.is_armed(item) {
            self.armed = None;
            return true;
        }
        self.armed = Some((item.clone(), Instant::now()));
        self.shell.say(format!("Press again to {what}"));
        false
    }

    fn game_of_view(&self, v: &SessionView) -> Option<&Game> {
        v.game.as_ref().and_then(|g| self.games.iter().find(|x| &x.id == g))
    }

    fn title_of(&self, id: u64) -> String {
        self.views.iter().find(|v| v.id == id).map_or_else(|| "game".into(), |v| v.title.clone())
    }

    // ---- Menus ----

    fn panel_items(&self, id: u64) -> Vec<Item> {
        let mut items = vec![Item::BackToGame(id), Item::Home(id), Item::Close(id)];
        items.extend(self.views.iter().filter(|v| v.id != id).map(|v| Item::Switch(v.id)));
        items.push(Item::PowerOff);
        items
    }

    fn overlay_items(&self) -> Vec<Item> {
        match self.overlay {
            Overlay::Settings => vec![Item::BootToggle, Item::BackdropToggle, Item::Refresh, Item::EditLibrary, Item::TrayApp],
            Overlay::Power => vec![Item::Desktop, Item::Sleep, Item::PowerOff, Item::Restart, Item::ShutDown],
            Overlay::None => vec![],
        }
    }

    fn item_label(&self, item: &Item) -> (&'static str, String, Option<String>) {
        let armed = self.is_armed(item);
        match item {
            Item::BackToGame(id) => (I_PLAY, format!("Resume {}", self.title_of(*id)), None),
            Item::Home(_) => (I_HOME, "Home".into(), Some("Leave it paused and go to your library".into())),
            Item::Close(id) if armed => (I_CLOSE, "Press again to close".into(), Some(self.title_of(*id))),
            Item::Close(id) => (I_CLOSE, format!("Close {}", self.title_of(*id)), None),
            Item::Switch(id) => (I_SWITCH, format!("Switch to {}", self.title_of(*id)), None),
            Item::BootToggle => (
                I_BOOT,
                "Start QS Launcher when I sign in".into(),
                Some(if self.boot_into_launcher { "On" } else { "Off" }.into()),
            ),
            Item::BackdropToggle => (
                I_BACKDROP,
                "Stay behind games".into(),
                Some(if self.backdrop { "On: the desktop never shows" } else { "Off" }.into()),
            ),
            Item::Refresh => (I_REFRESH, "Refresh library".into(), None),
            Item::EditLibrary => (I_EDIT, "Add or hide games".into(), Some("Opens library.toml".into())),
            Item::TrayApp => (I_TRAY, "Switch to the QuickSwitch tray app".into(), None),
            Item::Desktop => (I_DESKTOP, "Return to desktop".into(), Some("Shows the taskbar again".into())),
            Item::Sleep => (I_SLEEP, "Sleep".into(), None),
            Item::PowerOff => {
                (I_SAVE, "Power off and keep my games".into(), Some("Hibernate with games paused".into()))
            }
            Item::Restart if armed => {
                (I_RESTART, "Press again to restart".into(), Some("Paused games will close".into()))
            }
            Item::Restart => (I_RESTART, "Restart".into(), None),
            Item::ShutDown if armed => {
                (I_POWER, "Press again to shut down".into(), Some("Paused games will close".into()))
            }
            Item::ShutDown => (I_POWER, "Shut down".into(), None),
        }
    }

    fn activate(&mut self, item: Item) {
        match item {
            Item::BackToGame(id) => self.spawn(move |s| s.back_to_game(id)),
            Item::Home(id) => self.spawn(move |s| s.panel_home(id)),
            Item::Close(id) => {
                if self.confirm(&item, &format!("close {}", self.title_of(id))) {
                    self.spawn(move |s| s.close_game(id));
                }
            }
            Item::Switch(id) => {
                self.zoom_from = None;
                self.load_frame(id);
                self.spawn(move |s| s.begin_resume(id));
            }
            Item::BootToggle => {
                let on = !self.boot_into_launcher;
                let mut core = self.shell.core.lock().unwrap();
                core.settings.boot_into_launcher = on;
                if on {
                    core.settings.start_with_windows = true;
                }
                let saved = core.settings.save().map_err(|e| e.to_string());
                let applied = autostart::apply(&core.settings);
                drop(core);
                if let Err(e) = saved.and(applied) {
                    self.shell.say(e);
                }
            }
            Item::BackdropToggle => {
                let mut core = self.shell.core.lock().unwrap();
                core.settings.launcher_backdrop = !core.settings.launcher_backdrop;
                let saved = core.settings.save().map_err(|e| e.to_string());
                drop(core);
                if let Err(e) = saved {
                    self.shell.say(e);
                }
            }
            Item::Refresh => self.spawn(|s| {
                s.refresh_library();
                s.say("Library refreshed");
            }),
            Item::EditLibrary => {
                let _ = std::process::Command::new("notepad.exe").arg(library_file()).spawn();
                self.shell.say("Save the file, then Refresh library");
                self.overlay = Overlay::None;
                self.spawn(|s| s.step_aside());
            }
            Item::TrayApp => {
                // QuickSwitch claims the engine; we get a handover request and exit.
                let tray = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("QuickSwitch.exe")));
                match tray.filter(|p| p.exists()) {
                    Some(p) => {
                        self.shell.restore_desktop();
                        if let Err(e) = std::process::Command::new(p).spawn() {
                            self.shell.say(format!("Couldn't start QuickSwitch: {e}"));
                        }
                    }
                    None => self.shell.say("QuickSwitch.exe isn't installed next to QS Launcher"),
                }
            }
            Item::Desktop => {
                self.overlay = Overlay::None;
                self.spawn(|s| s.return_to_desktop());
            }
            Item::Sleep => {
                self.overlay = Overlay::None;
                self.spawn(|s| {
                    std::thread::sleep(Duration::from_millis(300));
                    if let Err(e) = s.sleep() {
                        s.say(format!("Couldn't sleep: {e}"));
                    }
                });
            }
            Item::PowerOff => {
                self.overlay = Overlay::None;
                self.spawn(|s| {
                    let r = qs_engine::power_off(&s.core, || s.hide());
                    if let Err(e) = r {
                        s.say(e);
                    }
                    s.show_home();
                });
            }
            Item::Restart | Item::ShutDown => {
                let restart = item == Item::Restart;
                if self.confirm(&item, if restart { "restart" } else { "shut down" }) {
                    self.shell.restore_desktop();
                    let _ = std::process::Command::new("shutdown.exe")
                        .args([if restart { "/r" } else { "/s" }, "/t", "0"])
                        .spawn();
                }
            }
        }
    }

    // ---- Input ----

    fn keyboard(&self, ctx: &egui::Context) -> Vec<Button> {
        use egui::Key;
        let map = [
            (Key::ArrowUp, Button::Up),
            (Key::ArrowDown, Button::Down),
            (Key::ArrowLeft, Button::Left),
            (Key::ArrowRight, Button::Right),
            (Key::Enter, Button::A),
            (Key::Space, Button::A),
            (Key::Escape, Button::B),
            (Key::Backspace, Button::B),
            (Key::Delete, Button::X),
            (Key::F1, Button::Y),
            (Key::F2, Button::Menu),
        ];
        ctx.input(|i| map.iter().filter(|(k, _)| i.key_pressed(*k)).map(|(_, b)| *b).collect())
    }

    fn set_focus(&mut self, f: Focus) {
        if f != self.focus {
            self.focus = f;
            self.focus_since = Instant::now();
        }
        match f {
            Focus::Resume(i) => {
                self.last_resume = i;
                self.focus_session = self.views.get(i).map(|v| v.id);
            }
            Focus::Library(i) => {
                self.last_library = i;
                self.focus_game = self.games.get(i).map(|g| g.id.clone());
            }
            Focus::Header(_) => {}
        }
    }

    /// The rows were rebuilt (a game paused, the library refreshed): keep the focus on the same
    /// game rather than the same position.
    fn follow_focus(&mut self) {
        match self.focus {
            Focus::Resume(i) => {
                if let Some(j) = self.focus_session.and_then(|id| self.views.iter().position(|v| v.id == id))
                    && j != i
                {
                    self.focus = Focus::Resume(j);
                    self.last_resume = j;
                }
            }
            Focus::Library(i) => {
                let want = self.focus_game.as_deref();
                if let Some(j) = want.and_then(|id| self.games.iter().position(|g| g.id == id))
                    && j != i
                {
                    self.focus = Focus::Library(j);
                    self.last_library = j;
                }
            }
            Focus::Header(_) => {}
        }
    }

    /// The session of a library game, from this frame's rows (never waits for the engine).
    fn session_of(&self, game: &Game) -> Option<u64> {
        self.views.iter().find(|v| v.game.as_deref() == Some(game.id.as_str())).map(|v| v.id)
    }

    fn open_overlay(&mut self, o: Overlay) {
        self.overlay = o;
        self.overlay_since = Instant::now();
        self.sel = 0;
    }

    fn on_button(&mut self, b: Button) {
        if !matches!(b, Button::X | Button::A) {
            self.armed = None;
        }
        match self.mode.clone() {
            Mode::Away | Mode::Resuming { .. } => {}
            Mode::Launching { .. } => {
                match b {
                    Button::B => self.shell.cancel_launch(),
                    Button::X => self.spawn(|s| s.show_store()),
                    _ => {}
                }
            }
            Mode::Panel { id } => {
                let items = self.panel_items(id);
                self.menu_button(b, &items, |me| me.spawn(move |s| s.back_to_game(id)));
            }
            Mode::Home if self.overlay != Overlay::None => {
                let items = self.overlay_items();
                if matches!(b, Button::Y | Button::Menu) {
                    self.overlay = Overlay::None;
                } else {
                    self.menu_button(b, &items, |me| me.overlay = Overlay::None);
                }
            }
            Mode::Home => self.home_button(b),
        }
    }

    fn menu_button(&mut self, b: Button, items: &[Item], back: impl FnOnce(&mut Self)) {
        match b {
            Button::Up => self.sel = self.sel.saturating_sub(1),
            Button::Down => self.sel = (self.sel + 1).min(items.len().saturating_sub(1)),
            Button::A => {
                if let Some(item) = items.get(self.sel).cloned() {
                    self.activate(item);
                }
            }
            Button::B => back(self),
            _ => {}
        }
    }

    fn home_button(&mut self, b: Button) {
        let (nr, nl) = (self.views.len(), self.games.len());
        let first_row =
            if nr > 0 { Focus::Resume(self.last_resume.min(nr - 1)) } else { Focus::Library(self.last_library) };
        match (self.focus, b) {
            (_, Button::Y) => self.open_overlay(Overlay::Settings),
            (_, Button::B | Button::Menu) => self.open_overlay(Overlay::Power),
            (Focus::Header(i), Button::Left) => self.set_focus(Focus::Header(i.saturating_sub(1))),
            (Focus::Header(i), Button::Right) => self.set_focus(Focus::Header((i + 1).min(1))),
            (Focus::Header(_), Button::Down) => self.set_focus(first_row),
            (Focus::Header(0), Button::A) => self.open_overlay(Overlay::Settings),
            (Focus::Header(_), Button::A) => self.open_overlay(Overlay::Power),
            (Focus::Resume(i), Button::Left) => self.set_focus(Focus::Resume(i.saturating_sub(1))),
            (Focus::Resume(i), Button::Right) => self.set_focus(Focus::Resume((i + 1).min(nr.saturating_sub(1)))),
            (Focus::Resume(_), Button::Up) => self.set_focus(Focus::Header(1)),
            (Focus::Resume(_), Button::Down) if nl > 0 => self.set_focus(Focus::Library(self.last_library.min(nl - 1))),
            (Focus::Resume(i), Button::A) => {
                if let Some(v) = self.views.get(i) {
                    let id = v.id;
                    self.zoom_from = self.tile_rects.get(&Focus::Resume(i)).copied();
                    self.load_frame(id);
                    self.spawn(move |s| s.begin_resume(id));
                }
            }
            (Focus::Resume(i), Button::X) => {
                if let Some(id) = self.views.get(i).map(|v| v.id) {
                    self.activate(Item::Close(id));
                }
            }
            (Focus::Library(i), Button::Left) => self.set_focus(Focus::Library(i.saturating_sub(1))),
            (Focus::Library(i), Button::Right) => self.set_focus(Focus::Library((i + 1).min(nl.saturating_sub(1)))),
            (Focus::Library(_), Button::Up) => {
                self.set_focus(if nr > 0 { Focus::Resume(self.last_resume.min(nr - 1)) } else { Focus::Header(1) })
            }
            (Focus::Library(i), Button::A) => {
                if let Some(g) = self.games.get(i).cloned() {
                    if let Some(id) = self.session_of(&g) {
                        self.zoom_from = self.tile_rects.get(&Focus::Library(i)).copied();
                        self.load_frame(id);
                    }
                    self.spawn(move |s| s.play(&g));
                }
            }
            (Focus::Library(i), Button::X) => {
                let id = self.games.get(i).and_then(|g| self.session_of(g));
                if let Some(id) = id {
                    self.activate(Item::Close(id));
                }
            }
            _ => {}
        }
    }

    // ---- Pictures ----

    /// Asks for a game's full last frame (read on the loader thread; the UI never waits for it).
    fn load_frame(&mut self, id: u64) {
        let frozen_at = self.views.iter().find(|v| v.id == id).and_then(|v| v.frozen_at_ms);
        if self.frames.get(&id).is_some_and(|(t, _)| *t == frozen_at) {
            return;
        }
        if self.frames_wanted.get(&id) == Some(&frozen_at) {
            return;
        }
        self.frames_wanted.insert(id, frozen_at);
        let _ = self.frame_tx.send(id);
    }

    /// Turns frames the loader finished into textures.
    fn poll_frames(&mut self, ctx: &egui::Context) {
        while let Ok((id, img)) = self.frame_rx.try_recv() {
            let frozen_at = self.frames_wanted.get(&id).copied().flatten();
            let tex = ctx.load_texture(format!("frame-{id}"), img, egui::TextureOptions::LINEAR);
            self.frames.insert(id, (frozen_at, tex));
        }
    }

    fn frame_of(&self, id: u64) -> Option<TextureHandle> {
        self.frames.get(&id).map(|(_, t)| t.clone())
    }

    /// The small picture for a session: its last frame, else the game's banner or hero.
    fn session_pic(&mut self, v: &SessionView) -> Option<Pic> {
        let thumb = shots::thumb_path(v.id);
        let seen = self.shot_seen.entry(v.id).or_insert(v.frozen_at_ms);
        if *seen != v.frozen_at_ms {
            *seen = v.frozen_at_ms;
            self.art.forget(&thumb);
            self.art.forget(&shots::full_path(v.id));
        }
        if thumb.exists()
            && let Some(p) = self.art.get(Some(&thumb))
        {
            return Some(p);
        }
        let (banner, hero) = self.game_of_view(v).map_or((None, None), |g| (g.banner.clone(), g.hero.clone()));
        self.art.get(hero.as_deref()).or_else(|| self.art.get(banner.as_deref()))
    }

    /// The background art for whatever is selected.
    /// The background art for the selection: `Some(None)` when it has none (fade to plain),
    /// `None` while it is still loading (keep what is showing).
    fn wanted_hero(&mut self) -> Option<Option<Pic>> {
        let game = match self.focus {
            Focus::Library(i) => self.games.get(i).cloned(),
            Focus::Resume(i) => {
                let v = self.views.get(i)?.clone();
                match self.game_of_view(&v).cloned() {
                    Some(g) => Some(g),
                    None => {
                        let full = shots::full_path(v.id);
                        if !full.exists() {
                            return Some(None);
                        }
                        let pic = self.art.get(Some(&full));
                        return (pic.is_some() || self.art.done(&full, false)).then_some(pic);
                    }
                }
            }
            Focus::Header(_) => return None,
        };
        let Some(game) = game else { return Some(None) };
        let (path, blur) = match (&game.hero, game.cover.as_ref().or(game.banner.as_ref())) {
            (Some(h), _) => (h.clone(), false),
            (None, Some(c)) => (c.clone(), true),
            (None, None) => return Some(None),
        };
        let pic = if blur { self.art.blurred(Some(&path)) } else { self.art.get(Some(&path)) };
        (pic.is_some() || self.art.done(&path, blur)).then_some(pic)
    }

    fn update_hero(&mut self) {
        let Some(want) = self.wanted_hero() else { return };
        let same = match (&want, &self.hero) {
            (Some(a), Some(b)) => a.tex.id() == b.tex.id(),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.hero_prev = self.hero.take();
            self.hero = want;
            self.hero_since = Instant::now();
        }
    }

    fn update_tint(&mut self, dt: f32) {
        let target = self.hero.as_ref().map_or(ACCENT, |p| p.color);
        let k = 1.0 - (-dt * 4.0).exp();
        for (c, t) in self.tint.iter_mut().zip([target.r(), target.g(), target.b()]) {
            *c += (t as f32 - *c) * k;
        }
    }

    fn tint(&self) -> Color32 {
        Color32::from_rgb(self.tint[0] as u8, self.tint[1] as u8, self.tint[2] as u8)
    }

    // ---- Painting: shared pieces ----

    /// Deep background with slowly drifting lights in the selected game's colour.
    fn ambience(&self, p: &Painter, r: Rect, strength: f32) {
        p.rect_filled(r, 0.0, BG);
        let t = self.t();
        let tint = self.tint();
        let lights = [(0.18, 0.85, 0.55, 0.07, 0.0), (0.82, 0.70, 0.45, 0.05, 2.1), (0.55, 0.20, 0.40, 0.04, 4.2)];
        for (x, y, size, speed, phase) in lights {
            let c = pos2(
                r.left() + r.width() * (x + 0.08 * (t * speed + phase).sin()),
                r.top() + r.height() * (y + 0.06 * (t * speed * 1.3 + phase).cos()),
            );
            let rad = vec2(r.width() * size, r.height() * size * 1.1);
            blob(p, c, rad, with_alpha(tint, 0.20 * strength));
        }
    }

    /// The selected game's art across the top, fading into the background, cross-fading when the
    /// selection changes.
    fn hero_art(&self, p: &Painter, r: Rect, alpha: f32) {
        let area = Rect::from_min_size(r.min, vec2(r.width(), r.height() * 0.78));
        let x = ease_out(self.hero_since.elapsed().as_secs_f32() / 0.5);
        if let Some(prev) = &self.hero_prev {
            let a = alpha * (1.0 - x);
            image_fading(p, &prev.tex, area, [a, a * 0.85, 0.0]);
        }
        if let Some(cur) = &self.hero {
            let a = alpha * x * cur.fade();
            image_fading(p, &cur.tex, area, [a, a * 0.85, 0.0]);
        }
        // Keep text readable: darker on the left and at the top.
        gradient(
            p,
            Rect::from_min_size(r.min, vec2(r.width() * 0.62, r.height())),
            with_alpha(BG, 0.82),
            Color32::TRANSPARENT,
            true,
        );
        gradient(
            p,
            Rect::from_min_size(r.min, vec2(r.width(), r.height() * 0.16)),
            with_alpha(BG, 0.7),
            Color32::TRANSPARENT,
            false,
        );
    }

    fn header(&mut self, ui: &egui::Ui, p: &Painter, r: Rect, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        let top = r.top() + 44.0 * s;
        // Monogram + name.
        let mono = Rect::from_min_size(pos2(r.left() + 96.0 * s, top), vec2(44.0 * s, 44.0 * s));
        glow(p, mono, 12.0 * s, with_alpha(self.tint(), 0.5), 30.0 * s);
        p.rect_filled(mono, 12.0 * s, ACCENT);
        p.text(mono.center(), Align2::CENTER_CENTER, "QS", font(19.0 * s, "bold"), Color32::WHITE);
        p.text(
            pos2(mono.right() + 16.0 * s, mono.center().y),
            Align2::LEFT_CENTER,
            "QS Launcher",
            font(24.0 * s, "semibold"),
            TEXT,
        );

        // Right side: memory, clock, settings, power.
        let mut x = r.right() - 96.0 * s;
        let size = 52.0 * s;
        for (i, glyph) in [(1usize, I_POWER), (0usize, I_SETTINGS)] {
            let rect = Rect::from_min_size(pos2(x - size, top - 4.0 * s), vec2(size, size));
            let focused = self.focus == Focus::Header(i) && self.overlay == Overlay::None;
            let hover = ui.rect_contains_pointer(rect);
            let k = ui.ctx().animate_bool_with_time(Id::unique(("hdr", i)), focused, 0.15);
            if k > 0.0 {
                glow(p, rect, size / 2.0, with_alpha(self.tint(), 0.55 * k), 36.0 * s);
            }
            let fill = Color32::from_white_alpha(if hover { 34 } else { 18 }).lerp_to_gamma(Color32::WHITE, k);
            p.circle_filled(rect.center(), size / 2.0, fill);
            p.text(rect.center(), Align2::CENTER_CENTER, glyph, font(21.0 * s, "icons"), TEXT.lerp_to_gamma(BG, k));
            clicks.push((rect, Click::Focus(Focus::Header(i))));
            x -= size + 14.0 * s;
        }
        x -= 18.0 * s;
        let clock_rect = p.text(pos2(x, top + 22.0 * s), Align2::RIGHT_CENTER, clock(), font(34.0 * s, "light"), TEXT);
        x = clock_rect.left() - 26.0 * s;
        if self.memory.total_phys > 0 {
            let free = self.memory.avail_phys as f64 / self.memory.total_phys as f64;
            let txt = format!("{} free", human_bytes(self.memory.avail_phys));
            let galley = p.layout_no_wrap(txt, font(16.0 * s, "ui"), DIM);
            let pill = Rect::from_min_size(
                pos2(x - galley.size().x - 52.0 * s, top + 22.0 * s - 15.0 * s),
                vec2(galley.size().x + 52.0 * s, 30.0 * s),
            );
            p.rect_filled(pill, 15.0 * s, Color32::from_white_alpha(14));
            // A small bar showing how full RAM is.
            let bar = Rect::from_min_size(pill.min + vec2(14.0 * s, 12.0 * s), vec2(22.0 * s, 6.0 * s));
            p.rect_filled(bar, 3.0 * s, Color32::from_white_alpha(30));
            let used = 1.0 - free as f32;
            let color = if used > 0.85 {
                RED
            } else if used > 0.7 {
                WARN
            } else {
                PAD_A
            };
            p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * used, bar.height())), 3.0 * s, color);
            p.galley(pos2(bar.right() + 8.0 * s, pill.center().y - galley.size().y / 2.0), galley, DIM);
        }
    }

    /// Button hints along the bottom, console style.
    fn hints(&self, p: &Painter, r: Rect, s: f32, hints: &[(Button, &str)], alpha: f32) {
        let mut x = r.left() + 96.0 * s;
        let y = r.bottom() - 52.0 * s;
        for (b, label) in hints {
            let (c, l) = match b {
                Button::A => (PAD_A, "A"),
                Button::B => (PAD_B, "B"),
                Button::X => (PAD_X, "X"),
                Button::Y => (PAD_Y, "Y"),
                _ => (DIM, "="),
            };
            let center = pos2(x + 15.0 * s, y);
            p.circle_filled(center, 15.0 * s, with_alpha(c, alpha));
            p.text(center, Align2::CENTER_CENTER, l, font(15.0 * s, "bold"), with_alpha(Color32::BLACK, alpha * 0.85));
            let tr = p.text(
                pos2(center.x + 24.0 * s, y),
                Align2::LEFT_CENTER,
                *label,
                font(18.0 * s, "ui"),
                with_alpha(TEXT, alpha * 0.9),
            );
            x = tr.right() + 34.0 * s;
        }
    }

    /// The last message, as a pill at the bottom that fades in and out.
    fn toast(&self, p: &Painter, r: Rect, s: f32) {
        let Some((msg, age)) = self.shell.status() else { return };
        let a = (age / 0.2).min(1.0) * ((5.0 - age) / 0.4).clamp(0.0, 1.0);
        let galley = p.layout_no_wrap(msg, font(19.0 * s, "ui"), TEXT);
        let size = galley.size() + vec2(48.0 * s, 24.0 * s);
        let rect = Rect::from_center_size(pos2(r.center().x, r.bottom() - 120.0 * s + (1.0 - a) * 16.0 * s), size);
        glow(p, rect, size.y / 2.0, with_alpha(Color32::BLACK, 0.6 * a), 30.0 * s);
        p.rect_filled(rect, size.y / 2.0, with_alpha(Color32::from_rgb(32, 37, 52), a));
        p.rect_stroke(rect, size.y / 2.0, Stroke::new(1.0, with_alpha(WARN, 0.6 * a)), StrokeKind::Inside);
        p.galley(rect.center() - galley.size() / 2.0, galley, with_alpha(TEXT, a));
    }

    // ---- Painting: Home ----

    #[allow(clippy::too_many_arguments)]
    fn tile(
        &mut self,
        ui: &egui::Ui,
        p: &Painter,
        key: Focus,
        rect: Rect,
        pic: Option<Pic>,
        title: &str,
        appear: f32,
        clicks: &mut Vec<(Rect, Click)>,
    ) -> Rect {
        let s = rect.height() / 280.0;
        let focused = self.focus == key && self.overlay == Overlay::None;
        let k = ui.ctx().animate_bool_with_time(Id::unique(("tile", format!("{key:?}"))), focused, 0.18);
        let k = ease_out(k);
        let rect = rect.translate(vec2(0.0, (1.0 - appear) * 40.0 * s));
        let r = Rect::from_center_size(rect.center(), rect.size() * (1.0 + 0.07 * k));
        let radius = 14.0 * s.max(0.7);
        let color = pic.as_ref().map_or_else(|| title_color(title), |p| p.color);
        if k > 0.0 {
            glow(p, r, radius, with_alpha(color, 0.65 * k * appear), 70.0 * s.max(0.7));
        }
        // Shadow under every tile.
        glow(p, r.translate(vec2(0.0, 6.0)), radius, with_alpha(Color32::BLACK, 0.45 * appear), 24.0);
        match &pic {
            Some(pic) => {
                p.rect_filled(r, radius, with_alpha(CARD, appear));
                image(p, &pic.tex, r, radius, with_alpha(Color32::WHITE, appear * pic.fade()));
            }
            None => {
                let top = with_alpha(color, appear);
                let bottom = with_alpha(color.lerp_to_gamma(BG, 0.7), appear);
                p.rect_filled(r, radius, bottom);
                gradient(p, r.shrink(radius * 0.3), top.gamma_multiply(0.6), Color32::TRANSPARENT, false);
                let galley = p.layout(title.to_string(), font(24.0 * s.max(0.8), "bold"), TEXT, r.width() - 28.0);
                p.galley(r.center() - galley.size() / 2.0, galley, with_alpha(TEXT, appear));
            }
        }
        // Unselected tiles sit back a little.
        if k < 1.0 {
            p.rect_filled(r, radius, with_alpha(Color32::BLACK, 0.28 * (1.0 - k) * appear));
        }
        if k > 0.0 {
            // A light sweep across the tile right after it is selected.
            let sweep = self.focus_since.elapsed().as_secs_f32() / 0.7;
            if focused && sweep < 1.0 {
                let x = r.left() - r.width() * 0.5 + (r.width() * 2.0) * ease_out(sweep);
                let band =
                    Rect::from_min_max(pos2(x - r.width() * 0.25, r.top()), pos2(x + r.width() * 0.25, r.bottom()));
                let clip = p.with_clip_rect(r.shrink(1.0));
                gradient(
                    &clip,
                    Rect::from_min_max(band.min, pos2(band.center().x, band.bottom())),
                    Color32::TRANSPARENT,
                    Color32::from_white_alpha(40),
                    true,
                );
                gradient(
                    &clip,
                    Rect::from_min_max(pos2(band.center().x, band.top()), band.max),
                    Color32::from_white_alpha(40),
                    Color32::TRANSPARENT,
                    true,
                );
            }
            p.rect_stroke(r, radius, Stroke::new(3.0 * s.max(0.8), with_alpha(Color32::WHITE, k)), StrokeKind::Outside);
        }
        self.tile_rects.insert(key, r);
        clicks.push((r, Click::Focus(key)));
        r
    }

    /// Where a row should scroll so the selected tile stays in view.
    fn row_offset(ui: &egui::Ui, id: &str, sel: usize, tile_w: f32, gap: f32, view_w: f32, count: usize) -> f32 {
        let total = count as f32 * (tile_w + gap) - gap;
        let max = (total - view_w).max(0.0);
        let target = (sel as f32 * (tile_w + gap) - view_w * 0.25).clamp(0.0, max);
        ui.ctx().animate_value_with_time(Id::unique(("row", id)), target, 0.25)
    }

    fn home(&mut self, ui: &egui::Ui, p: &Painter, r: Rect, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        let appear_t = self.mode_since.elapsed().as_secs_f32();
        let overlay_k = ui.ctx().animate_bool_with_time(Id::unique("overlay"), self.overlay != Overlay::None, 0.2);
        self.ambience(p, r, 1.0);
        self.hero_art(p, r, 1.0 - 0.3 * overlay_k);
        self.header(ui, p, r, s, clicks);

        let left = r.left() + 96.0 * s;
        let view_w = r.width() - 2.0 * 96.0 * s;
        let has_resume = !self.views.is_empty();
        let (rw, rh, cw, ch, gap) = (360.0 * s, 203.0 * s, 180.0 * s, 270.0 * s, 22.0 * s);
        let resume_label_y = 530.0 * s;
        let lib_label_y = if has_resume { 820.0 * s } else { resume_label_y };
        let lib_bottom = lib_label_y + 36.0 * s + ch;
        let shift_target =
            if matches!(self.focus, Focus::Library(_)) { (lib_bottom - 1000.0 * s).max(0.0) } else { 0.0 };
        let shift = ui.ctx().animate_value_with_time(Id::unique("shift"), shift_target, 0.3);
        let y0 = r.top() - shift;

        // The selected game: logo or name, and what state it's in.
        self.info(p, pos2(left, y0 + 220.0 * s), s);

        let row_label = |p: &Painter, y: f32, text: &str, a: f32| {
            p.text(pos2(left, y0 + y), Align2::LEFT_TOP, text, font(21.0 * s, "semibold"), with_alpha(TEXT, a));
        };

        if has_resume {
            row_label(p, resume_label_y, "Quick Resume", 1.0);
            let sel = match self.focus {
                Focus::Resume(i) => i,
                _ => self.last_resume,
            };
            let off = Self::row_offset(ui, "resume", sel, rw, gap, view_w, self.views.len());
            let clip = p.with_clip_rect(Rect::from_min_max(pos2(r.left(), r.top()), pos2(r.right(), r.bottom())));
            for (i, v) in self.views.clone().iter().enumerate() {
                let x = left + i as f32 * (rw + gap) - off;
                if x > r.right() || x + rw < r.left() {
                    continue;
                }
                let appear = ease_out((appear_t - 0.05 - i as f32 * 0.04) / 0.35);
                let rect = Rect::from_min_size(pos2(x, y0 + resume_label_y + 36.0 * s), vec2(rw, rh));
                let pic = self.session_pic(v);
                let tr = self.tile(ui, &clip, Focus::Resume(i), rect, pic, &v.title, appear, clicks);
                // Title and state over the bottom of the card.
                let shade = Rect::from_min_max(pos2(tr.left(), tr.bottom() - tr.height() * 0.45), tr.max);
                gradient(&clip, shade, Color32::TRANSPARENT, with_alpha(Color32::BLACK, 0.75 * appear), false);
                clip.text(
                    pos2(tr.left() + 16.0 * s, tr.bottom() - 40.0 * s),
                    Align2::LEFT_BOTTOM,
                    &v.title,
                    font(19.0 * s, "semibold"),
                    with_alpha(TEXT, appear),
                );
                let (label, color) = match v.frozen_at_ms {
                    None => ("PLAYING".to_string(), PAD_A),
                    Some(t) => (format!("PAUSED  {}", ago(t).to_uppercase()), WARN),
                };
                let dot = pos2(tr.left() + 22.0 * s, tr.bottom() - 22.0 * s);
                let pulse = 0.6 + 0.4 * (self.t() * 3.0).sin().abs();
                clip.circle_filled(dot, 4.5 * s, with_alpha(color, appear * pulse));
                clip.text(
                    dot + vec2(12.0 * s, 0.0),
                    Align2::LEFT_CENTER,
                    label,
                    font(13.0 * s, "semibold"),
                    with_alpha(color, appear),
                );
            }
        }

        row_label(p, lib_label_y, "Library", 1.0);
        if self.games.is_empty() {
            p.text(
                pos2(left, y0 + lib_label_y + 44.0 * s),
                Align2::LEFT_TOP,
                "No games found. Install games with Steam, Epic or GOG, or add them in Settings.",
                font(19.0 * s, "ui"),
                DIM,
            );
        }
        let sel = match self.focus {
            Focus::Library(i) => i,
            _ => self.last_library,
        };
        let off = Self::row_offset(ui, "library", sel, cw, gap, view_w, self.games.len());
        let base = if has_resume { 0.12 } else { 0.05 };
        for (i, g) in self.games.clone().iter().enumerate() {
            let x = left + i as f32 * (cw + gap) - off;
            if x > r.right() || x + cw < r.left() {
                continue;
            }
            let appear = ease_out((appear_t - base - i as f32 * 0.035) / 0.35);
            let rect = Rect::from_min_size(pos2(x, y0 + lib_label_y + 36.0 * s), vec2(cw, ch));
            let pic = self.art.get(g.cover.as_deref());
            self.tile(ui, p, Focus::Library(i), rect, pic, &g.title, appear, clicks);
        }

        // Bottom: hints.
        gradient(
            p,
            Rect::from_min_max(pos2(r.left(), r.bottom() - 130.0 * s), r.max),
            Color32::TRANSPARENT,
            with_alpha(BG, 0.9),
            false,
        );
        let hints: Vec<(Button, &str)> = match self.focus {
            Focus::Header(_) => vec![(Button::A, "Open"), (Button::B, "Power")],
            Focus::Resume(_) => {
                vec![(Button::A, "Resume"), (Button::X, "Close game"), (Button::Y, "Settings"), (Button::B, "Power")]
            }
            Focus::Library(i) => {
                let running = self.games.get(i).and_then(|g| self.shell_session_cached(g)).is_some();
                if running {
                    vec![
                        (Button::A, "Resume"),
                        (Button::X, "Close game"),
                        (Button::Y, "Settings"),
                        (Button::B, "Power"),
                    ]
                } else {
                    vec![(Button::A, "Play"), (Button::Y, "Settings"), (Button::B, "Power")]
                }
            }
        };
        self.hints(p, r, s, &hints, 1.0 - overlay_k);

        if overlay_k > 0.0 {
            p.rect_filled(r, 0.0, with_alpha(Color32::BLACK, 0.55 * overlay_k));
        }
    }

    /// The session (by library id) without touching the core lock.
    fn shell_session_cached(&self, g: &Game) -> Option<u64> {
        self.views.iter().find(|v| v.game.as_deref() == Some(g.id.as_str())).map(|v| v.id)
    }

    /// Logo (or name) and state of the selected game, over the hero art.
    fn info(&mut self, p: &Painter, at: Pos2, s: f32) {
        let (game, view) = match self.focus {
            Focus::Library(i) => {
                let g = self.games.get(i).cloned();
                let v = g
                    .as_ref()
                    .and_then(|g| self.views.iter().find(|v| v.game.as_deref() == Some(g.id.as_str())).cloned());
                (g, v)
            }
            Focus::Resume(i) => {
                let v = self.views.get(i).cloned();
                (v.as_ref().and_then(|v| self.game_of_view(v).cloned()), v)
            }
            Focus::Header(_) => return,
        };
        let title = game.as_ref().map(|g| g.title.clone()).or_else(|| view.as_ref().map(|v| v.title.clone()));
        let Some(title) = title else { return };
        let k = ease_out(self.focus_since.elapsed().as_secs_f32() / 0.35);
        let at = at + vec2((1.0 - k) * -24.0 * s, 0.0);
        let logo = game.as_ref().and_then(|g| self.art.get(g.logo.as_deref()));
        let mut y = at.y;
        match logo {
            Some(logo) => {
                let size = tex_size(&logo.tex);
                let scale = (520.0 * s / size.x).min(170.0 * s / size.y);
                let rect = Rect::from_min_size(pos2(at.x, at.y + 170.0 * s - size.y * scale), size * scale);
                p.image(
                    logo.tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    with_alpha(Color32::WHITE, k * logo.fade()),
                );
                y += 186.0 * s;
            }
            None => {
                let galley = p.layout(title.clone(), font(62.0 * s, "bold"), TEXT, 900.0 * s);
                let h = galley.size().y;
                p.galley(pos2(at.x, at.y + 170.0 * s - h), galley, with_alpha(TEXT, k));
                y += 186.0 * s;
            }
        }
        let mut chips: Vec<(String, Color32)> = Vec::new();
        if let Some(g) = &game {
            chips.push((g.source.label().to_string(), DIM));
        }
        match &view {
            Some(v) => match v.frozen_at_ms {
                None => chips.push(("Playing".into(), PAD_A)),
                Some(t) => {
                    chips.push((format!("Paused {}", ago(t)), WARN));
                    if v.evicted && v.bytes_evicted > 0 {
                        chips.push((format!("{} on disk", human_bytes(v.bytes_evicted)), DIM));
                    }
                }
            },
            None => chips.push(("Ready to play".into(), DIM)),
        }
        let mut x = at.x;
        for (text, color) in chips {
            let galley = p.layout_no_wrap(text, font(16.0 * s, "semibold"), color);
            let rect = Rect::from_min_size(pos2(x, y), galley.size() + vec2(24.0 * s, 12.0 * s));
            p.rect_filled(rect, rect.height() / 2.0, with_alpha(Color32::from_white_alpha(20), k));
            p.galley(rect.min + vec2(12.0 * s, 6.0 * s), galley, with_alpha(color, k));
            x = rect.right() + 10.0 * s;
        }
    }

    // ---- Painting: menus ----

    /// A vertical list of items with icons; returns the rows for clicking.
    #[allow(clippy::too_many_arguments)]
    fn menu(
        &self,
        p: &Painter,
        top_left: Pos2,
        width: f32,
        s: f32,
        items: &[Item],
        alpha: f32,
        clicks: &mut Vec<(Rect, Click)>,
    ) -> f32 {
        let mut y = top_left.y;
        for (i, item) in items.iter().enumerate() {
            let (glyph, text, sub) = self.item_label(item);
            let h = if sub.is_some() { 70.0 } else { 58.0 } * s;
            let row = Rect::from_min_size(pos2(top_left.x, y), vec2(width, h));
            let selected = i == self.sel;
            let danger = self.is_armed(item);
            if selected {
                let c = if danger { RED } else { ACCENT };
                glow(p, row, 14.0 * s, with_alpha(c, 0.45 * alpha), 34.0 * s);
                p.rect_filled(row, 14.0 * s, with_alpha(c, alpha));
            }
            let fg = if selected { Color32::WHITE } else { TEXT };
            p.text(
                pos2(row.left() + 26.0 * s, row.center().y),
                Align2::CENTER_CENTER,
                glyph,
                font(20.0 * s, "icons"),
                with_alpha(fg, alpha),
            );
            match &sub {
                Some(sub) => {
                    p.text(
                        pos2(row.left() + 54.0 * s, row.center().y - 11.0 * s),
                        Align2::LEFT_CENTER,
                        &text,
                        font(19.0 * s, "semibold"),
                        with_alpha(fg, alpha),
                    );
                    let sc = if selected { Color32::from_white_alpha(200) } else { DIM };
                    p.text(
                        pos2(row.left() + 54.0 * s, row.center().y + 13.0 * s),
                        Align2::LEFT_CENTER,
                        sub,
                        font(15.0 * s, "ui"),
                        with_alpha(sc, alpha),
                    );
                }
                None => {
                    p.text(
                        pos2(row.left() + 54.0 * s, row.center().y),
                        Align2::LEFT_CENTER,
                        &text,
                        font(19.0 * s, "semibold"),
                        with_alpha(fg, alpha),
                    );
                }
            }
            clicks.push((row, Click::Menu(i)));
            y += h + 6.0 * s;
        }
        y
    }

    fn overlay_card(&self, ui: &egui::Ui, p: &Painter, r: Rect, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        if self.overlay == Overlay::None {
            return;
        }
        let k = ease_out(self.overlay_since.elapsed().as_secs_f32() / 0.22);
        let _ = ui;
        clicks.push((r, Click::Dismiss));
        let items = self.overlay_items();
        let (title, width, anchor) = match self.overlay {
            Overlay::Power => ("Power", 440.0 * s, pos2(r.right() - 96.0 * s - 440.0 * s, r.top() + 112.0 * s)),
            _ => ("Settings", 640.0 * s, pos2(r.center().x - 320.0 * s, r.top() + 200.0 * s)),
        };
        let rows_h: f32 =
            items.iter().map(|i| if self.item_label(i).2.is_some() { 76.0 } else { 64.0 }).sum::<f32>() * s;
        let card = Rect::from_min_size(anchor + vec2(0.0, (1.0 - k) * -14.0 * s), vec2(width, rows_h + 96.0 * s));
        glow(p, card, 22.0 * s, with_alpha(Color32::BLACK, 0.7 * k), 60.0 * s);
        glow(p, card, 22.0 * s, with_alpha(self.tint(), 0.25 * k), 80.0 * s);
        p.rect_filled(card, 22.0 * s, with_alpha(GLASS, k));
        p.rect_stroke(
            card,
            22.0 * s,
            Stroke::new(1.0, Color32::from_white_alpha((22.0 * k) as u8)),
            StrokeKind::Inside,
        );
        p.text(
            card.min + vec2(28.0 * s, 26.0 * s),
            Align2::LEFT_TOP,
            title,
            font(26.0 * s, "bold"),
            with_alpha(TEXT, k),
        );
        // The card itself shouldn't dismiss: register it after the full-screen dismiss area.
        clicks.push((card, Click::Backdrop));
        self.menu(p, card.min + vec2(16.0 * s, 76.0 * s), width - 32.0 * s, s, &items, k, clicks);
        self.hints(p, r, s, &[(Button::A, "Select"), (Button::B, "Back")], k);
    }

    // ---- Painting: panel and resume ----

    #[allow(clippy::too_many_arguments)]
    fn panel(&mut self, ui: &egui::Ui, p: &Painter, r: Rect, s: f32, id: u64, k: f32, clicks: &mut Vec<(Rect, Click)>) {
        let panel_w = (r.width() * 0.30).max(480.0 * s);
        let blur = self.art.blurred(Some(&shots::full_path(id)));
        p.rect_filled(r, 0.0, BG);
        if let Some(b) = &blur {
            image(p, &b.tex, r, 0.0, with_alpha(Color32::WHITE, 0.85 * b.fade()));
            p.rect_filled(r, 0.0, with_alpha(BG, 0.35));
        }
        let fr = {
            let scale = 1.0 - 0.10 * k;
            let size = r.size() * scale;
            let center = r.center() - vec2(panel_w * 0.5 * k, 0.0);
            Rect::from_center_size(center, size)
        };
        let radius = 22.0 * k;
        glow(p, fr, radius, with_alpha(Color32::BLACK, 0.75 * k), 70.0);
        match self.frame_of(id) {
            Some(tex) => image(p, &tex, fr, radius, Color32::WHITE),
            None => {
                let v = self.views.iter().find(|v| v.id == id).cloned();
                match v.and_then(|v| self.session_pic(&v)) {
                    Some(pic) => image(p, &pic.tex, fr, radius, Color32::WHITE),
                    None => {
                        p.rect_filled(fr, radius, CARD);
                    }
                }
            }
        }
        p.rect_filled(fr, radius, with_alpha(Color32::BLACK, 0.22 * k));
        clicks.push((fr, Click::Backdrop));

        // The panel slides in from the right.
        let x = r.right() - panel_w * k;
        let pr = Rect::from_min_size(pos2(x, r.top()), vec2(panel_w, r.height()));
        glow(p, pr, 0.0, with_alpha(Color32::BLACK, 0.6 * k), 50.0);
        p.rect_filled(pr, 0.0, GLASS);
        gradient(p, pr, with_alpha(self.tint(), 0.10), Color32::TRANSPARENT, false);
        p.line_segment([pr.left_top(), pr.left_bottom()], Stroke::new(1.5, with_alpha(self.tint(), 0.7)));
        clicks.push((pr, Click::Dismiss));

        let pad = 34.0 * s;
        let mut y = pr.top() + 44.0 * s;
        // Clock and memory at the top of the panel.
        p.text(pos2(pr.right() - pad, y + 16.0 * s), Align2::RIGHT_CENTER, clock(), font(30.0 * s, "light"), TEXT);
        if self.memory.total_phys > 0 {
            p.text(
                pos2(pr.left() + pad, y + 16.0 * s),
                Align2::LEFT_CENTER,
                format!("{} free", human_bytes(self.memory.avail_phys)),
                font(16.0 * s, "ui"),
                DIM,
            );
        }
        y += 72.0 * s;
        let pulse = 0.55 + 0.45 * (self.t() * 2.5).sin().abs();
        p.circle_filled(pos2(pr.left() + pad + 5.0 * s, y + 9.0 * s), 5.0 * s, with_alpha(WARN, pulse));
        p.text(
            pos2(pr.left() + pad + 18.0 * s, y + 9.0 * s),
            Align2::LEFT_CENTER,
            "PAUSED",
            font(14.0 * s, "bold"),
            WARN,
        );
        y += 30.0 * s;
        let game = self.views.iter().find(|v| v.id == id).and_then(|v| self.game_of_view(v)).cloned();
        let logo = game.as_ref().and_then(|g| self.art.get(g.logo.as_deref()));
        match logo {
            Some(logo) => {
                let size = tex_size(&logo.tex);
                let scale = ((panel_w - 2.0 * pad) / size.x).min(110.0 * s / size.y);
                let rect = Rect::from_min_size(pos2(pr.left() + pad, y), size * scale);
                p.image(
                    logo.tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    with_alpha(Color32::WHITE, logo.fade()),
                );
                y = rect.bottom() + 26.0 * s;
            }
            None => {
                let galley = p.layout(self.title_of(id), font(34.0 * s, "bold"), TEXT, panel_w - 2.0 * pad);
                let h = galley.size().y;
                p.galley(pos2(pr.left() + pad, y), galley, TEXT);
                y += h + 26.0 * s;
            }
        }
        let items = self.panel_items(id);
        self.menu(p, pos2(pr.left() + pad - 12.0 * s, y), panel_w - 2.0 * pad + 24.0 * s, s, &items, 1.0, clicks);
        let hint_area = Rect::from_min_max(pos2(pr.left() - 62.0 * s, r.top()), r.max);
        self.hints(p, hint_area, s, &[(Button::A, "Select"), (Button::B, "Back to game")], k);
        let _ = ui;
    }

    /// Zooming from a tile into the game's last frame, held until the game is back.
    fn resuming(&mut self, p: &Painter, r: Rect, s: f32, id: u64) {
        let t = self.mode_since.elapsed().as_secs_f32();
        let z = ease_in_out(t / ZOOM_T);
        let from = self.zoom_from.unwrap_or_else(|| Rect::from_center_size(r.center(), r.size() * 0.55));
        let fr = lerp_rect(from, r, z);
        self.ambience(p, r, 1.0 - z);
        self.hero_art(p, r, 1.0 - z);
        p.rect_filled(r, 0.0, with_alpha(BG, z));
        let radius = 14.0 * s * (1.0 - z);
        glow(p, fr, radius, with_alpha(self.tint(), 0.6 * (1.0 - z)), 90.0 * s);
        let tex = self.frame_of(id).or_else(|| {
            let v = self.views.iter().find(|v| v.id == id).cloned()?;
            self.session_pic(&v).map(|p| p.tex)
        });
        match tex {
            Some(tex) => image(p, &tex, fr, radius, Color32::WHITE),
            None => {
                p.rect_filled(fr, radius, CARD);
            }
        }
        // Still waking up after the zoom: say so, quietly.
        let wait = (t - ZOOM_T - 0.4).max(0.0);
        if wait > 0.0 && !self.shell.resume_done() {
            let a = (wait / 0.3).min(1.0);
            let pill =
                Rect::from_min_size(pos2(r.right() - 330.0 * s, r.bottom() - 96.0 * s), vec2(270.0 * s, 52.0 * s));
            p.rect_filled(pill, 26.0 * s, with_alpha(GLASS, a));
            spinner(p, pos2(pill.left() + 30.0 * s, pill.center().y), 11.0 * s, self.t(), with_alpha(ACCENT, a));
            p.text(
                pos2(pill.left() + 54.0 * s, pill.center().y),
                Align2::LEFT_CENTER,
                format!("Resuming {}", self.title_of(id)),
                font(17.0 * s, "semibold"),
                with_alpha(TEXT, a),
            );
        }
    }

    fn launching(&mut self, p: &Painter, r: Rect, s: f32, game_id: &str, title: &str) {
        let game = self.games.iter().find(|g| g.id == game_id).cloned();
        self.ambience(p, r, 1.0);
        let hero = game.as_ref().and_then(|g| {
            if g.hero.is_some() { self.art.get(g.hero.as_deref()) } else { self.art.blurred(g.cover.as_deref()) }
        });
        if let Some(h) = hero {
            image(p, &h.tex, r, 0.0, with_alpha(Color32::WHITE, 0.55 * h.fade()));
        }
        gradient(p, r, with_alpha(BG, 0.2), with_alpha(BG, 0.95), false);
        let t = self.mode_since.elapsed().as_secs_f32();
        let k = ease_out(t / 0.4);
        let c = r.center() + vec2(0.0, (1.0 - k) * 20.0 * s);
        let logo = game.as_ref().and_then(|g| self.art.get(g.logo.as_deref()));
        match logo {
            Some(logo) => {
                let size = tex_size(&logo.tex);
                let scale = (600.0 * s / size.x).min(220.0 * s / size.y);
                let rect = Rect::from_center_size(c - vec2(0.0, 60.0 * s), size * scale);
                p.image(
                    logo.tex.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    with_alpha(Color32::WHITE, k * logo.fade()),
                );
            }
            None => {
                p.text(
                    c - vec2(0.0, 60.0 * s),
                    Align2::CENTER_CENTER,
                    title,
                    font(54.0 * s, "bold"),
                    with_alpha(TEXT, k),
                );
            }
        }
        spinner(p, c + vec2(0.0, 90.0 * s), 20.0 * s, self.t(), with_alpha(self.tint(), k));
        p.text(
            c + vec2(0.0, 140.0 * s),
            Align2::CENTER_CENTER,
            "Starting",
            font(20.0 * s, "semibold"),
            with_alpha(TEXT, k),
        );
        p.text(
            c + vec2(0.0, 170.0 * s),
            Align2::CENTER_CENTER,
            "QS Launcher steps aside when the game opens. Store asking for something? X shows it, Guide comes back.",
            font(16.0 * s, "ui"),
            with_alpha(DIM, k),
        );
        self.hints(p, r, s, &[(Button::X, "Show store window"), (Button::B, "Cancel")], k);
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.027, 0.035, 0.059, 1.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        if ctx.input(|i| i.viewport().close_requested()) {
            // Alt+F4 steps aside; the launcher keeps running for Guide.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.shell.step_aside();
        }
        self.art.poll(&ctx);
        self.poll_frames(&ctx);
        if let Ok(core) = self.shell.core.try_lock() {
            let mut views = core.views();
            // Running games first, then the most recently paused.
            views.sort_by_key(|v| std::cmp::Reverse(v.frozen_at_ms.map_or(u64::MAX, |t| t)));
            self.views = views;
            self.memory = core.memory;
            self.boot_into_launcher = core.settings.boot_into_launcher;
            self.backdrop = core.settings.launcher_backdrop;
        }
        if let Ok(g) = self.shell.games.try_lock() {
            self.games = g.clone();
        }
        // Library names instead of window titles ("BeamNG.drive", not "BeamNG.drive - 0.40 - ...").
        for v in &mut self.views {
            let known = match &v.game {
                Some(id) => self.games.iter().find(|g| &g.id == id),
                None => qs_library::game_for_exe(&self.games, &v.exe),
            };
            match known {
                Some(g) => {
                    v.title = g.title.clone();
                    v.game = Some(g.id.clone());
                }
                None => {
                    if let Some((name, _)) = v.title.split_once(" - ") {
                        v.title = name.trim().to_string();
                    }
                }
            }
        }

        self.follow_focus();
        // Frames for whatever a press of A would zoom into, ready before it's pressed.
        let pre = match self.focus {
            Focus::Resume(i) => self.views.get(i).map(|v| v.id),
            Focus::Library(i) => self.games.get(i).and_then(|g| self.session_of(g)),
            Focus::Header(_) => None,
        };
        if let Some(id) = pre
            && self.mode == Mode::Home
        {
            self.load_frame(id);
        }

        let mode = self.shell.mode();
        if mode != self.mode {
            let was = std::mem::replace(&mut self.mode, mode.clone());
            self.mode_since = Instant::now();
            self.sel = 0;
            self.armed = None;
            self.finishing = false;
            match &mode {
                Mode::Home => {
                    self.overlay = Overlay::None;
                    if !matches!(was, Mode::Home) {
                        let f = if self.views.is_empty() { Focus::Library(0) } else { Focus::Resume(0) };
                        self.set_focus(f);
                        self.focus_since = Instant::now();
                    }
                }
                Mode::Panel { id } => {
                    let id = *id;
                    self.load_frame(id);
                }
                Mode::Resuming { from_panel: true, .. } => {
                    // Continue from the open panel: run the panel animation backwards.
                    self.mode_since = Instant::now();
                }
                _ => {}
            }
        }
        // Left Home for another window (Alt+Tab): nothing to do but notice.
        self.had_focus = ctx.input(|i| i.viewport().focused).unwrap_or(true);

        let nr = self.views.len();
        let nl = self.games.len();
        match self.focus {
            Focus::Resume(i) if nr == 0 => self.set_focus(Focus::Library(i.min(nl.saturating_sub(1)))),
            Focus::Resume(i) if i >= nr => self.set_focus(Focus::Resume(nr - 1)),
            Focus::Library(i) if nl > 0 && i >= nl => self.set_focus(Focus::Library(nl - 1)),
            _ => {}
        }

        // Presses from before the screen changed (or held up while something was busy) were
        // meant for something else: drop them rather than act on them now.
        let since = self.shell.mode_at();
        let mut buttons: Vec<Button> = self
            .input
            .try_iter()
            .filter(|(_, at)| *at >= since && at.elapsed() < STALE_PRESS)
            .map(|(b, _)| b)
            .collect();
        buttons.extend(self.keyboard(&ctx));
        // Like a console: no mouse pointer while the controller is in use; moving the mouse brings it back.
        if !buttons.is_empty() {
            self.hide_cursor = true;
        }
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed()) {
            self.hide_cursor = false;
        }
        if self.hide_cursor {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        for b in buttons {
            self.on_button(b);
        }

        self.update_hero();
        self.update_tint(dt);

        let r = ui.max_rect();
        let s = (r.height() / 1080.0).min(r.width() / 1920.0).max(0.5);
        let p = ui.painter().clone();
        let mut clicks: Vec<(Rect, Click)> = Vec::new();
        self.tile_rects.clear();
        match self.mode.clone() {
            Mode::Home | Mode::Away => {
                self.home(ui, &p, r, s, &mut clicks);
                self.overlay_card(ui, &p, r, s, &mut clicks);
            }
            Mode::Panel { id } => {
                let k = ease_out(self.mode_since.elapsed().as_secs_f32() / PANEL_T);
                self.panel(ui, &p, r, s, id, k, &mut clicks);
            }
            Mode::Resuming { id, from_panel: true } => {
                let k = 1.0 - ease_out(self.mode_since.elapsed().as_secs_f32() / (PANEL_T * 0.8));
                let mut ignore = Vec::new();
                self.panel(ui, &p, r, s, id, k, &mut ignore);
                if k <= 0.0 && self.shell.resume_done() && !self.finishing {
                    self.finishing = true;
                    let sh = self.shell.clone();
                    std::thread::spawn(move || sh.finish_resume());
                }
            }
            Mode::Resuming { id, from_panel: false } => {
                self.resuming(&p, r, s, id);
                let t = self.mode_since.elapsed().as_secs_f32();
                if t >= ZOOM_T && self.shell.resume_done() && !self.finishing {
                    self.finishing = true;
                    let sh = self.shell.clone();
                    std::thread::spawn(move || sh.finish_resume());
                }
            }
            Mode::Launching { game, title } => self.launching(&p, r, s, &game, &title),
        }
        self.toast(&p, r, s);

        // Mouse: the last registered area under the pointer wins.
        let resp = ui.interact(r, Id::unique("canvas"), Sense::click());
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some((_, click)) = clicks.iter().rev().find(|(rect, _)| rect.contains(pos))
        {
            match click {
                Click::Focus(f) => {
                    let f = *f;
                    if self.focus == f || matches!(f, Focus::Header(_)) {
                        self.set_focus(f);
                        self.on_button(Button::A);
                    } else {
                        self.set_focus(f);
                    }
                }
                Click::Menu(i) => {
                    self.sel = *i;
                    self.on_button(Button::A);
                }
                Click::Backdrop => {
                    if let Mode::Panel { id } = self.mode {
                        self.spawn(move |s| s.back_to_game(id));
                    }
                }
                Click::Dismiss => {
                    if self.overlay != Overlay::None {
                        self.overlay = Overlay::None;
                    }
                }
            }
        }

        if self.mode != Mode::Away {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}

fn register_key(mgr: &Option<GlobalHotKeyManager>, text: &str, id: &AtomicU32) -> bool {
    match HotKey::from_str(text) {
        Ok(hk) if mgr.as_ref().is_some_and(|m| m.register(hk).is_ok()) => {
            id.store(hk.id(), Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

/// Segoe UI Variable for text, Segoe Fluent Icons for icons (both ship with Windows 11; older
/// Segoe fonts are the fallback). Every family is defined even if a file is missing.
fn fonts(ctx: &egui::Context) {
    let mut defs = egui::FontDefinitions::default();
    let read = |file: &str| std::fs::read(format!(r"C:\Windows\Fonts\{file}")).ok();
    let mut add = |name: &str, files: &[&str]| -> bool {
        match files.iter().find_map(|f| read(f)) {
            Some(bytes) => {
                defs.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
                true
            }
            None => false,
        }
    };
    let has_ui = add("ui", &["SegUIVar.ttf", "segoeui.ttf"]);
    let has_bold = add("bold", &["segoeuib.ttf"]);
    let has_semi = add("semibold", &["seguisb.ttf"]);
    let has_light = add("light", &["segoeuil.ttf", "segoeuisl.ttf"]);
    let has_icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let base = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let with = |first: Option<&str>| -> Vec<String> {
        let mut v: Vec<String> = first.map(|f| vec![f.to_string()]).unwrap_or_default();
        if has_ui {
            v.push("ui".into());
        }
        v.extend(base.iter().cloned());
        v
    };
    defs.families.insert(FontFamily::Proportional, with(None));
    defs.families.insert(FontFamily::Name("ui".into()), with(None));
    defs.families.insert(FontFamily::Name("bold".into()), with(has_bold.then_some("bold")));
    defs.families.insert(
        FontFamily::Name("semibold".into()),
        with(if has_semi {
            Some("semibold")
        } else if has_bold {
            Some("bold")
        } else {
            None
        }),
    );
    defs.families.insert(FontFamily::Name("light".into()), with(has_light.then_some("light")));
    defs.families.insert(FontFamily::Name("icons".into()), with(has_icons.then_some("icons")));
    ctx.set_fonts(defs);
}

pub fn run() {
    qs_engine::log_panics();
    // Never leave the taskbar hidden behind a crash.
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        desktop::set_taskbar_visible(true);
        prev(info);
    }));
    if !instance::single(r"Local\QS-Launcher-app") {
        // Already running: bring it up.
        if let Ok(f) = pipe::connect(&pipe::name(), Duration::from_secs(2)) {
            let mut c = Conn::new(f);
            let _ = c.send(&Request::Show);
            let _ = c.recv::<Reply>();
        }
        return;
    }
    // The QuickSwitch tray app may be running the engine: it hands over and exits.
    if !instance::claim(Duration::from_secs(8)) {
        eprintln!("QuickSwitch didn't hand over the engine");
        return;
    }
    let core = match qs_engine::Core::new() {
        Ok(c) => Arc::new(Mutex::new(c)),
        Err(e) => {
            eprintln!("QS Launcher couldn't start: {e}");
            return;
        }
    };
    let settings = core.lock().unwrap().settings.clone();
    let _ = autostart::apply(&settings);
    qs_engine::setup_notifications();
    let shell = Shell::new(core.clone(), repaint);

    let s = shell.clone();
    let s2 = shell.clone();
    server::spawn(
        core.clone(),
        Hooks {
            show: Box::new(move || s.show_home()),
            handover: Box::new(move || {
                s2.restore_desktop();
                std::process::exit(0)
            }),
        },
    );
    qs_engine::start_background(core.clone(), repaint);

    // Console mode: keep the taskbar hidden (Explorer brings it back now and then).
    let s = shell.clone();
    std::thread::Builder::new()
        .name("console".into())
        .spawn(move || {
            loop {
                s.enforce_console();
                s.watch();
                std::thread::sleep(Duration::from_millis(1500));
            }
        })
        .expect("spawn console thread");

    // Controller: Guide is handled right here (the window may be hidden and not drawing);
    // everything else goes to the UI while it is showing.
    let (pad_tx, pad_rx) = channel();
    let (ui_tx, ui_rx) = channel();
    pad::spawn(pad_tx, || {});
    let s = shell.clone();
    std::thread::Builder::new()
        .name("input".into())
        .spawn(move || {
            for b in pad_rx {
                if b == Button::Guide {
                    // On its own thread: whatever Guide does (freezing, focusing windows), the
                    // buttons that follow must keep flowing.
                    let s = s.clone();
                    std::thread::spawn(move || s.guide());
                } else if s.wants_input() {
                    let _ = ui_tx.send((b, Instant::now()));
                    repaint();
                }
            }
        })
        .expect("spawn input thread");

    // Full-size last frames, read off the UI thread (it needs the engine, which may be busy).
    let (frame_tx, frame_jobs) = channel::<u64>();
    let (frame_done, frame_rx) = channel();
    let s = shell.clone();
    std::thread::Builder::new()
        .name("frames".into())
        .spawn(move || {
            for id in frame_jobs {
                let Some(shot) = s.frame(id) else { continue };
                let mut rgba = shot.rgba.clone();
                for px in rgba.chunks_exact_mut(4) {
                    px[3] = 255;
                }
                let img = egui::ColorImage::from_rgba_unmultiplied([shot.width as usize, shot.height as usize], &rgba);
                if frame_done.send((id, img)).is_err() {
                    return;
                }
                repaint();
            }
        })
        .expect("spawn frames thread");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QS Launcher")
            .with_decorations(false)
            // Starts hidden: the shell shows it (Home) or tucks it behind the game in front
            // without taking focus from it.
            .with_visible(false)
            .with_inner_size([1280.0, 720.0])
            .with_icon(egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 }),
        ..Default::default()
    };
    let result = eframe::run_native(
        "QS Launcher",
        options,
        Box::new(move |cc| {
            let _ = UI_CTX.set(cc.egui_ctx.clone());
            fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            if let Ok(h) = cc.window_handle()
                && let RawWindowHandle::Win32(w) = h.as_raw()
            {
                shell.set_window(w.hwnd.get());
            }
            // Started while a game is being played (e.g. handed over from the tray app): stay out
            // of the way until Guide. Otherwise open Home. Either way, console mode.
            if shell.game_is_in_front() {
                shell.enter_console();
                shell.step_aside();
            } else {
                shell.show_home();
            }

            let hotkeys = GlobalHotKeyManager::new().ok();
            let mut failed = Vec::new();
            if !register_key(&hotkeys, &settings.hotkey, &GUIDE_KEY) {
                failed.push(settings.hotkey.clone());
            }
            if !register_key(&hotkeys, &settings.resume_hotkey, &RESUME_KEY) {
                failed.push(settings.resume_hotkey.clone());
            }
            if !failed.is_empty() {
                shell.say(format!("Couldn't register {}", failed.join(" and ")));
            }
            let s = shell.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state != HotKeyState::Pressed {
                    return;
                }
                let s = s.clone();
                if e.id == GUIDE_KEY.load(Ordering::Relaxed) {
                    std::thread::spawn(move || s.guide());
                } else if e.id == RESUME_KEY.load(Ordering::Relaxed) {
                    std::thread::spawn(move || s.resume_last());
                }
            }));

            let now = Instant::now();
            Ok(Box::new(App {
                art: Art::new(repaint),
                shell,
                input: ui_rx,
                _hotkeys: hotkeys,
                focus: Focus::Resume(0),
                last_resume: 0,
                last_library: 0,
                focus_session: None,
                focus_game: None,
                overlay: Overlay::None,
                overlay_since: now,
                sel: 0,
                armed: None,
                views: Vec::new(),
                games: Vec::new(),
                memory: MemoryStatus::default(),
                boot_into_launcher: false,
                backdrop: true,
                hide_cursor: true,
                mode: Mode::Away,
                mode_since: now,
                focus_since: now,
                had_focus: true,
                tile_rects: HashMap::new(),
                zoom_from: None,
                frames: HashMap::new(),
                frames_wanted: HashMap::new(),
                frame_tx,
                frame_rx,
                shot_seen: HashMap::new(),
                hero: None,
                hero_prev: None,
                hero_since: now,
                tint: [ACCENT.r() as f32, ACCENT.g() as f32, ACCENT.b() as f32],
                t0: now,
                finishing: false,
            }))
        }),
    );
    if let Err(e) = result {
        eprintln!("QS Launcher window failed: {e}");
    }
}
