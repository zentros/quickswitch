//! The QS Launcher window: Home (hero art, Quick Resume row, library row), the Guide panel over a
//! paused game, the zoom back into a game, settings and the power menu. Everything is painted
//! by hand on one full-screen canvas so it can animate, and everything can be driven with a
//! controller, the keyboard or the mouse.

use crate::art::{Art, Pic};
use crate::os;
use crate::pad::{self, Button};
use crate::shell::{Mode, Shell, library_file};
use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    TextureHandle, Vec2, ViewportCommand, epaint, pos2, vec2,
};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use os::desktop;
use os::system::MemoryStatus;
use qs_engine::server::{self, Hooks};
use qs_engine::{SessionView, autostart, icon, instance, now_ms, shots};
use qs_ipc::{Conn, Reply, Request, pipe};
use qs_library::{Game, Launch};
use qs_platform::human_bytes;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static GUIDE_KEY: AtomicU32 = AtomicU32::new(0);
static RESUME_KEY: AtomicU32 = AtomicU32::new(0);

/// Preview mode (`QS_SCREENSHOT=<file.png>`): draws Home for a few seconds, saves a screenshot and
/// exits, touching nothing else on the PC (no engine handover, shortcuts, taskbar or sign-in
/// entry). CI uses it to check the UI renders the same on Windows and Linux.
fn preview() -> Option<&'static std::path::Path> {
    static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("QS_SCREENSHOT").map(Into::into)).as_deref()
}

/// Preview mode: once Home has settled, saves a screenshot and exits.
fn preview_tick(ctx: &egui::Context) {
    static START: OnceLock<Instant> = OnceLock::new();
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(path) = preview() else { return };
    if START.get_or_init(Instant::now).elapsed() > Duration::from_secs(5) && !ASKED.swap(true, Ordering::Relaxed) {
        ctx.request_screenshot(move |img| {
            let [w, h] = img.resolution();
            let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
            let saved = image::RgbaImage::from_raw(w as u32, h as u32, bytes).map(|i| i.save(path));
            if let Some(Ok(())) = saved {
                std::process::exit(0);
            }
            eprintln!("couldn't save the screenshot: {saved:?}");
            std::process::exit(1);
        });
    }
    ctx.request_repaint();
}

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
const I_LIBRARY: &str = "\u{E8F1}";
const I_SEARCH: &str = "\u{E721}";
const I_DOWNLOAD: &str = "\u{E896}";
const I_VOLUME: &str = "\u{E767}";
const I_MUTE: &str = "\u{E74F}";
const I_SPEAKER: &str = "\u{E7F5}";
const I_BRIGHTNESS: &str = "\u{E706}";
const I_MOUSE: &str = "\u{E962}";
const I_BACKSPACE: &str = "\u{E750}";
const I_STAR: &str = "\u{E734}";
const I_DELETE: &str = "\u{E74D}";
const I_HIDE: &str = "\u{ED1A}";
const I_SHOW: &str = "\u{E7B3}";
const I_KEYBOARD: &str = "\u{E765}";
const I_VERIFY: &str = "\u{E930}";
const I_WRENCH: &str = "\u{E90F}";
const I_FOLDER: &str = "\u{E8B7}";
const I_UP: &str = "\u{E74A}";
const I_ADD: &str = "\u{E710}";
/// Rows the file browser shows at once.
const FILE_ROWS: usize = 9;

/// Segoe battery glyphs: 0–90 % in tens, then full.
fn battery_glyph(percent: u8) -> &'static str {
    const G: [&str; 11] = [
        "\u{E850}", "\u{E851}", "\u{E852}", "\u{E853}", "\u{E854}", "\u{E855}", "\u{E856}", "\u{E857}", "\u{E858}",
        "\u{E859}", "\u{E83F}",
    ];
    G[(usize::from(percent.min(100)) + 5) / 10]
}

/// How many games Home offers under Quick picks.
const PICKS: usize = 10;
/// The on-screen keyboard: four rows of ten keys, then Space, Delete, Clear and Done.
const KEYS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm'.&"];
const KEY_ROW: [&str; 4] = ["Space", "Delete", "Clear", "Done"];

/// A second press within this time confirms closing a game, restarting or shutting down.
/// Controller presses older than this when the UI gets to them are dropped.
const STALE_PRESS: Duration = Duration::from_millis(600);
const CONFIRM: Duration = Duration::from_secs(4);
/// Panel slide and dim.
const PANEL_T: f32 = 0.30;
/// A page sliding in after LB / RB.
const SLIDE_T: f32 = 0.28;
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

fn switch_value(c: &qs_store::Compat, sw: Switch) -> bool {
    match sw {
        Switch::Dxvk => c.dxvk,
        Switch::Sync => c.sync,
        Switch::Fsr => c.fsr,
        Switch::MangoHud => c.mangohud,
        Switch::GameMode => c.gamemode,
    }
}

fn set_switch(c: &mut qs_store::Compat, sw: Switch, v: bool) {
    match sw {
        Switch::Dxvk => c.dxvk = v,
        Switch::Sync => c.sync = v,
        Switch::Fsr => c.fsr = v,
        Switch::MangoHud => c.mangohud = v,
        Switch::GameMode => c.gamemode = v,
    }
}

/// A Steam game's app id.
fn steam_appid(g: &Game) -> Option<&str> {
    g.id.strip_prefix("steam:").filter(|_| g.source == qs_library::Source::Steam)
}

/// The game with its launch arguments added: after the exe's own, or (Steam) through
/// `steam://run/<id>//<args>/`.
fn with_args(g: &Game, extra: &str) -> Game {
    let mut g = g.clone();
    let extra = extra.trim();
    if extra.is_empty() {
        return g;
    }
    let app = steam_appid(&g).map(String::from);
    match &mut g.launch {
        Launch::Exe { args, .. } => {
            if !args.is_empty() {
                args.push(' ');
            }
            args.push_str(extra);
        }
        Launch::Uri(uri) => {
            if let Some(app) = app {
                let enc: String = extra
                    .bytes()
                    .map(|b| {
                        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                            (b as char).to_string()
                        } else {
                            format!("%{b:02X}")
                        }
                    })
                    .collect();
                *uri = format!("steam://run/{app}//{enc}/");
            }
        }
    }
    g
}

/// Bytes in a folder and everything under it (links not followed).
fn dir_size(dir: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                total += e.metadata().map_or(0, |m| m.len());
            }
        }
    }
    total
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
    let (h, m) = os::shell::local_time();
    format!("{h:02}:{m:02}")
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
    /// Home's Quick picks; one past the last pick is the "All games" tile.
    Pick(usize),
    /// The Library's search box (0) and filters (1...).
    Tab(usize),
    /// The Library's grid.
    Grid(usize),
}

/// The two full screens shown in `Mode::Home`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    Home,
    Library,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    None,
    Settings,
    Power,
    /// The on-screen keyboard, typing into the Library search (or a game's launch arguments).
    Keyboard,
    /// A game's options (`opts_game`), from Menu on its tile.
    Game,
    /// Linux: the game's runner and switches.
    Compat,
    /// Linux: Settings → Compatibility tools (downloads, the default runner).
    Tools,
    /// Settings → Add a game: a folder's sub-folders and programs (`files_dir`, `files`).
    Files,
}

#[derive(Clone, PartialEq, Eq)]
enum Item {
    BackToGame(u64),
    Home(u64),
    Close(u64),
    Switch(u64),
    BootToggle,
    BackdropToggle,
    /// Sound output: A or left/right switches.
    Audio,
    /// Left/right changes, A mutes.
    Volume,
    Brightness,
    /// The controller drives the mouse.
    Pointer,
    Refresh,
    EditLibrary,
    TrayApp,
    Desktop,
    Sleep,
    PowerOff,
    Restart,
    ShutDown,
    // A game's options (the game is `opts_game`).
    GPlay,
    GFavourite,
    GArgs,
    GVerify,
    GHide,
    GUninstall,
    /// Linux: the runner picker.
    GCompat,
    CRunner,
    CToggle(Switch),
    /// Linux: Settings → Compatibility tools, and what is in it.
    Tools,
    DefaultRunner,
    GetRunner(usize),
    RemoveRunner(String),
    /// Settings → Add a game, and an entry of the folder shown (`files`).
    AddGame,
    File(usize),
}

/// A compatibility switch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Switch {
    Dxvk,
    Sync,
    Fsr,
    MangoHud,
    GameMode,
}

/// Something under the mouse this frame, and what clicking it does.
enum Click {
    Focus(Focus),
    /// A key of the on-screen keyboard (row, column).
    Key(usize, usize),
    Menu(usize),
    Backdrop,
    Dismiss,
    /// A page tab in the header.
    Page(Screen),
}

struct App {
    shell: Arc<Shell>,
    art: Art,
    input: Receiver<(Button, Instant)>,
    _hotkeys: Option<GlobalHotKeyManager>,
    focus: Focus,
    screen: Screen,
    last_resume: usize,
    last_pick: usize,
    last_grid: usize,
    /// Each page's focus while the other page is shown.
    home_focus: Option<Focus>,
    library_focus: Option<Focus>,
    /// The last page switch, and the side the new page comes in from (-1 left, 1 right).
    page_since: Option<(Instant, f32)>,
    /// Favourite, hidden and launch arguments per game.
    prefs: qs_store::GamePrefs,
    /// The game whose options are open, the tile they were opened from, and its size on disk
    /// (measured in the background).
    opts_game: String,
    opts_from: Focus,
    opts_size: Arc<Mutex<Option<u64>>>,
    /// Typing a game's launch arguments (into `typed`) rather than the Library search.
    args_for: Option<String>,
    /// Add a game: the folder shown and what is in it (`..` first, then folders, then programs);
    /// the program picked, while its name is typed (into `typed`); the game's name while its
    /// installer runs (the next program picked is the game); where to browse once Home is back.
    files_dir: PathBuf,
    files: Vec<(String, bool)>,
    title_for: Option<PathBuf>,
    files_after: Option<String>,
    files_later: Option<PathBuf>,
    /// Linux: the runners found when Compatibility opened, and the default one from Settings.
    runners: Vec<qs_library::runners::Runner>,
    default_runner: Option<String>,
    /// What the focus is on, so it stays on the same game when the rows reorder.
    focus_session: Option<u64>,
    focus_game: Option<String>,
    /// Home's Quick picks and the Library's grid, as indices into `games` (rebuilt every frame).
    picks: Vec<usize>,
    grid: Vec<usize>,
    /// Library filters: Installed, All, Not installed, then genres.
    tabs: Vec<String>,
    tab_name: String,
    sort_az: bool,
    query: String,
    /// The controller mouse as last seen (to say when it turns on or off).
    pointer_was: bool,
    /// Columns in the Library grid as last drawn (for moving up and down).
    grid_cols: usize,
    /// The Library grid's top row (it scrolls a row at a time).
    grid_first: f32,
    /// The key the on-screen keyboard's focus is on (row, column).
    kb: (usize, usize),
    /// What the keyboard has typed for another program's window (`Mode::Typing`).
    typed: String,
    /// Last brightness set from the menus (the screen keeps it).
    brightness: f32,
    devices: crate::shell::Devices,
    downloads: Vec<qs_library::steam::Download>,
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
        items.extend([Item::Audio, Item::Volume, Item::Brightness, Item::Pointer, Item::PowerOff]);
        items
    }

    fn overlay_items(&self) -> Vec<Item> {
        match self.overlay {
            Overlay::Settings => vec![
                Item::Audio,
                Item::Volume,
                Item::Brightness,
                Item::Pointer,
                Item::BootToggle,
                Item::BackdropToggle,
                Item::Refresh,
                Item::AddGame,
                Item::EditLibrary,
                Item::TrayApp,
                Item::Tools,
            ]
            .into_iter()
            // Proton and Wine are for Linux; Windows runs its games itself. Linux has no tray app,
            // and gamescope only ever shows one window, so staying behind games is a given.
            .filter(|i| match i {
                Item::Tools => cfg!(target_os = "linux"),
                Item::TrayApp | Item::BackdropToggle => cfg!(windows),
                _ => true,
            })
            .collect(),
            Overlay::Power => vec![Item::Desktop, Item::Sleep, Item::PowerOff, Item::Restart, Item::ShutDown],
            Overlay::Game => self.game_items(),
            Overlay::Compat => self.compat_items(),
            Overlay::Tools => {
                let mut v = vec![Item::DefaultRunner];
                v.extend((0..crate::runner::DOWNLOADS.len()).map(Item::GetRunner));
                v.extend(
                    self.runners.iter().filter(|r| r.from == "Downloaded").map(|r| Item::RemoveRunner(r.id.clone())),
                );
                v
            }
            Overlay::Files => (0..self.files.len()).map(Item::File).collect(),
            Overlay::None | Overlay::Keyboard => vec![],
        }
    }

    /// The sound output in use, and the next one.
    fn outputs_now_next(&self) -> (Option<String>, Option<String>) {
        let o = &self.devices.outputs;
        let cur = o.iter().position(|x| x.default);
        let next = match cur {
            Some(i) if o.len() > 1 => Some(o[(i + 1) % o.len()].id.clone()),
            None => o.first().map(|x| x.id.clone()),
            _ => None,
        };
        (cur.map(|i| o[i].name.clone()), next)
    }

    /// Left/right on a menu row that has a value.
    fn adjust(&mut self, item: &Item, dir: i32) {
        match item {
            Item::DefaultRunner => {
                // None (the newest GE-Proton), then every runner found, wrapping around.
                let n = self.runners.len() as i32 + 1;
                let cur = self.default_runner.as_deref();
                let i = cur.and_then(|c| self.runners.iter().position(|r| r.id == c)).map_or(0, |i| i as i32 + 1);
                let j = (i + dir).rem_euclid(n);
                let pick = (j > 0).then(|| self.runners[j as usize - 1].id.clone());
                self.default_runner = pick.clone();
                let mut core = self.shell.core.lock().unwrap();
                core.settings.default_runner = pick;
                let saved = core.settings.save().map_err(|e| e.to_string());
                drop(core);
                if let Err(e) = saved {
                    self.shell.say(e);
                }
            }
            Item::CRunner => {
                // None (the default), then every runner found, wrapping around.
                let id = self.opts_game.clone();
                let n = self.runners.len() as i32 + 1;
                let cur = self.prefs.get(&id).compat.runner;
                let i = cur.and_then(|c| self.runners.iter().position(|r| r.id == c)).map_or(0, |i| i as i32 + 1);
                let j = (i + dir).rem_euclid(n);
                let pick = (j > 0).then(|| self.runners[j as usize - 1].id.clone());
                self.prefs.update(&id, |o| o.compat.runner = pick);
                self.save_prefs();
                // DXVK only applies to Proton: keep the selection on the same row.
                self.sel = self.sel.min(self.compat_items().len().saturating_sub(1));
            }
            Item::Audio => self.activate(Item::Audio),
            Item::Volume => {
                let v = ((self.devices.volume * 20.0).round() + dir as f32).clamp(0.0, 20.0) / 20.0;
                self.devices.volume = v;
                self.devices.muted = false;
                self.spawn(move |s| {
                    if let Err(e) = os::audio::set_volume(v) {
                        s.say(format!("Couldn't change the volume: {e}"));
                    }
                });
            }
            Item::Brightness => {
                let min = os::display::MIN_BRIGHTNESS;
                let b = ((self.brightness * 10.0).round() + dir as f32).clamp(min * 10.0, 10.0) / 10.0;
                self.brightness = b;
                self.spawn(move |s| {
                    if let Err(e) = os::display::set_brightness(s.window(), b) {
                        s.say(format!("Couldn't change the brightness: {e}"));
                    }
                });
            }
            Item::Pointer | Item::BootToggle | Item::BackdropToggle => self.activate(item.clone()),
            _ => {}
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
            Item::Audio => {
                let (cur, _) = self.outputs_now_next();
                let n = self.devices.outputs.len();
                let sub = if n > 1 { "A switches to the next one" } else { "The only sound output" };
                (I_SPEAKER, format!("Sound: {}", cur.unwrap_or_else(|| "none".into())), Some(sub.into()))
            }
            Item::Volume => {
                let pct = (self.devices.volume * 100.0).round() as u32;
                let glyph = if self.devices.muted { I_MUTE } else { I_VOLUME };
                let label = if self.devices.muted { "Volume: muted".to_string() } else { format!("Volume: {pct}%") };
                (glyph, label, Some("Left and right change it, A mutes".into()))
            }
            Item::Brightness => (
                I_BRIGHTNESS,
                format!("Brightness: {}%", (self.brightness * 100.0).round() as u32),
                Some("Left and right change it".into()),
            ),
            Item::Pointer => (
                I_MOUSE,
                format!("Controller mouse: {}", if self.shell.pointer() { "On" } else { "Off" }),
                Some("Stick moves, A clicks, B right-clicks, Y keyboard. Guide to stop".into()),
            ),
            Item::Refresh => (I_REFRESH, "Refresh library".into(), None),
            Item::EditLibrary => (I_EDIT, "Add or hide games".into(), Some("Opens library.toml".into())),
            Item::TrayApp => (I_TRAY, "Switch to the QuickSwitch tray app".into(), None),
            Item::Desktop => {
                let sub = if os::shell::owns_session() { "Ends this session" } else { "Shows the taskbar again" };
                (I_DESKTOP, "Return to desktop".into(), Some(sub.into()))
            }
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
            Item::GPlay => {
                let label = match self.opts_game() {
                    Some(g) if self.session_of(g).is_some() => "Resume",
                    Some(g) if g.installed => "Play",
                    _ => "Install",
                };
                (I_PLAY, label.into(), None)
            }
            Item::GFavourite if self.is_favourite(&self.opts_game) => (I_STAR, "Remove from favourites".into(), None),
            Item::GFavourite => (I_STAR, "Add to favourites".into(), Some("First in Quick picks".into())),
            Item::GArgs => {
                let a = self.prefs.get(&self.opts_game).args;
                (I_KEYBOARD, "Launch arguments".into(), Some(if a.is_empty() { "None".into() } else { a }))
            }
            Item::GVerify => (I_VERIFY, "Verify files".into(), Some("Steam checks and repairs the install".into())),
            Item::GHide if self.is_hidden(&self.opts_game) => (I_SHOW, "Show in library".into(), None),
            Item::GHide => (I_HIDE, "Hide from library".into(), Some("The Hidden filter still lists it".into())),
            Item::Tools => (I_WRENCH, "Compatibility tools".into(), Some("Proton and Wine for Windows games".into())),
            Item::AddGame => (I_ADD, "Add a game".into(), Some("Pick its program or installer".into())),
            Item::File(i) => match self.files.get(*i) {
                Some((name, _)) if name == ".." => (I_UP, "Up a folder".into(), None),
                Some((name, true)) => (I_FOLDER, name.clone(), None),
                Some((name, false)) if is_installer(name) => (I_DOWNLOAD, name.clone(), Some("Installer".into())),
                Some((name, false)) => (I_PLAY, name.clone(), None),
                None => (I_PLAY, String::new(), None),
            },
            Item::DefaultRunner => {
                let name = match self.default_runner.as_deref().and_then(|id| self.runners.iter().find(|r| r.id == id))
                {
                    Some(r) => r.name.clone(),
                    None => match qs_library::runners::recommended(&self.runners) {
                        Some(r) => format!("Newest ({})", r.name),
                        None => "Newest GE-Proton".into(),
                    },
                };
                (
                    I_WRENCH,
                    format!("Default runner: {name}"),
                    Some("For games with none chosen. Left and right change it".into()),
                )
            }
            Item::GetRunner(i) => {
                let (label, _, _, about) = crate::runner::DOWNLOADS[*i];
                let id = format!("runner:{label}");
                let sub = match self.downloads.iter().find(|d| d.id == id) {
                    Some(d) if d.total > 0 => format!("Downloading, {}%", d.done * 100 / d.total),
                    Some(_) => "Downloading".into(),
                    None => about.into(),
                };
                (I_DOWNLOAD, format!("Download {label}"), Some(sub))
            }
            Item::RemoveRunner(id) => {
                let name = self.runners.iter().find(|r| r.id == *id).map_or(id.as_str(), |r| r.name.as_str());
                if armed {
                    (I_DELETE, "Press again to remove".into(), Some(name.to_string()))
                } else {
                    (I_DELETE, format!("Remove {name}"), Some("Downloaded by QS Launcher".into()))
                }
            }
            Item::GCompat => {
                let c = self.prefs.get(&self.opts_game).compat;
                let steam = self.opts_game().is_some_and(|g| steam_appid(g).is_some());
                let sub = match self.chosen_runner(&c) {
                    _ if steam && c.runner.is_none() => "Steam's choice".into(),
                    Some(r) if c.runner.is_some() => r.name.clone(),
                    Some(r) => format!("Default: {}", r.name),
                    None => "Proton or Wine".into(),
                };
                (I_WRENCH, "Compatibility".into(), Some(sub))
            }
            Item::CRunner => {
                let c = self.prefs.get(&self.opts_game).compat;
                let steam = self.opts_game().is_some_and(|g| steam_appid(g).is_some());
                match self.chosen_runner(&c) {
                    _ if steam && c.runner.is_none() => (
                        I_WRENCH,
                        "Runner: Steam's choice".into(),
                        Some("As set in Steam. Left and right change it".into()),
                    ),
                    Some(r) => {
                        let mut sub = vec![r.from.to_string()];
                        if c.runner.is_none() {
                            let store =
                                self.opts_game().filter(|g| g.wine.as_ref().is_some_and(|w| w.runner.is_some()));
                            sub.insert(0, store.map_or("Default".into(), |g| format!("As in {}", g.source.label())));
                        }
                        if qs_library::runners::recommended(&self.runners).is_some_and(|x| x.id == r.id) {
                            sub.push("Recommended".into());
                        }
                        sub.push("Left and right change it".into());
                        (I_WRENCH, format!("Runner: {}", r.name), Some(sub.join("  \u{B7}  ")))
                    }
                    None => (I_WRENCH, "No Proton or Wine found".into(), Some("Download one in Settings".into())),
                }
            }
            Item::CToggle(sw) => {
                let c = self.prefs.get(&self.opts_game).compat;
                let on = switch_value(&c, *sw);
                let (name, sub) = match sw {
                    Switch::Dxvk => ("DXVK and VKD3D", "Direct3D through Vulkan; off uses WineD3D"),
                    Switch::Sync => ("Esync and Fsync", "Faster threading; turn off if the game hangs"),
                    Switch::Fsr => {
                        ("FSR upscaling", "Sharper picture when the game runs below the screen's resolution")
                    }
                    Switch::MangoHud => ("MangoHud", "Frame rate and temperatures over the game"),
                    Switch::GameMode => ("GameMode", "Lets the CPU run at full speed while you play"),
                };
                (I_SETTINGS, format!("{name}: {}", if on { "On" } else { "Off" }), Some(sub.into()))
            }
            Item::GUninstall => {
                let g = self.opts_game();
                match g.map(|g| g.source) {
                    Some(qs_library::Source::Manual) if armed => {
                        (I_DELETE, "Press again to remove".into(), g.map(|g| g.title.clone()))
                    }
                    Some(qs_library::Source::Manual) => (
                        I_DELETE,
                        "Remove from library".into(),
                        Some("Takes it off the list; no files are deleted".into()),
                    ),
                    Some(qs_library::Source::Steam) => (I_DELETE, "Uninstall".into(), Some("Steam asks first".into())),
                    Some(src) => (I_DELETE, "Uninstall".into(), Some(format!("From {}", src.label()))),
                    None => (I_DELETE, "Uninstall".into(), None),
                }
            }
        }
    }

    fn activate(&mut self, item: Item) {
        match item {
            Item::GCompat => {
                self.find_runners();
                // Steam runs its games itself: only the Proton builds Steam can use.
                if self.opts_game().is_some_and(|g| steam_appid(g).is_some()) {
                    self.runners.retain(|r| qs_library::runners::steam_tool_name(r).is_some());
                }
                self.open_overlay(Overlay::Compat);
            }
            Item::CRunner => self.adjust(&Item::CRunner, 1),
            Item::Tools => {
                self.find_runners();
                self.open_overlay(Overlay::Tools);
            }
            Item::DefaultRunner => self.adjust(&Item::DefaultRunner, 1),
            Item::AddGame => {
                self.files_after = None;
                self.open_files(start_dir());
            }
            Item::File(i) => self.pick_file(i),
            Item::GetRunner(_i) => {
                #[cfg(target_os = "linux")]
                self.spawn(move |s| s.download_runner(_i));
            }
            Item::RemoveRunner(ref id) => {
                let Some(r) = self.runners.iter().find(|r| r.id == *id).cloned() else { return };
                if self.confirm(&item, &format!("remove {}", r.name)) {
                    match std::fs::remove_dir_all(crate::runner::runner_dir(&r)) {
                        Ok(()) => self.shell.say(format!("Removed {}", r.name)),
                        Err(e) => self.shell.say(format!("Couldn't remove {}: {e}", r.name)),
                    }
                    self.find_runners();
                    self.sel = self.sel.min(self.overlay_items().len().saturating_sub(1));
                }
            }
            Item::CToggle(sw) => {
                let id = self.opts_game.clone();
                self.prefs.update(&id, |o| {
                    let v = !switch_value(&o.compat, sw);
                    set_switch(&mut o.compat, sw, v);
                });
                self.save_prefs();
            }
            Item::GPlay => {
                self.overlay = Overlay::None;
                if let Some(g) = self.opts_game().cloned() {
                    self.play_or_install(g, self.opts_from);
                }
            }
            Item::GFavourite => {
                let id = self.opts_game.clone();
                self.prefs.update(&id, |o| o.favourite = !o.favourite);
                self.save_prefs();
                self.rebuild_lists();
            }
            Item::GHide => {
                let id = self.opts_game.clone();
                self.prefs.update(&id, |o| o.hidden = !o.hidden);
                self.save_prefs();
                self.overlay = Overlay::None;
                self.shell.say(if self.is_hidden(&id) {
                    "Hidden. The Library's Hidden filter lists it"
                } else {
                    "Back in the library"
                });
                self.rebuild_lists();
            }
            Item::GArgs => {
                self.typed = self.prefs.get(&self.opts_game).args;
                self.args_for = Some(self.opts_game.clone());
                self.open_overlay(Overlay::Keyboard);
            }
            Item::GVerify => {
                if let Some(app) = self.opts_game().and_then(steam_appid).map(String::from) {
                    self.overlay = Overlay::None;
                    self.spawn(move |s| {
                        s.store_action(&format!("steam://validate/{app}"), "Steam checks the files. Guide comes back.")
                    });
                }
            }
            Item::GUninstall => {
                let Some(g) = self.opts_game().cloned() else { return };
                match g.source {
                    qs_library::Source::Steam => {
                        if let Some(app) = steam_appid(&g).map(String::from) {
                            self.overlay = Overlay::None;
                            self.spawn(move |s| {
                                s.store_action(
                                    &format!("steam://uninstall/{app}"),
                                    "Confirm in Steam. Guide comes back.",
                                )
                            });
                        }
                    }
                    qs_library::Source::Manual => {
                        if self.confirm(&item, &format!("remove {}", g.title)) {
                            self.overlay = Overlay::None;
                            match qs_library::UserLibrary::remove_game(&library_file(), &g.id) {
                                Ok(moved) => {
                                    self.prefs.games.remove(&g.id);
                                    // The games below it were renumbered: their options follow.
                                    for (old, new) in moved {
                                        if let Some(o) = self.prefs.games.remove(&old) {
                                            self.prefs.games.insert(new, o);
                                        }
                                    }
                                    self.save_prefs();
                                    let title = g.title.clone();
                                    self.spawn(move |s| {
                                        s.refresh_library();
                                        s.say(format!("Removed {title}"));
                                    });
                                }
                                Err(e) => self.shell.say(format!("Couldn't remove {}: {e}", g.title)),
                            }
                        }
                    }
                    src => self.shell.say(format!("Uninstall {} from {}", g.title, src.label())),
                }
            }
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
            Item::Audio => {
                let (_, next) = self.outputs_now_next();
                if let Some(id) = next {
                    for o in &mut self.devices.outputs {
                        o.default = o.id == id;
                    }
                    self.spawn(move |s| match os::audio::set_default_output(&id) {
                        Ok(()) => s.poll_devices(false),
                        Err(e) => s.say(format!("Couldn't switch the sound output: {e}")),
                    });
                }
            }
            Item::Volume => {
                let muted = !self.devices.muted;
                self.devices.muted = muted;
                self.spawn(move |s| {
                    if let Err(e) = os::audio::set_output_muted(muted) {
                        s.say(format!("Couldn't mute: {e}"));
                    }
                });
            }
            // A: dim to 60 %, or back to full.
            Item::Brightness => self.adjust(&Item::Brightness, if self.brightness < 1.0 { 10 } else { -4 }),
            Item::Pointer => {
                let on = !self.shell.pointer();
                self.shell.set_pointer(on, false);
                if on {
                    // Leave the menu: otherwise the A press after turning it off with Guide would
                    // land on this item again and turn it straight back on.
                    self.overlay = Overlay::None;
                    self.sel = 0;
                }
            }
            Item::Refresh => self.spawn(|s| {
                s.refresh_library();
                s.say("Library refreshed");
            }),
            Item::EditLibrary => {
                let editor = if cfg!(windows) { "notepad.exe" } else { "xdg-open" };
                let _ = std::process::Command::new(editor).arg(library_file()).spawn();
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
        // egui can run a frame twice with the same input; act on each key press once.
        if ctx.current_pass_index() > 0 {
            return Vec::new();
        }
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
            (Key::F3, Button::View),
            (Key::PageUp, Button::Lb),
            (Key::PageDown, Button::Rb),
            (Key::Home, Button::Lt),
            (Key::End, Button::Rt),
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
            Focus::Pick(i) => {
                self.last_pick = i;
                self.focus_game = self.picks.get(i).map(|&g| self.games[g].id.clone());
            }
            Focus::Grid(i) => {
                self.last_grid = i;
                self.focus_game = self.grid.get(i).map(|&g| self.games[g].id.clone());
            }
            Focus::Header(_) | Focus::Tab(_) => {}
        }
    }

    /// The rows were rebuilt (a game paused, the library refreshed): keep the focus on the same
    /// game rather than the same position.
    fn follow_focus(&mut self) {
        let want = self.focus_game.clone();
        let find = |list: &[usize], games: &[Game]| {
            want.as_deref().and_then(|id| list.iter().position(|&g| games.get(g).is_some_and(|x| x.id == id)))
        };
        match self.focus {
            Focus::Resume(i) => {
                if let Some(j) = self.focus_session.and_then(|id| self.views.iter().position(|v| v.id == id))
                    && j != i
                {
                    self.focus = Focus::Resume(j);
                    self.last_resume = j;
                }
            }
            Focus::Pick(i) if i < self.picks.len() => {
                if let Some(j) = find(&self.picks, &self.games)
                    && j != i
                {
                    self.focus = Focus::Pick(j);
                    self.last_pick = j;
                }
            }
            Focus::Grid(i) => {
                if let Some(j) = find(&self.grid, &self.games)
                    && j != i
                {
                    self.focus = Focus::Grid(j);
                    self.last_grid = j;
                }
            }
            _ => {}
        }
    }

    /// Home's Quick picks, the Library's filters and its grid, from the library as it is now.
    fn rebuild_lists(&mut self) {
        let games = &self.games;
        let prefs = &self.prefs.games;
        let hidden = |i: usize| prefs.get(&games[i].id).is_some_and(|o| o.hidden);
        let fav = |i: usize| prefs.get(&games[i].id).is_some_and(|o| o.favourite);
        // The library comes most recently played first; favourites go first.
        let mut picks: Vec<usize> = (0..games.len()).filter(|&i| games[i].installed && !hidden(i)).collect();
        picks.sort_by_key(|&i| !fav(i));
        picks.truncate(PICKS);
        self.picks = picks;
        let mut genres: HashMap<&str, usize> = HashMap::new();
        for g in (0..games.len()).filter(|&i| !hidden(i)).map(|i| &games[i]) {
            for x in &g.genres {
                *genres.entry(x.as_str()).or_default() += 1;
            }
        }
        let mut by_count: Vec<(&str, usize)> = genres.into_iter().collect();
        by_count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let mut tabs: Vec<String> = ["Installed", "All", "Not installed"].map(String::from).to_vec();
        if (0..games.len()).any(|i| fav(i) && !hidden(i)) {
            tabs.push("Favourites".into());
        }
        tabs.extend(by_count.into_iter().map(|(g, _)| g.to_string()));
        if (0..games.len()).any(hidden) {
            tabs.push("Hidden".into());
        }
        if !tabs.contains(&self.tab_name) {
            self.tab_name = tabs[0].clone();
        }
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(String::from).collect();
        let tab = self.tab_name.as_str();
        let mut grid: Vec<usize> = (0..games.len())
            .filter(|&i| {
                let g = &games[i];
                let shown = match tab {
                    "Hidden" => hidden(i),
                    _ if hidden(i) => false,
                    "Favourites" => fav(i),
                    "Installed" => g.installed,
                    "All" => true,
                    "Not installed" => !g.installed,
                    genre => g.genres.iter().any(|x| x == genre),
                };
                let title = g.title.to_lowercase();
                shown && words.iter().all(|w| title.contains(w.as_str()))
            })
            .collect();
        if self.sort_az {
            grid.sort_by_cached_key(|&i| games[i].title.to_lowercase());
        } else {
            // Installed games first (most recently played first), then the rest by name.
            grid.sort_by_key(|&i| !games[i].installed);
        }
        self.tabs = tabs;
        self.grid = grid;
    }

    fn tab_index(&self) -> usize {
        self.tabs.iter().position(|t| *t == self.tab_name).unwrap_or(0)
    }

    fn set_tab(&mut self, i: usize) {
        if let Some(t) = self.tabs.get(i) {
            self.tab_name = t.clone();
            self.last_grid = 0;
            self.rebuild_lists();
        }
    }

    fn open_library(&mut self) {
        if self.screen == Screen::Library {
            return;
        }
        self.home_focus = Some(self.focus);
        self.screen = Screen::Library;
        self.mode_since = Instant::now();
        self.rebuild_lists();
        // Where it was last time (the per-frame checks keep it in range).
        let f = self.library_focus.take().unwrap_or(if self.grid.is_empty() {
            Focus::Tab(self.tab_index() + 1)
        } else {
            Focus::Grid(0)
        });
        self.set_focus(f);
    }

    fn close_library(&mut self) {
        if self.screen == Screen::Home {
            return;
        }
        self.library_focus = Some(self.focus);
        self.screen = Screen::Home;
        self.mode_since = Instant::now();
        let f = self.home_focus.take().unwrap_or(Focus::Pick(self.picks.len()));
        self.set_focus(f);
    }

    /// LB / RB: the page to the left or right, wrapping around.
    fn next_page(&mut self, right: bool) {
        const PAGES: [Screen; 2] = [Screen::Home, Screen::Library];
        let i = PAGES.iter().position(|&p| p == self.screen).unwrap_or(0);
        let j = if right { (i + 1) % PAGES.len() } else { (i + PAGES.len() - 1) % PAGES.len() };
        self.go_to_page(PAGES[j], right);
    }

    /// `from_right`: the page slides in from the right.
    fn go_to_page(&mut self, page: Screen, from_right: bool) {
        if page != self.screen {
            self.page_since = Some((Instant::now(), if from_right { 1.0 } else { -1.0 }));
        }
        match page {
            Screen::Home => self.close_library(),
            Screen::Library => self.open_library(),
        }
    }

    /// A on a library game: resume it, play it, or install it.
    fn play_or_install(&mut self, game: Game, from: Focus) {
        if let Some(id) = self.session_of(&game) {
            self.zoom_from = self.tile_rects.get(&from).copied();
            self.load_frame(id);
        }
        if game.installed {
            let game = with_args(&game, &self.prefs.get(&game.id).args);
            self.spawn(move |s| s.play(&game));
        } else if self.downloads.iter().any(|d| d.id == game.id) {
            self.shell.say(format!("{} is downloading", game.title));
        } else if game.source == qs_library::Source::Steam {
            self.spawn(move |s| s.install(&game));
        } else {
            self.shell.say(format!("Install {} from {}", game.title, game.source.label()));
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
            Mode::Typing { .. } => self.keyboard_button(b),
            Mode::Launching { .. } => match b {
                Button::B => self.shell.cancel_launch(),
                Button::X => self.spawn(|s| s.show_store()),
                _ => {}
            },
            Mode::Panel { id } => {
                let items = self.panel_items(id);
                self.menu_button(b, &items, |me| me.spawn(move |s| s.back_to_game(id)));
            }
            Mode::Home if self.overlay == Overlay::Keyboard => self.keyboard_button(b),
            Mode::Home if self.overlay != Overlay::None => {
                let items = self.overlay_items();
                if matches!(b, Button::Y | Button::Menu) {
                    self.overlay = Overlay::None;
                } else if self.overlay == Overlay::Compat {
                    self.menu_button(b, &items, |me| me.back_to_options(Item::GCompat));
                } else if self.overlay == Overlay::Tools {
                    self.menu_button(b, &items, |me| me.back_to(Overlay::Settings, Item::Tools));
                } else if self.overlay == Overlay::Files {
                    self.menu_button(b, &items, |me| me.files_back());
                } else {
                    self.menu_button(b, &items, |me| me.overlay = Overlay::None);
                }
            }
            Mode::Home if self.screen == Screen::Library => self.library_button(b),
            Mode::Home => self.home_button(b),
        }
    }

    /// The key under the keyboard's focus.
    fn key_at(&self) -> &'static str {
        let (r, c) = self.kb;
        match KEYS.get(r) {
            Some(row) => &row[c..=c],
            None => KEY_ROW[c.min(3)],
        }
    }

    fn typing(&self) -> bool {
        matches!(self.mode, Mode::Typing { .. })
    }

    /// From a game's sub-page back to its options, on the item that opened it.
    fn back_to_options(&mut self, on: Item) {
        self.back_to(Overlay::Game, on);
    }

    /// Back from a sub-page to `overlay`, on the item that opened it.
    fn back_to(&mut self, overlay: Overlay, on: Item) {
        self.overlay = overlay;
        self.overlay_since = Instant::now();
        self.sel = self.overlay_items().iter().position(|i| *i == on).unwrap_or(0);
    }

    /// Add a game: shows a folder's sub-folders and programs.
    fn open_files(&mut self, dir: PathBuf) {
        self.files = list_dir(&dir);
        self.files_dir = dir;
        self.open_overlay(Overlay::Files);
        // On the first entry, not on Up a folder.
        if self.files.len() > 1 && self.files[0].0 == ".." {
            self.sel = 1;
        }
    }

    /// B in the file browser: back to Settings, on Add a game.
    fn files_back(&mut self) {
        self.files_after = None;
        self.back_to(Overlay::Settings, Item::AddGame);
    }

    /// A on an entry of the file browser: into a folder, or the program picked.
    fn pick_file(&mut self, i: usize) {
        let Some((name, dir)) = self.files.get(i).cloned() else { return };
        if dir {
            let from = self.files_dir.file_name().map(|n| n.to_string_lossy().into_owned());
            let to = if name == ".." {
                self.files_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| self.files_dir.clone())
            } else {
                self.files_dir.join(&name)
            };
            self.open_files(to);
            // Up a folder: on the folder we came from.
            if name == ".." {
                self.sel = self.files.iter().position(|(n, _)| Some(n) == from.as_ref()).unwrap_or(0);
            }
            return;
        }
        let exe = self.files_dir.join(&name);
        if let Some(title) = self.files_after.take() {
            // The game's own program, after its installer.
            self.add_game(title, exe);
            return;
        }
        let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        self.typed = if is_installer(&name) { String::new() } else { stem };
        self.title_for = Some(exe);
        self.open_overlay(Overlay::Keyboard);
    }

    /// Adds `exe` to the library as `title`, or (an installer) runs it first, then asks for the
    /// game's program.
    fn add_game(&mut self, title: String, exe: PathBuf) {
        let file = library_file();
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if is_installer(&name) {
            // The id the game will get, so on Linux the installer fills the game's own prefix.
            let id = format!("manual:{}:{title}", qs_library::UserLibrary::load(&file).games.len());
            match run_installer(&id, &title, &exe) {
                Ok(browse) => {
                    self.files_after = Some(title);
                    self.files_later = Some(browse);
                    self.overlay = Overlay::None;
                    self.shell.say("Install it, then press Guide and pick the game's program");
                    self.spawn(|s| s.step_aside());
                }
                Err(e) => self.shell.say(format!("Couldn't start the installer: {e}")),
            }
            return;
        }
        match qs_library::UserLibrary::add_game(&file, &title, &exe) {
            Ok(_) => {
                self.overlay = Overlay::None;
                self.spawn(move |s| {
                    s.refresh_library();
                    s.say(format!("Added {title}"));
                });
            }
            Err(e) => self.shell.say(format!("Couldn't add it: {e}")),
        }
    }

    /// Typing into something of the launcher's own (launch arguments, a game's name) rather
    /// than the Library search.
    fn own_text(&self) -> bool {
        self.args_for.is_some() || self.title_for.is_some()
    }

    /// Leaves the keyboard: for the search, or (typing into another window) back to it, typing
    /// `text` there.
    fn close_keyboard(&mut self, text: Option<String>) {
        if self.typing() {
            self.spawn(move |s| s.finish_typing(text));
        } else if let Some(exe) = self.title_for.take() {
            self.typed.clear();
            match text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                Some(title) => self.add_game(title, exe),
                // Back to the folder, on the program.
                None => {
                    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned());
                    self.overlay = Overlay::Files;
                    self.overlay_since = Instant::now();
                    self.sel = self.files.iter().position(|(n, _)| Some(n) == name.as_ref()).unwrap_or(0);
                }
            }
        } else if let Some(id) = self.args_for.take() {
            // Back to the game's options, on Launch arguments.
            if let Some(t) = text {
                self.prefs.update(&id, |o| o.args = t.trim().to_string());
                self.save_prefs();
            }
            self.typed.clear();
            self.back_to_options(Item::GArgs);
        } else {
            self.overlay = Overlay::None;
        }
    }

    fn type_key(&mut self, key: &str) {
        if self.typing() || self.own_text() {
            match key {
                "Space" => self.typed.push(' '),
                "Delete" => {
                    self.typed.pop();
                }
                "Clear" => self.typed.clear(),
                "Done" => {
                    let text = std::mem::take(&mut self.typed);
                    self.close_keyboard(Some(text));
                }
                k => self.typed.push_str(k),
            }
            return;
        }
        match key {
            "Space" => self.query.push(' '),
            "Delete" => {
                self.query.pop();
            }
            "Clear" => self.query.clear(),
            "Done" => self.overlay = Overlay::None,
            k => self.query.push_str(k),
        }
        self.last_grid = 0;
        self.rebuild_lists();
    }

    fn keyboard_button(&mut self, b: Button) {
        let (r, c) = self.kb;
        match b {
            Button::Up if r > 0 => self.kb = (r - 1, if r == 4 { (c * 10 / 4 + 1).min(9) } else { c }),
            Button::Down if r < 4 => self.kb = (r + 1, if r == 3 { c * 4 / 10 } else { c }),
            Button::Left => self.kb.1 = c.saturating_sub(1),
            Button::Right => self.kb.1 = (c + 1).min(if r == 4 { 3 } else { 9 }),
            Button::A => {
                let k = self.key_at();
                self.type_key(k);
            }
            Button::X => self.type_key("Delete"),
            Button::Y => self.type_key("Space"),
            Button::B | Button::Menu => self.close_keyboard(None),
            _ => {}
        }
    }

    fn library_button(&mut self, b: Button) {
        let n = self.grid.len();
        let cols = self.grid_cols.max(1);
        let ntabs = self.tabs.len();
        match (self.focus, b) {
            (_, Button::B) => self.close_library(),
            (_, Button::Y) => self.open_overlay(Overlay::Keyboard),
            (Focus::Grid(_), Button::Menu) if self.game_at(self.focus).is_some() => self.open_options(self.focus),
            (_, Button::Menu) => self.open_overlay(Overlay::Settings),
            (_, Button::View) => {
                self.sort_az = !self.sort_az;
                self.last_grid = 0;
                self.rebuild_lists();
                self.shell.say(if self.sort_az { "Sorted A to Z" } else { "Sorted by recently played" });
            }
            (_, Button::Lb | Button::Rb) => self.next_page(b == Button::Rb),
            (_, Button::Lt | Button::Rt) => {
                let i = self.tab_index();
                let j = if b == Button::Lt { i.saturating_sub(1) } else { (i + 1).min(ntabs.saturating_sub(1)) };
                self.set_tab(j);
                if matches!(self.focus, Focus::Tab(_)) {
                    self.set_focus(Focus::Tab(j + 1));
                } else if !self.grid.is_empty() {
                    self.set_focus(Focus::Grid(0));
                }
            }
            (Focus::Tab(0), Button::A) => self.open_overlay(Overlay::Keyboard),
            (Focus::Tab(i), Button::A) => self.set_tab(i - 1),
            (Focus::Tab(i), Button::Left) => {
                let j = i.saturating_sub(1);
                if j > 0 {
                    self.set_tab(j - 1);
                }
                self.set_focus(Focus::Tab(j));
            }
            (Focus::Tab(i), Button::Right) => {
                let j = (i + 1).min(ntabs);
                self.set_tab(j - 1);
                self.set_focus(Focus::Tab(j));
            }
            (Focus::Tab(_), Button::Down) if n > 0 => self.set_focus(Focus::Grid(self.last_grid.min(n - 1))),
            (Focus::Tab(_), Button::Up) => self.set_focus(Focus::Header(1)),
            (Focus::Header(i), Button::Left) => self.set_focus(Focus::Header(i.saturating_sub(1))),
            (Focus::Header(i), Button::Right) => self.set_focus(Focus::Header((i + 1).min(1))),
            (Focus::Header(_), Button::Down) => self.set_focus(Focus::Tab(self.tab_index() + 1)),
            (Focus::Header(0), Button::A) => self.open_overlay(Overlay::Settings),
            (Focus::Header(_), Button::A) => self.open_overlay(Overlay::Power),
            (Focus::Grid(i), Button::Left) if i % cols > 0 => self.set_focus(Focus::Grid(i - 1)),
            (Focus::Grid(i), Button::Right) if i % cols + 1 < cols && i + 1 < n => self.set_focus(Focus::Grid(i + 1)),
            (Focus::Grid(i), Button::Up) if i >= cols => self.set_focus(Focus::Grid(i - cols)),
            (Focus::Grid(_), Button::Up) => self.set_focus(Focus::Tab(self.tab_index() + 1)),
            (Focus::Grid(i), Button::Down) if i + cols < n => self.set_focus(Focus::Grid(i + cols)),
            // Last row: down goes to the last game if the row below is short.
            (Focus::Grid(i), Button::Down) if (i / cols + 1) * cols < n => self.set_focus(Focus::Grid(n - 1)),
            (Focus::Grid(i), Button::A) => {
                if let Some(g) = self.grid.get(i).map(|&g| self.games[g].clone()) {
                    self.play_or_install(g, Focus::Grid(i));
                }
            }
            (Focus::Grid(i), Button::X) => {
                if let Some(id) = self.grid.get(i).and_then(|&g| self.session_of(&self.games[g])) {
                    self.activate(Item::Close(id));
                }
            }
            _ => {}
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
            Button::Left | Button::Right => {
                if let Some(item) = items.get(self.sel).cloned() {
                    self.adjust(&item, if b == Button::Left { -1 } else { 1 });
                }
            }
            Button::B => back(self),
            _ => {}
        }
    }

    fn home_button(&mut self, b: Button) {
        // The picks row ends with the "All games" tile.
        let (nr, nl) = (self.views.len(), self.picks.len() + 1);
        let first_row =
            if nr > 0 { Focus::Resume(self.last_resume.min(nr - 1)) } else { Focus::Pick(self.last_pick.min(nl - 1)) };
        match (self.focus, b) {
            (_, Button::Y) => self.open_overlay(Overlay::Settings),
            (Focus::Resume(_) | Focus::Pick(_), Button::Menu) if self.game_at(self.focus).is_some() => {
                self.open_options(self.focus)
            }
            (_, Button::B | Button::Menu) => self.open_overlay(Overlay::Power),
            (_, Button::Lb | Button::Rb) => self.next_page(b == Button::Rb),
            (Focus::Header(i), Button::Left) => self.set_focus(Focus::Header(i.saturating_sub(1))),
            (Focus::Header(i), Button::Right) => self.set_focus(Focus::Header((i + 1).min(1))),
            (Focus::Header(_), Button::Down) => self.set_focus(first_row),
            (Focus::Header(0), Button::A) => self.open_overlay(Overlay::Settings),
            (Focus::Header(_), Button::A) => self.open_overlay(Overlay::Power),
            (Focus::Resume(i), Button::Left) => self.set_focus(Focus::Resume(i.saturating_sub(1))),
            (Focus::Resume(i), Button::Right) => self.set_focus(Focus::Resume((i + 1).min(nr.saturating_sub(1)))),
            (Focus::Resume(_), Button::Up) => self.set_focus(Focus::Header(1)),
            (Focus::Resume(_), Button::Down) => self.set_focus(Focus::Pick(self.last_pick.min(nl - 1))),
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
            (Focus::Pick(i), Button::Left) => self.set_focus(Focus::Pick(i.saturating_sub(1))),
            (Focus::Pick(i), Button::Right) => self.set_focus(Focus::Pick((i + 1).min(nl - 1))),
            (Focus::Pick(_), Button::Up) => {
                self.set_focus(if nr > 0 { Focus::Resume(self.last_resume.min(nr - 1)) } else { Focus::Header(1) })
            }
            (Focus::Pick(i), Button::A) => match self.picks.get(i) {
                Some(&g) => {
                    let g = self.games[g].clone();
                    self.play_or_install(g, Focus::Pick(i));
                }
                None => self.open_library(),
            },
            (Focus::Pick(i), Button::X) => {
                if let Some(id) = self.picks.get(i).and_then(|&g| self.session_of(&self.games[g])) {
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

    /// The library game under the focus (Quick picks or the Library grid).
    /// The library game on a tile (Quick picks, the Library grid, or a running game's tile).
    fn game_at(&self, f: Focus) -> Option<&Game> {
        let i = match f {
            Focus::Pick(i) => *self.picks.get(i)?,
            Focus::Grid(i) => *self.grid.get(i)?,
            Focus::Resume(i) => {
                let id = self.views.get(i)?.game.as_deref()?;
                return self.games.iter().find(|g| g.id == id);
            }
            _ => return None,
        };
        self.games.get(i)
    }

    fn opts_game(&self) -> Option<&Game> {
        self.games.iter().find(|g| g.id == self.opts_game)
    }

    fn is_favourite(&self, id: &str) -> bool {
        self.prefs.games.get(id).is_some_and(|o| o.favourite)
    }

    fn is_hidden(&self, id: &str) -> bool {
        self.prefs.games.get(id).is_some_and(|o| o.hidden)
    }

    fn save_prefs(&self) {
        if let Err(e) = self.prefs.save() {
            self.shell.say(format!("Couldn't save: {e}"));
        }
    }

    /// Menu (or a right-click) on a game tile: the game's options.
    fn open_options(&mut self, f: Focus) {
        let Some(g) = self.game_at(f).cloned() else { return };
        self.opts_game = g.id.clone();
        self.opts_from = f;
        let size = Arc::new(Mutex::new(None));
        self.opts_size = size.clone();
        // Games added by hand may point anywhere (a folder of many programs): not measured.
        let dir = g.install_dir.clone().filter(|_| g.installed && g.source != qs_library::Source::Manual);
        if let Some(dir) = dir {
            std::thread::spawn(move || {
                let n = dir_size(&dir);
                *size.lock().unwrap() = Some(n);
            });
        }
        self.open_overlay(Overlay::Game);
    }

    fn game_items(&self) -> Vec<Item> {
        let Some(g) = self.opts_game() else { return Vec::new() };
        let mut v = vec![Item::GPlay, Item::GFavourite];
        if let Some(id) = self.session_of(g) {
            v.push(Item::Close(id));
        }
        if g.installed && (matches!(g.launch, Launch::Exe { .. }) || steam_appid(g).is_some()) {
            v.push(Item::GArgs);
        }
        let windows_exe = matches!(&g.launch, Launch::Exe { path, .. } if crate::runner::is_windows_exe(path));
        if cfg!(target_os = "linux") && g.installed && (windows_exe || steam_appid(g).is_some()) {
            v.push(Item::GCompat);
        }
        if g.installed && steam_appid(g).is_some() {
            v.push(Item::GVerify);
        }
        v.push(Item::GHide);
        if g.installed {
            v.push(Item::GUninstall);
        }
        v
    }

    /// Linux: reads the runners on this PC and the default one.
    fn find_runners(&mut self) {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        self.runners = qs_library::runners::find(&qs_library::runners::Roots::for_home(&home));
        self.default_runner = self.shell.core.lock().unwrap().settings.default_runner.clone();
    }

    /// The runner a game would run with now.
    fn chosen_runner(&self, c: &qs_store::Compat) -> Option<&qs_library::runners::Runner> {
        let store = self.opts_game().and_then(|g| g.wine.as_ref()).and_then(|w| w.runner.as_deref());
        crate::runner::pick(&self.runners, c, store, self.default_runner.as_deref())
    }

    fn compat_items(&self) -> Vec<Item> {
        if self.opts_game().is_some_and(|g| steam_appid(g).is_some()) {
            return vec![Item::CRunner];
        }
        let c = self.prefs.get(&self.opts_game).compat;
        let proton = self.chosen_runner(&c).is_none_or(|r| r.kind == qs_library::runners::Kind::Proton);
        let mut v = vec![Item::CRunner];
        if proton {
            v.push(Item::CToggle(Switch::Dxvk));
        }
        v.extend([Switch::Sync, Switch::Fsr, Switch::MangoHud, Switch::GameMode].map(Item::CToggle));
        v
    }

    /// The options' details line: store, size on disk, last played.
    fn game_details(&self, g: &Game) -> String {
        let mut parts = vec![g.source.label().to_string()];
        if !g.installed {
            parts.push("Not installed".into());
        } else if g.source != qs_library::Source::Manual {
            match *self.opts_size.lock().unwrap() {
                Some(n) => parts.push(human_bytes(n)),
                None => parts.push("Measuring size".into()),
            }
        }
        if g.last_played > 0 {
            parts.push(format!("Played {}", ago(g.last_played * 1000)));
        }
        parts.join("  \u{B7}  ")
    }

    fn focused_game(&self) -> Option<&Game> {
        let i = match self.focus {
            Focus::Pick(i) => *self.picks.get(i)?,
            Focus::Grid(i) => *self.grid.get(i)?,
            _ => return None,
        };
        self.games.get(i)
    }

    /// The background art for the selection: `Some(None)` when it has none (fade to plain),
    /// `None` while it is still loading (keep what is showing).
    fn wanted_hero(&mut self) -> Option<Option<Pic>> {
        let game = match self.focus {
            Focus::Pick(_) | Focus::Grid(_) => Some(self.focused_game()?.clone()),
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
            Focus::Header(_) | Focus::Tab(_) => return None,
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
        let name = p.text(
            pos2(mono.right() + 16.0 * s, mono.center().y),
            Align2::LEFT_CENTER,
            "QS Launcher",
            font(24.0 * s, "semibold"),
            TEXT,
        );
        self.page_tabs(ui, p, pos2(name.right() + 44.0 * s, mono.center().y), s, clicks);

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
        if let Some(b) = &self.devices.battery {
            let c = if b.percent <= 15 { RED } else { TEXT };
            let tr = p.text(
                pos2(x, top + 22.0 * s),
                Align2::RIGHT_CENTER,
                format!("{}%", b.percent),
                font(16.0 * s, "ui"),
                c,
            );
            let ir = p.text(
                pos2(tr.left() - 8.0 * s, top + 22.0 * s),
                Align2::RIGHT_CENTER,
                battery_glyph(b.percent),
                font(20.0 * s, "icons"),
                c,
            );
            x = ir.left() - 22.0 * s;
        }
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

    /// Where a page's sliding content starts in the paint list (see `slide_end`).
    fn slide_start(p: &Painter) -> egui::layers::ShapeIdx {
        p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx())
    }

    /// Moves what was painted since `start` while the page slides in.
    fn slide_end(&self, p: &Painter, start: egui::layers::ShapeIdx, s: f32) {
        let Some((at, dir)) = self.page_since else { return };
        let t = at.elapsed().as_secs_f32() / SLIDE_T;
        if t >= 1.0 {
            return;
        }
        let dx = dir * (1.0 - ease_out(t)) * 140.0 * s;
        p.ctx().graphics_mut(|g| {
            let list = g.entry(p.layer_id());
            let end = list.next_idx();
            list.transform_range(start, end, egui::emath::TSTransform::from_translation(vec2(dx, 0.0)));
        });
    }

    /// The pages, LB / RB between them: the one shown is bright and underlined.
    fn page_tabs(&self, ui: &egui::Ui, p: &Painter, at: Pos2, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        let alpha = if self.overlay == Overlay::None { 1.0 } else { 0.5 };
        let bumper = |x: f32, l: &str| {
            let pill = Rect::from_min_size(pos2(x, at.y - 12.0 * s), vec2(34.0 * s, 24.0 * s));
            p.rect_filled(pill, 12.0 * s, Color32::from_white_alpha(22));
            p.text(pill.center(), Align2::CENTER_CENTER, l, font(11.0 * s, "bold"), with_alpha(DIM, alpha));
            pill.right()
        };
        let mut x = bumper(at.x, "LB") + 18.0 * s;
        for (page, label) in [(Screen::Home, "Home"), (Screen::Library, "Library")] {
            let on = self.screen == page;
            let galley = p.layout_no_wrap(label.into(), font(20.0 * s, if on { "semibold" } else { "ui" }), TEXT);
            let rect = Rect::from_min_size(pos2(x, at.y - galley.size().y / 2.0), galley.size());
            let hit = rect.expand2(vec2(10.0 * s, 10.0 * s));
            let hover = ui.rect_contains_pointer(hit);
            let k = ui.ctx().animate_bool_with_time(Id::unique(("page", label)), on, 0.2);
            let c = DIM.lerp_to_gamma(TEXT, if hover { k.max(0.6) } else { k });
            p.galley(rect.min, galley, with_alpha(c, alpha));
            if k > 0.0 {
                let w = rect.width() * k;
                let bar = Rect::from_center_size(pos2(rect.center().x, rect.bottom() + 8.0 * s), vec2(w, 3.0 * s));
                p.rect_filled(bar, 1.5 * s, with_alpha(self.tint(), alpha * k));
            }
            clicks.push((hit, Click::Page(page)));
            x = rect.right() + 22.0 * s;
        }
        bumper(x - 4.0 * s, "RB");
    }

    /// A dark band behind the button hints, so nothing shows through under them.
    fn hint_band(p: &Painter, r: Rect, s: f32) {
        let solid = r.bottom() - 92.0 * s;
        gradient(
            p,
            Rect::from_min_max(pos2(r.left(), solid - 70.0 * s), pos2(r.right(), solid)),
            Color32::TRANSPARENT,
            with_alpha(BG, 0.96),
            false,
        );
        p.rect_filled(Rect::from_min_max(pos2(r.left(), solid), r.max), 0.0, with_alpha(BG, 0.96));
    }

    /// Button hints along the bottom, console style.
    fn hints(&self, p: &Painter, r: Rect, s: f32, hints: &[(Button, &str)], alpha: f32) {
        let mut x = r.left() + 96.0 * s;
        let y = r.bottom() - 46.0 * s;
        for (b, label) in hints {
            let (c, l) = match b {
                Button::A => (PAD_A, "A"),
                Button::B => (PAD_B, "B"),
                Button::X => (PAD_X, "X"),
                Button::Y => (PAD_Y, "Y"),
                Button::View => (DIM, "VIEW"),
                Button::Menu => (DIM, "MENU"),
                Button::Lb => (DIM, "LB  RB"),
                Button::Rb => (DIM, "RB"),
                Button::Lt => (DIM, "LT  RT"),
                Button::Rt => (DIM, "RT"),
                _ => (DIM, "="),
            };
            // Face buttons are round; the others are labelled pills.
            let w = if l.len() == 1 { 30.0 * s } else { (16.0 + 10.0 * l.len() as f32) * s };
            let pill = Rect::from_min_size(pos2(x, y - 15.0 * s), vec2(w, 30.0 * s));
            let center = pill.center();
            p.rect_filled(pill, 15.0 * s, with_alpha(c, alpha));
            let size = if l.len() == 1 { 15.0 } else { 12.0 };
            p.text(center, Align2::CENTER_CENTER, l, font(size * s, "bold"), with_alpha(Color32::BLACK, alpha * 0.85));
            let tr = p.text(
                pos2(pill.right() + 9.0 * s, y),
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
        if self.game_at(key).is_some_and(|g| self.is_favourite(&g.id)) {
            let c = r.right_top() + vec2(-20.0, 20.0) * s.max(0.8);
            p.circle_filled(c, 15.0 * s.max(0.8), with_alpha(BG, 0.8 * appear));
            p.text(c, Align2::CENTER_CENTER, I_STAR, font(16.0 * s.max(0.8), "icons"), with_alpha(PAD_Y, appear));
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
        let slide = Self::slide_start(p);

        let left = r.left() + 96.0 * s;
        let view_w = r.width() - 2.0 * 96.0 * s;
        let has_resume = !self.views.is_empty();
        let (rw, rh, cw, ch, gap) = (320.0 * s, 180.0 * s, 160.0 * s, 240.0 * s, 22.0 * s);
        // Row labels sit well clear of the tiles (which grow when selected), and the selected row
        // always ends above the button hints.
        let (label_gap, caption_h) = (50.0 * s, 40.0 * s);
        let resume_label_y = 470.0 * s;
        let lib_label_y = if has_resume { resume_label_y + label_gap + rh + 40.0 * s } else { resume_label_y };
        let lib_bottom = lib_label_y + label_gap + ch + caption_h;
        let shift_target =
            if matches!(self.focus, Focus::Pick(_)) { (lib_bottom - (r.height() - 100.0 * s)).max(0.0) } else { 0.0 };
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
                let rect = Rect::from_min_size(pos2(x, y0 + resume_label_y + label_gap), vec2(rw, rh));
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

        row_label(p, lib_label_y, "Quick picks", 1.0);
        let sel = match self.focus {
            Focus::Pick(i) => i,
            _ => self.last_pick,
        };
        let count = self.picks.len() + 1;
        let off = Self::row_offset(ui, "picks", sel, cw, gap, view_w, count);
        let base = if has_resume { 0.12 } else { 0.05 };
        for i in 0..count {
            let x = left + i as f32 * (cw + gap) - off;
            if x > r.right() || x + cw < r.left() {
                continue;
            }
            let appear = ease_out((appear_t - base - i as f32 * 0.035) / 0.35);
            let rect = Rect::from_min_size(pos2(x, y0 + lib_label_y + label_gap), vec2(cw, ch));
            match self.picks.get(i).map(|&g| self.games[g].clone()) {
                Some(g) => {
                    let pic = self.art.get(g.cover.as_deref());
                    let tr = self.tile(ui, p, Focus::Pick(i), rect, pic, &g.title, appear, clicks);
                    self.download_bar(p, tr, &g.id, s, appear);
                    Self::caption(p, rect, &g.title, s, appear, self.focus == Focus::Pick(i));
                }
                None => self.all_games_tile(ui, p, Focus::Pick(i), rect, s, appear, clicks),
            }
        }
        self.downloads_card(p, r, s, overlay_k);

        // Bottom: hints.
        self.slide_end(p, slide, s);
        Self::hint_band(p, r, s);
        let mut hints: Vec<(Button, &str)> = match self.focus {
            Focus::Resume(_) => vec![(Button::A, "Resume"), (Button::X, "Close game")],
            Focus::Pick(i) if i < self.picks.len() => {
                let running = self.focused_game().and_then(|g| self.shell_session_cached(g)).is_some();
                if running { vec![(Button::A, "Resume"), (Button::X, "Close game")] } else { vec![(Button::A, "Play")] }
            }
            Focus::Pick(_) => vec![(Button::A, "Open library")],
            _ => vec![(Button::A, "Open")],
        };
        if self.game_at(self.focus).is_some() {
            hints.push((Button::Menu, "Options"));
        }
        hints.push((Button::Lb, "Pages"));
        if !matches!(self.focus, Focus::Header(_)) {
            hints.push((Button::Y, "Settings"));
        }
        if hints.len() < 5 {
            hints.push((Button::B, "Power"));
        }
        self.hints(p, r, s, &hints, 1.0 - overlay_k);

        if overlay_k > 0.0 {
            p.rect_filled(r, 0.0, with_alpha(Color32::BLACK, 0.55 * overlay_k));
        }
    }

    /// While the controller drives the mouse: say so, and how to stop.
    fn pointer_banner(&self, p: &Painter, r: Rect, s: f32) {
        let text = "Controller mouse is on.  Guide or Menu turns it off";
        let galley = p.layout_no_wrap(text.into(), font(16.0 * s, "semibold"), Color32::BLACK);
        let size = galley.size() + vec2(64.0 * s, 20.0 * s);
        let rect = Rect::from_center_size(pos2(r.center().x, r.top() + 66.0 * s), size);
        p.rect_filled(rect, size.y / 2.0, WARN);
        p.text(
            rect.left_center() + vec2(22.0 * s, 0.0),
            Align2::CENTER_CENTER,
            I_MOUSE,
            font(15.0 * s, "icons"),
            Color32::BLACK,
        );
        p.galley(rect.min + vec2(42.0 * s, 10.0 * s), galley, Color32::BLACK);
    }

    /// A game's name under its tile, cut short with an ellipsis if it doesn't fit.
    fn caption(p: &Painter, tile: Rect, title: &str, s: f32, alpha: f32, focused: bool) {
        let mut job = egui::text::LayoutJob::single_section(
            title.to_owned(),
            egui::TextFormat::simple(font(15.0 * s, if focused { "semibold" } else { "ui" }), TEXT),
        );
        job.wrap = egui::text::TextWrapping {
            max_width: tile.width(),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let galley = p.layout_job(job);
        let c = if focused { TEXT } else { DIM };
        p.galley(pos2(tile.center().x - galley.size().x / 2.0, tile.bottom() + 10.0 * s), galley, with_alpha(c, alpha));
    }

    /// A download's progress along the bottom of a game's tile.
    fn download_bar(&self, p: &Painter, tile: Rect, id: &str, s: f32, alpha: f32) {
        let Some(d) = self.downloads.iter().find(|d| d.id == id) else { return };
        let frac = if d.total > 0 { (d.done as f32 / d.total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let band = Rect::from_min_max(pos2(tile.left(), tile.bottom() - 46.0 * s), tile.max);
        gradient(p, band, Color32::TRANSPARENT, with_alpha(Color32::BLACK, 0.85 * alpha), false);
        let bar = Rect::from_min_size(
            pos2(tile.left() + 12.0 * s, tile.bottom() - 16.0 * s),
            vec2(tile.width() - 24.0 * s, 5.0 * s),
        );
        p.rect_filled(bar, 3.0 * s, with_alpha(Color32::from_white_alpha(60), alpha));
        p.rect_filled(
            Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height())),
            3.0 * s,
            with_alpha(ACCENT, alpha),
        );
        let label = if d.paused { "Paused".to_string() } else { format!("{}%", (frac * 100.0) as u32) };
        p.text(
            pos2(bar.left(), bar.top() - 6.0 * s),
            Align2::LEFT_BOTTOM,
            I_DOWNLOAD,
            font(13.0 * s, "icons"),
            with_alpha(TEXT, alpha),
        );
        p.text(
            pos2(bar.left() + 20.0 * s, bar.top() - 5.0 * s),
            Align2::LEFT_BOTTOM,
            label,
            font(13.0 * s, "semibold"),
            with_alpha(TEXT, alpha),
        );
    }

    /// The last tile of Quick picks: the whole library.
    #[allow(clippy::too_many_arguments)]
    fn all_games_tile(
        &mut self,
        ui: &egui::Ui,
        p: &Painter,
        key: Focus,
        rect: Rect,
        s: f32,
        appear: f32,
        clicks: &mut Vec<(Rect, Click)>,
    ) {
        let tr = self.tile(ui, p, key, rect, None, "", appear, clicks);
        p.rect_filled(tr, 14.0 * s, with_alpha(Color32::from_rgb(30, 36, 52), appear));
        p.text(
            tr.center() - vec2(0.0, 22.0 * s),
            Align2::CENTER_CENTER,
            I_LIBRARY,
            font(44.0 * s, "icons"),
            with_alpha(TEXT, appear),
        );
        p.text(
            tr.center() + vec2(0.0, 30.0 * s),
            Align2::CENTER_CENTER,
            "All games",
            font(19.0 * s, "semibold"),
            with_alpha(TEXT, appear),
        );
        p.text(
            tr.center() + vec2(0.0, 56.0 * s),
            Align2::CENTER_CENTER,
            format!("{}", self.games.len()),
            font(15.0 * s, "ui"),
            with_alpha(DIM, appear),
        );
        if self.focus == key {
            p.rect_stroke(tr, 14.0 * s, Stroke::new(3.0 * s, with_alpha(Color32::WHITE, appear)), StrokeKind::Outside);
        }
    }

    /// Downloads in progress, top right under the clock.
    fn downloads_card(&self, p: &Painter, r: Rect, s: f32, overlay_k: f32) {
        if self.downloads.is_empty() {
            return;
        }
        let a = 1.0 - overlay_k;
        let w = 400.0 * s;
        let row_h = 58.0 * s;
        let shown: Vec<_> = self.downloads.iter().take(3).collect();
        let card = Rect::from_min_size(
            pos2(r.right() - 96.0 * s - w, r.top() + 118.0 * s),
            vec2(w, 46.0 * s + row_h * shown.len() as f32),
        );
        p.rect_filled(card, 16.0 * s, with_alpha(GLASS, 0.9 * a));
        p.text(
            card.min + vec2(18.0 * s, 14.0 * s),
            Align2::LEFT_TOP,
            I_DOWNLOAD,
            font(15.0 * s, "icons"),
            with_alpha(TEXT, a),
        );
        p.text(
            card.min + vec2(42.0 * s, 12.0 * s),
            Align2::LEFT_TOP,
            "Downloads",
            font(16.0 * s, "semibold"),
            with_alpha(TEXT, a),
        );
        let mut y = card.top() + 44.0 * s;
        for d in shown {
            let frac = if d.total > 0 { (d.done as f32 / d.total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let state = if d.paused {
                "Paused".to_string()
            } else if d.total == 0 {
                "Queued".to_string()
            } else {
                format!("{}%  of {}", (frac * 100.0) as u32, human_bytes(d.total))
            };
            let title = if d.update { format!("{} (update)", d.title) } else { d.title.clone() };
            let galley = p.layout(title, font(15.0 * s, "ui"), TEXT, w - 150.0 * s);
            p.galley(pos2(card.left() + 18.0 * s, y), galley, with_alpha(TEXT, a));
            p.text(
                pos2(card.right() - 18.0 * s, y),
                Align2::RIGHT_TOP,
                state,
                font(13.0 * s, "ui"),
                with_alpha(DIM, a),
            );
            let bar = Rect::from_min_size(pos2(card.left() + 18.0 * s, y + 28.0 * s), vec2(w - 36.0 * s, 5.0 * s));
            p.rect_filled(bar, 3.0 * s, with_alpha(Color32::from_white_alpha(40), a));
            p.rect_filled(
                Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height())),
                3.0 * s,
                with_alpha(ACCENT, a),
            );
            y += row_h;
        }
    }

    /// The Library: search, filters and every game in a grid.
    fn library(&mut self, ui: &egui::Ui, p: &Painter, r: Rect, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        let appear_t = self.mode_since.elapsed().as_secs_f32();
        let overlay_k = ui.ctx().animate_bool_with_time(Id::unique("overlay"), self.overlay != Overlay::None, 0.2);
        self.ambience(p, r, 1.0);
        self.hero_art(p, r, 0.35 * (1.0 - 0.3 * overlay_k));
        p.rect_filled(r, 0.0, with_alpha(BG, 0.35));
        self.header(ui, p, r, s, clicks);
        let slide = Self::slide_start(p);
        let left = r.left() + 96.0 * s;
        let view_w = r.width() - 2.0 * 96.0 * s;

        // Title and count.
        let installed = self.games.iter().filter(|g| g.installed).count();
        let title_r =
            p.text(pos2(left, r.top() + 128.0 * s), Align2::LEFT_TOP, "Library", font(40.0 * s, "bold"), TEXT);
        p.text(
            pos2(title_r.right() + 18.0 * s, title_r.bottom() - 8.0 * s),
            Align2::LEFT_BOTTOM,
            format!("{} games, {installed} installed", self.games.len()),
            font(17.0 * s, "ui"),
            DIM,
        );

        // Search box, then the filters (scrolling sideways to keep the selected one in view).
        let y = r.top() + 200.0 * s;
        let h = 46.0 * s;
        let search_w = 330.0 * s;
        let search = Rect::from_min_size(pos2(left, y), vec2(search_w, h));
        let focused = self.focus == Focus::Tab(0) && self.overlay == Overlay::None;
        p.rect_filled(search, h / 2.0, Color32::from_white_alpha(if focused { 235 } else { 22 }));
        let fg = if focused { BG } else { TEXT };
        p.text(search.left_center() + vec2(20.0 * s, 0.0), Align2::LEFT_CENTER, I_SEARCH, font(17.0 * s, "icons"), fg);
        let (txt, c) = if self.query.is_empty() {
            ("Search".to_string(), if focused { BG } else { DIM })
        } else {
            (self.query.clone(), fg)
        };
        let clip = p.with_clip_rect(search.shrink(4.0));
        clip.text(search.left_center() + vec2(50.0 * s, 0.0), Align2::LEFT_CENTER, txt, font(18.0 * s, "ui"), c);
        clicks.push((search, Click::Focus(Focus::Tab(0))));

        let chips_left = search.right() + 18.0 * s;
        let sel = self.tab_index();
        let widths: Vec<f32> = self
            .tabs
            .iter()
            .map(|t| p.layout_no_wrap(t.clone(), font(17.0 * s, "semibold"), TEXT).size().x + 40.0 * s)
            .collect();
        let before: f32 = widths.iter().take(sel).map(|w| w + 10.0 * s).sum();
        let room = r.right() - 96.0 * s - chips_left;
        let target = (before - room * 0.4).max(0.0);
        let scroll = ui.ctx().animate_value_with_time(Id::unique("tabs"), target, 0.25);
        let chip_clip = p.with_clip_rect(Rect::from_min_max(
            pos2(chips_left, y - 10.0 * s),
            pos2(r.right() - 60.0 * s, y + h + 10.0 * s),
        ));
        let mut x = chips_left - scroll;
        for (i, t) in self.tabs.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(x, y), vec2(widths[i], h));
            let chosen = i == sel;
            let focused = self.focus == Focus::Tab(i + 1) && self.overlay == Overlay::None;
            let fill = if focused {
                Color32::WHITE
            } else if chosen {
                with_alpha(ACCENT, 0.9)
            } else {
                Color32::from_white_alpha(18)
            };
            chip_clip.rect_filled(rect, h / 2.0, fill);
            chip_clip.text(
                rect.center(),
                Align2::CENTER_CENTER,
                t,
                font(17.0 * s, "semibold"),
                if focused { BG } else { TEXT },
            );
            clicks.push((rect, Click::Focus(Focus::Tab(i + 1))));
            x = rect.right() + 10.0 * s;
        }

        // The grid.
        let (cw, ch, gap) = (180.0 * s, 270.0 * s, 26.0 * s);
        let cols = (((view_w + gap) / (cw + gap)).floor() as usize).max(1);
        self.grid_cols = cols;
        let top = y + h + 40.0 * s;
        let row_h = ch + 40.0 * s + gap;
        let sel = match self.focus {
            Focus::Grid(i) => i,
            _ => 0,
        };
        let rows_visible = ((r.bottom() - 110.0 * s - top) / row_h).floor().max(1.0);
        let row = (sel / cols) as f32;
        // Scroll a row at a time, keeping the selected row fully in view.
        let first_row = self.grid_first.min(row).max(row - rows_visible + 1.0).max(0.0);
        self.grid_first = first_row;
        let target = first_row * row_h;
        let scroll = ui.ctx().animate_value_with_time(Id::unique("grid"), target, 0.25);
        let grid_clip = p
            .with_clip_rect(Rect::from_min_max(pos2(r.left(), top - 30.0 * s), pos2(r.right(), r.bottom() - 96.0 * s)));
        if self.grid.is_empty() {
            let msg = if self.query.is_empty() { "Nothing here." } else { "No games match your search." };
            p.text(pos2(left, top + 10.0 * s), Align2::LEFT_TOP, msg, font(20.0 * s, "ui"), DIM);
        }
        let first = ((scroll / row_h).floor() as usize).saturating_sub(1) * cols;
        let last = (first + (rows_visible as usize + 3) * cols).min(self.grid.len());
        for i in first..last {
            let g = self.games[self.grid[i]].clone();
            let (c, rw) = (i % cols, i / cols);
            let rect =
                Rect::from_min_size(pos2(left + c as f32 * (cw + gap), top + rw as f32 * row_h - scroll), vec2(cw, ch));
            let appear = ease_out((appear_t - 0.04 - (i - first) as f32 * 0.012) / 0.3);
            let pic = self.art.get(g.cover.as_deref());
            let tr = self.tile(ui, &grid_clip, Focus::Grid(i), rect, pic, &g.title, appear, clicks);
            Self::caption(&grid_clip, rect, &g.title, s, appear, self.focus == Focus::Grid(i));
            if !g.installed && !self.downloads.iter().any(|d| d.id == g.id) {
                // Not on this PC: a little darker, with a download badge.
                grid_clip.rect_filled(tr, 14.0 * s, with_alpha(Color32::BLACK, 0.35 * appear));
                let badge = Rect::from_min_size(tr.right_top() + vec2(-44.0 * s, 10.0 * s), vec2(34.0 * s, 34.0 * s));
                grid_clip.circle_filled(badge.center(), 17.0 * s, with_alpha(GLASS, appear));
                grid_clip.text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    I_DOWNLOAD,
                    font(16.0 * s, "icons"),
                    with_alpha(TEXT, appear),
                );
            }
            self.download_bar(&grid_clip, tr, &g.id, s, appear);
        }

        // Bottom: hints.
        self.slide_end(p, slide, s);
        Self::hint_band(p, r, s);
        let a_label = match self.focused_game() {
            Some(g) if self.shell_session_cached(g).is_some() => "Resume",
            Some(g) if g.installed => "Play",
            Some(g) if self.downloads.iter().any(|d| d.id == g.id) => "Downloading",
            Some(_) => "Install",
            None if self.focus == Focus::Tab(0) => "Search",
            None => "Choose",
        };
        let sort = if self.sort_az { "Sort: A to Z" } else { "Sort: Recent" };
        let mut hints = vec![
            (Button::A, a_label),
            (Button::Y, "Search"),
            (Button::Lt, "Filter"),
            (Button::View, sort),
            (Button::Lb, "Pages"),
        ];
        if self.game_at(self.focus).is_some() {
            hints.insert(1, (Button::Menu, "Options"));
        }
        self.hints(p, r, s, &hints, 1.0 - overlay_k);
        if overlay_k > 0.0 {
            p.rect_filled(r, 0.0, with_alpha(Color32::BLACK, 0.55 * overlay_k));
        }
    }

    /// The on-screen keyboard for the Library search.
    fn keyboard_card(&mut self, p: &Painter, r: Rect, s: f32, clicks: &mut Vec<(Rect, Click)>) {
        if self.overlay != Overlay::Keyboard {
            return;
        }
        let k = ease_out(self.overlay_since.elapsed().as_secs_f32() / 0.22);
        let key = 72.0 * s;
        let gap = 8.0 * s;
        let w = 10.0 * key + 9.0 * gap + 48.0 * s;
        let h = 5.0 * key + 4.0 * gap + 140.0 * s;
        let card = Rect::from_min_size(
            pos2(r.center().x - w / 2.0, r.bottom() - h - 110.0 * s + (1.0 - k) * 30.0 * s),
            vec2(w, h),
        );
        clicks.push((r, Click::Dismiss));
        glow(p, card, 22.0 * s, with_alpha(Color32::BLACK, 0.7 * k), 60.0 * s);
        p.rect_filled(card, 22.0 * s, with_alpha(GLASS, k));
        clicks.push((card, Click::Backdrop));
        // What's typed so far.
        let field = Rect::from_min_size(card.min + vec2(24.0 * s, 24.0 * s), vec2(w - 48.0 * s, 56.0 * s));
        p.rect_filled(field, 14.0 * s, with_alpha(Color32::from_white_alpha(20), k));
        // The Library search, or (typing into another program's window) plain text.
        let typing = self.typing();
        let args = self.own_text();
        let (text, hint, note) = if typing {
            (&self.typed, "Type, then Done", "Done types it into the window".to_string())
        } else if self.title_for.is_some() {
            (&self.typed, "The game's name", "Done adds it".to_string())
        } else if args {
            (&self.typed, "Launch arguments, e.g. -dx11", "Done saves them".to_string())
        } else {
            (&self.query, "Type a game's name", format!("{} found", self.grid.len()))
        };
        let typing = typing || args;
        if !typing {
            p.text(
                field.left_center() + vec2(20.0 * s, 0.0),
                Align2::LEFT_CENTER,
                I_SEARCH,
                font(18.0 * s, "icons"),
                with_alpha(DIM, k),
            );
        }
        let shown = if text.is_empty() { hint.to_string() } else { format!("{text}|") };
        let c = if text.is_empty() { DIM } else { TEXT };
        p.text(
            field.left_center() + vec2(if typing { 20.0 } else { 54.0 } * s, 0.0),
            Align2::LEFT_CENTER,
            shown,
            font(22.0 * s, "ui"),
            with_alpha(c, k),
        );
        p.text(
            field.right_center() - vec2(20.0 * s, 0.0),
            Align2::RIGHT_CENTER,
            note,
            font(15.0 * s, "ui"),
            with_alpha(DIM, k),
        );
        let top = field.bottom() + 24.0 * s;
        let x0 = card.left() + 24.0 * s;
        let paint_key =
            |p: &Painter, rect: Rect, label: &str, glyph: bool, at: (usize, usize), clicks: &mut Vec<(Rect, Click)>| {
                let focused = self.kb == at;
                p.rect_filled(
                    rect,
                    12.0 * s,
                    with_alpha(if focused { Color32::WHITE } else { Color32::from_white_alpha(16) }, k),
                );
                let fg = if focused { BG } else { TEXT };
                let f = if glyph {
                    font(22.0 * s, "icons")
                } else if label.len() > 1 {
                    font(18.0 * s, "semibold")
                } else {
                    font(26.0 * s, "semibold")
                };
                p.text(rect.center(), Align2::CENTER_CENTER, label, f, with_alpha(fg, k));
                clicks.push((rect, Click::Key(at.0, at.1)));
            };
        for (ri, row) in KEYS.iter().enumerate() {
            for (ci, ch) in row.chars().enumerate() {
                let rect = Rect::from_min_size(
                    pos2(x0 + ci as f32 * (key + gap), top + ri as f32 * (key + gap)),
                    vec2(key, key),
                );
                paint_key(p, rect, &ch.to_string(), false, (ri, ci), clicks);
            }
        }
        let wide = (10.0 * key + 9.0 * gap - 3.0 * gap) / 4.0;
        for (ci, label) in KEY_ROW.iter().enumerate() {
            let rect =
                Rect::from_min_size(pos2(x0 + ci as f32 * (wide + gap), top + 4.0 * (key + gap)), vec2(wide, key));
            let (text, glyph) = match *label {
                "Delete" => (I_BACKSPACE.to_string(), true),
                l => (l.to_string(), false),
            };
            paint_key(p, rect, &text, glyph, (4, ci), clicks);
        }
        self.hints(
            p,
            r,
            s,
            &[(Button::A, "Type"), (Button::X, "Delete"), (Button::Y, "Space"), (Button::B, "Done")],
            k,
        );
    }

    /// The session (by library id) without touching the core lock.
    fn shell_session_cached(&self, g: &Game) -> Option<u64> {
        self.views.iter().find(|v| v.game.as_deref() == Some(g.id.as_str())).map(|v| v.id)
    }

    /// Logo (or name) and state of the selected game, over the hero art.
    fn info(&mut self, p: &Painter, at: Pos2, s: f32) {
        let (game, view) = match self.focus {
            Focus::Pick(_) | Focus::Grid(_) => {
                let g = self.focused_game().cloned();
                let v = g
                    .as_ref()
                    .and_then(|g| self.views.iter().find(|v| v.game.as_deref() == Some(g.id.as_str())).cloned());
                (g, v)
            }
            Focus::Resume(i) => {
                let v = self.views.get(i).cloned();
                (v.as_ref().and_then(|v| self.game_of_view(v).cloned()), v)
            }
            Focus::Header(_) | Focus::Tab(_) => return,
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
            None => match &game {
                Some(g) if self.downloads.iter().any(|d| d.id == g.id) => chips.push(("Downloading".into(), ACCENT)),
                Some(g) if !g.installed => chips.push(("Not installed".into(), DIM)),
                _ => chips.push(("Ready to play".into(), DIM)),
            },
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
        first: usize,
        alpha: f32,
        clicks: &mut Vec<(Rect, Click)>,
    ) -> f32 {
        let mut y = top_left.y;
        for (i, item) in items.iter().enumerate().map(|(i, it)| (first + i, it)) {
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
        if matches!(self.overlay, Overlay::None | Overlay::Keyboard) {
            return;
        }
        let k = ease_out(self.overlay_since.elapsed().as_secs_f32() / 0.22);
        let _ = ui;
        clicks.push((r, Click::Dismiss));
        let mut items = self.overlay_items();
        // A long folder: the rows around the selection.
        let mut first = 0;
        if self.overlay == Overlay::Files {
            first = self.sel.saturating_sub(FILE_ROWS / 2).min(items.len().saturating_sub(FILE_ROWS));
            items = items.into_iter().skip(first).take(FILE_ROWS).collect();
        }
        let game = if matches!(self.overlay, Overlay::Game | Overlay::Compat) { self.opts_game() } else { None };
        let details = match self.overlay {
            Overlay::Files => Some(self.files_dir.display().to_string()),
            Overlay::Compat => game.map(|g| g.title.clone()),
            _ => game.map(|g| self.game_details(g)),
        };
        let (title, width, anchor) = match (self.overlay, game) {
            (Overlay::Files, _) => {
                let t = if self.files_after.is_some() { "Pick the game's program" } else { "Add a game" };
                (t.to_string(), 720.0 * s, pos2(r.center().x - 360.0 * s, r.top() + 90.0 * s))
            }
            (Overlay::Tools, _) => {
                ("Compatibility tools".to_string(), 640.0 * s, pos2(r.center().x - 320.0 * s, r.top() + 110.0 * s))
            }
            (Overlay::Compat, Some(_)) => {
                ("Compatibility".to_string(), 640.0 * s, pos2(r.center().x - 320.0 * s, r.top() + 130.0 * s))
            }
            (Overlay::Power, _) => {
                ("Power".to_string(), 440.0 * s, pos2(r.right() - 96.0 * s - 440.0 * s, r.top() + 112.0 * s))
            }
            (Overlay::Game, Some(g)) => {
                (g.title.clone(), 600.0 * s, pos2(r.center().x - 300.0 * s, r.top() + 150.0 * s))
            }
            _ => ("Settings".to_string(), 640.0 * s, pos2(r.center().x - 320.0 * s, r.top() + 110.0 * s)),
        };
        let extra = if details.is_some() { 32.0 * s } else { 0.0 };
        let rows_h: f32 =
            items.iter().map(|i| if self.item_label(i).2.is_some() { 76.0 } else { 64.0 }).sum::<f32>() * s;
        let card =
            Rect::from_min_size(anchor + vec2(0.0, (1.0 - k) * -14.0 * s), vec2(width, rows_h + 96.0 * s + extra));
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
            &title,
            font(26.0 * s, "bold"),
            with_alpha(TEXT, k),
        );
        if let Some(mut d) = details {
            // A long folder path: its end, which says where you are.
            let fits = |t: &str| p.layout_no_wrap(t.into(), font(16.0 * s, "ui"), DIM).size().x <= width - 56.0 * s;
            while !fits(&d) {
                // Drop the first folder of what is left.
                let rest = d.trim_start_matches('…');
                let Some(cut) = rest.char_indices().skip(1).find(|(_, c)| matches!(c, '/' | '\\')).map(|(i, _)| i)
                else {
                    break;
                };
                d = format!("…{}", &rest[cut..]);
            }
            p.text(card.min + vec2(28.0 * s, 66.0 * s), Align2::LEFT_TOP, d, font(16.0 * s, "ui"), with_alpha(DIM, k));
        }
        // The card itself shouldn't dismiss: register it after the full-screen dismiss area.
        clicks.push((card, Click::Backdrop));
        self.menu(p, card.min + vec2(16.0 * s, 76.0 * s + extra), width - 32.0 * s, s, &items, first, k, clicks);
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
        let cr =
            p.text(pos2(pr.right() - pad, y + 16.0 * s), Align2::RIGHT_CENTER, clock(), font(30.0 * s, "light"), TEXT);
        if let Some(b) = &self.devices.battery {
            let c = if b.percent <= 15 { RED } else { DIM };
            let tr = p.text(
                cr.left_center() - vec2(18.0 * s, 0.0),
                Align2::RIGHT_CENTER,
                format!("{}%", b.percent),
                font(15.0 * s, "ui"),
                c,
            );
            p.text(
                tr.left_center() - vec2(6.0 * s, 0.0),
                Align2::RIGHT_CENTER,
                battery_glyph(b.percent),
                font(18.0 * s, "icons"),
                c,
            );
        }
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
        self.menu(p, pos2(pr.left() + pad - 12.0 * s, y), panel_w - 2.0 * pad + 24.0 * s, s, &items, 0, 1.0, clicks);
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
            "QS Launcher steps aside when the game opens. Store asking for something? X shows it (the controller works as a mouse, Y types), Guide comes back.",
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
        preview_tick(&ctx);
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
            views.sort_by_key(|v| std::cmp::Reverse(v.frozen_at_ms.unwrap_or(u64::MAX)));
            self.views = views;
            self.memory = core.memory;
            self.boot_into_launcher = core.settings.boot_into_launcher;
            self.backdrop = core.settings.launcher_backdrop;
        }
        if let Ok(g) = self.shell.games.try_lock()
            && *g != self.games
        {
            self.games = g.clone();
        }
        if let Ok(d) = self.shell.downloads.try_lock() {
            self.downloads = d.clone();
        }
        if let Ok(d) = self.shell.devices.try_lock() {
            self.devices = d.clone();
        }
        self.rebuild_lists();
        // Preview of the Library screen (QS_PREVIEW_SCREEN=library), once the games are in.
        static PREVIEW_LIBRARY: std::sync::Once = std::sync::Once::new();
        if preview().is_some()
            && self.mode == Mode::Home
            && !self.games.is_empty()
            && std::env::var("QS_PREVIEW_SCREEN").is_ok_and(|v| v == "library")
        {
            PREVIEW_LIBRARY.call_once(|| self.open_library());
        }
        // QS_PREVIEW_SCREEN=compat: the Compatibility page (Linux), for the first game.
        if preview().is_some()
            && self.mode == Mode::Home
            && !self.picks.is_empty()
            && std::env::var("QS_PREVIEW_SCREEN").is_ok_and(|v| v == "compat")
        {
            PREVIEW_LIBRARY.call_once(|| {
                self.open_options(Focus::Pick(0));
                self.activate(Item::GCompat);
            });
        }
        // QS_PREVIEW_SCREEN=tools: Settings → Compatibility tools (Linux).
        if preview().is_some()
            && self.mode == Mode::Home
            && !self.games.is_empty()
            && std::env::var("QS_PREVIEW_SCREEN").is_ok_and(|v| v == "tools" || v == "files")
        {
            PREVIEW_LIBRARY.call_once(|| {
                self.open_overlay(Overlay::Settings);
                let files = std::env::var("QS_PREVIEW_SCREEN").is_ok_and(|v| v == "files");
                self.activate(if files { Item::AddGame } else { Item::Tools });
            });
        }
        // QS_PREVIEW_SCREEN=options: a favourite game's options (the favourite isn't saved).
        if preview().is_some()
            && self.mode == Mode::Home
            && self.picks.len() > 1
            && std::env::var("QS_PREVIEW_SCREEN").is_ok_and(|v| v == "options")
        {
            PREVIEW_LIBRARY.call_once(|| {
                let id = self.games[self.picks[1]].id.clone();
                self.prefs.update(&id, |o| o.favourite = true);
                self.rebuild_lists();
                self.open_options(Focus::Pick(0));
            });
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
            Focus::Pick(_) | Focus::Grid(_) => self.focused_game().and_then(|g| self.session_of(g)),
            Focus::Header(_) | Focus::Tab(_) => None,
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
            if matches!(was, Mode::Typing { .. }) {
                self.overlay = Overlay::None;
            }
            match &mode {
                Mode::Home => {
                    self.overlay = Overlay::None;
                    // Back from a game's installer: pick the game's program.
                    if let Some(dir) = self.files_later.take() {
                        self.open_files(dir);
                    }
                    if !matches!(was, Mode::Home) {
                        self.screen = Screen::Home;
                        let f = if self.views.is_empty() { Focus::Pick(0) } else { Focus::Resume(0) };
                        self.set_focus(f);
                        self.focus_since = Instant::now();
                    }
                }
                Mode::Panel { id } => {
                    let id = *id;
                    self.load_frame(id);
                }
                Mode::Typing { .. } => {
                    self.typed.clear();
                    self.kb = (1, 0);
                    self.open_overlay(Overlay::Keyboard);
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

        let (nr, np, ng) = (self.views.len(), self.picks.len(), self.grid.len());
        match self.focus {
            Focus::Resume(_) if nr == 0 => self.set_focus(Focus::Pick(0)),
            Focus::Resume(i) if i >= nr => self.set_focus(Focus::Resume(nr - 1)),
            Focus::Pick(i) if i > np => self.set_focus(Focus::Pick(np)),
            Focus::Grid(_) if ng == 0 => self.set_focus(Focus::Tab(self.tab_index() + 1)),
            Focus::Grid(i) if i >= ng => self.set_focus(Focus::Grid(ng - 1)),
            Focus::Tab(i) if i > self.tabs.len() => self.set_focus(Focus::Tab(self.tabs.len())),
            // A screen's focus left over on the other screen.
            Focus::Tab(_) | Focus::Grid(_) if self.screen == Screen::Home => {
                self.set_focus(Focus::Pick(self.last_pick.min(np)))
            }
            Focus::Resume(_) | Focus::Pick(_) if self.screen == Screen::Library => {
                self.set_focus(Focus::Tab(self.tab_index() + 1))
            }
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
        if self.mode == Mode::Home && self.own_text() && self.overlay == Overlay::Keyboard {
            // A real keyboard types the launch arguments (or a game's name) directly.
            let (typed, back, enter, esc) = ctx.input(|i| {
                let typed: String = i
                    .events
                    .iter()
                    .filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None })
                    .collect();
                (
                    typed,
                    i.key_pressed(egui::Key::Backspace),
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if ctx.current_pass_index() == 0 {
                self.typed.push_str(&typed);
                if back {
                    self.type_key("Delete");
                }
                if enter {
                    self.type_key("Done");
                } else if esc {
                    self.close_keyboard(None);
                }
            }
        } else if self.mode == Mode::Home
            && self.screen == Screen::Library
            && matches!(self.overlay, Overlay::None | Overlay::Keyboard)
        {
            // A real keyboard types into the search directly.
            let (typed, back, done) = ctx.input(|i| {
                let typed: String = i
                    .events
                    .iter()
                    .filter_map(|e| if let egui::Event::Text(t) = e { Some(t.as_str()) } else { None })
                    .collect();
                (
                    typed,
                    i.key_pressed(egui::Key::Backspace),
                    i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape),
                )
            });
            let typing = self.overlay == Overlay::Keyboard;
            let first_pass = ctx.current_pass_index() == 0;
            if !typed.is_empty() && first_pass {
                if !typing {
                    self.open_overlay(Overlay::Keyboard);
                }
                self.query.push_str(&typed);
                self.rebuild_lists();
            }
            if (typing || !typed.is_empty()) && first_pass {
                if back {
                    self.type_key("Delete");
                }
                if done {
                    self.overlay = Overlay::None;
                }
            } else {
                buttons.extend(self.keyboard(&ctx));
            }
        } else {
            buttons.extend(self.keyboard(&ctx));
        }
        // Like a console: no mouse pointer while the controller is in use; moving the mouse brings it back.
        if !buttons.is_empty() {
            self.hide_cursor = true;
        }
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_pressed()) {
            self.hide_cursor = false;
        }
        if self.hide_cursor && !self.shell.pointer() {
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
            Mode::Home | Mode::Away | Mode::Typing { .. } => {
                match self.screen {
                    Screen::Home => self.home(ui, &p, r, s, &mut clicks),
                    Screen::Library => self.library(ui, &p, r, s, &mut clicks),
                }
                self.overlay_card(ui, &p, r, s, &mut clicks);
                self.keyboard_card(&p, r, s, &mut clicks);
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
        let pointer = self.shell.pointer();
        if pointer != self.pointer_was {
            self.pointer_was = pointer;
            self.shell.say(if pointer { "Controller mouse on" } else { "Controller mouse off" });
        }
        if pointer && self.mode != Mode::Away {
            self.pointer_banner(&p, r, s);
        }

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
                Click::Key(row, col) => {
                    self.kb = (*row, *col);
                    self.on_button(Button::A);
                }
                Click::Backdrop => {
                    if let Mode::Panel { id } = self.mode {
                        self.spawn(move |s| s.back_to_game(id));
                    }
                }
                Click::Page(page) => {
                    if self.mode == Mode::Home && self.overlay == Overlay::None {
                        let from_right = *page == Screen::Library;
                        self.go_to_page(*page, from_right);
                    }
                }
                Click::Dismiss => {
                    if self.typing() || self.own_text() {
                        self.close_keyboard(None);
                    } else if self.overlay != Overlay::None {
                        self.overlay = Overlay::None;
                    }
                }
            }
        }

        // Right-click on a game tile: its options.
        if resp.secondary_clicked()
            && self.mode == Mode::Home
            && self.overlay == Overlay::None
            && let Some(pos) = resp.interact_pointer_pos()
            && let Some((_, Click::Focus(f))) = clicks.iter().rev().find(|(rect, _)| rect.contains(pos))
        {
            let f = *f;
            if self.game_at(f).is_some() {
                self.set_focus(f);
                self.open_options(f);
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

/// Fallback icons: Fluent UI System Icons (MIT, Microsoft) at Segoe Fluent Icons code points.
const QS_ICONS: &[u8] = include_bytes!("../assets/qs-icons.ttf");

/// Segoe UI Variable for text, Segoe Fluent Icons for icons (both ship with Windows 11; older
/// Segoe fonts are the fallback, then built-in fonts and [`QS_ICONS`]). Every family is defined
/// even if a file is missing.
fn fonts(ctx: &egui::Context) {
    let mut defs = egui::FontDefinitions::default();
    // QS_FONT_DIRS replaces the font folders (empty: egui's built-in fonts), for previews.
    let dirs: Vec<std::path::PathBuf> = match std::env::var_os("QS_FONT_DIRS") {
        Some(v) => std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect(),
        None => os::shell::font_dirs(),
    };
    let read = |file: &str| dirs.iter().find_map(|d| std::fs::read(d.join(file)).ok());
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
    let mut has_icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    if !has_icons {
        // Without Segoe (Linux, or older Windows): the same icons from Fluent UI System Icons,
        // at the same code points (assets/qs-icons.ttf, built by scripts/fonts/qs-icons.py).
        defs.font_data.insert("icons".into(), Arc::new(egui::FontData::from_static(QS_ICONS)));
        has_icons = true;
    }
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
    let preview = preview().is_some();
    if !preview && !instance::single(r"Local\QS-Launcher-app") {
        // Already running: bring it up.
        if let Ok(f) = pipe::connect(&pipe::name(), Duration::from_secs(2)) {
            let mut c = Conn::new(f);
            let _ = c.send(&Request::Show);
            let _ = c.recv::<Reply>();
        }
        return;
    }
    // The QuickSwitch tray app may be running the engine: it hands over and exits.
    if !preview && !instance::claim(Duration::from_secs(8)) {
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
    if !preview {
        let _ = autostart::apply(&settings);
        qs_engine::setup_notifications();
    }
    let shell = Shell::new(core.clone(), repaint);

    let s = shell.clone();
    let s2 = shell.clone();
    if !preview {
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
    }

    // The library (read again when asked), Steam downloads, sound outputs and the controller's battery.
    let s = shell.clone();
    std::thread::Builder::new().name("library".into()).spawn(move || s.library_loop()).expect("spawn library thread");

    // Controller: Guide is handled right here (the window may be hidden and not drawing);
    // everything else goes to the UI while it is showing.
    let (pad_tx, pad_rx) = channel();
    let (ui_tx, ui_rx) = channel();
    if !preview {
        pad::spawn(pad_tx, || {});
    }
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
                } else if b == Button::Y && s.pointer() {
                    // The controller mouse's keyboard, where the system has none (gamescope).
                    let s = s.clone();
                    std::thread::spawn(move || s.start_typing());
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

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("QS Launcher")
        .with_decorations(false)
        .with_inner_size([1280.0, 720.0])
        .with_icon(egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 });
    viewport = if preview {
        // A 1920x1080 screen at 125%, like a laptop on a TV.
        viewport.with_visible(true).with_position([0.0, 0.0]).with_inner_size([1536.0, 864.0])
    } else if os::shell::PLACES_WINDOW {
        // Starts hidden: the shell shows it (Home) or tucks it behind the game in front
        // without taking focus from it.
        viewport.with_visible(false)
    } else {
        // gamescope (or the desktop) places it: full screen from the start.
        viewport.with_visible(true).with_fullscreen(std::env::var_os("QS_WINDOWED").is_none())
    };
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let result = eframe::run_native(
        "QS Launcher",
        options,
        Box::new(move |cc| {
            let _ = UI_CTX.set(cc.egui_ctx.clone());
            fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            if let Some(w) = cc.window_handle().ok().and_then(|h| window_id(h.as_raw())) {
                shell.set_window(w);
            }
            // Started while a game is being played (e.g. handed over from the tray app): stay out
            // of the way until Guide. Otherwise open Home. Either way, console mode.
            if preview {
                shell.preview_home();
            } else if shell.game_is_in_front() {
                shell.enter_console();
                shell.step_aside();
            } else {
                shell.show_home();
            }

            let hotkeys = if preview { None } else { GlobalHotKeyManager::new().ok() };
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
                screen: Screen::Home,
                last_resume: 0,
                last_pick: 0,
                last_grid: 0,
                home_focus: None,
                library_focus: None,
                page_since: None,
                prefs: qs_store::GamePrefs::load(),
                opts_game: String::new(),
                opts_from: Focus::Pick(0),
                opts_size: Arc::default(),
                args_for: None,
                files_dir: PathBuf::new(),
                files: Vec::new(),
                title_for: None,
                files_after: None,
                files_later: None,
                runners: Vec::new(),
                default_runner: None,
                focus_session: None,
                focus_game: None,
                picks: Vec::new(),
                grid: Vec::new(),
                tabs: Vec::new(),
                tab_name: "Installed".into(),
                sort_az: false,
                query: String::new(),
                pointer_was: false,
                grid_cols: 6,
                grid_first: 0.0,
                kb: (1, 0),
                brightness: 1.0,
                devices: Default::default(),
                downloads: Vec::new(),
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
                typed: String::new(),
            }))
        }),
    );
    if let Err(e) = result {
        eprintln!("QS Launcher window failed: {e}");
    }
}

/// Our window's id as the platform layer stores it (a Win32 HWND, or an X11 window under gamescope).
fn window_id(h: RawWindowHandle) -> Option<desktop::WindowId> {
    match h {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        RawWindowHandle::Xlib(w) => Some(w.window as desktop::WindowId),
        RawWindowHandle::Xcb(w) => Some(w.window.get() as desktop::WindowId),
        _ => None,
    }
}

/// Where Add a game starts browsing: Downloads (Windows) or the home folder.
fn start_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let home = home.unwrap_or_else(|| PathBuf::from("/"));
    let downloads = home.join("Downloads");
    if cfg!(windows) && downloads.is_dir() { downloads } else { home }
}

/// A folder's entries for the file browser: `..` (unless at the top), then folders, then
/// Windows programs (`.exe`; on Linux also native programs), each in natural order. Hidden
/// entries are left out.
fn list_dir(dir: &Path) -> Vec<(String, bool)> {
    let mut dirs = Vec::new();
    let mut progs = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        let Ok(meta) = std::fs::metadata(e.path()) else { continue };
        if meta.is_dir() {
            dirs.push(name);
        } else if is_program(&name, &meta) {
            progs.push(name);
        }
    }
    let by = |a: &String, b: &String| qs_library::runners::natural_cmp(&a.to_lowercase(), &b.to_lowercase());
    dirs.sort_by(by);
    progs.sort_by(by);
    let up = dir.parent().is_some().then(|| ("..".to_string(), true));
    // Windows, at the top of a drive: the other drives.
    if cfg!(windows) && up.is_none() {
        let here = dir.to_string_lossy().to_uppercase();
        let drives =
            ('A'..='Z').map(|l| format!("{l}:\\")).filter(|d| !here.starts_with(d.as_str()) && Path::new(d).is_dir());
        dirs.splice(0..0, drives);
    }
    up.into_iter().chain(dirs.into_iter().map(|d| (d, true))).chain(progs.into_iter().map(|p| (p, false))).collect()
}

fn is_program(name: &str, _meta: &std::fs::Metadata) -> bool {
    if name.to_lowercase().ends_with(".exe") {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A native game: executable, and not a script or library.
        let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase());
        let plain = matches!(ext.as_deref(), None | Some("x86_64" | "x86" | "bin" | "appimage" | "sh"));
        return plain && _meta.permissions().mode() & 0o111 != 0;
    }
    #[allow(unreachable_code)]
    false
}

/// A Windows game's installer, by its name (`setup.exe`, `Install Game.exe`).
fn is_installer(name: &str) -> bool {
    let n = name.to_lowercase();
    n.ends_with(".exe") && (n.contains("setup") || n.contains("install"))
}

/// Starts a game's installer; returns where its program will likely be (Program Files, or on
/// Linux the C: drive of the game's own prefix).
fn run_installer(id: &str, title: &str, exe: &Path) -> Result<PathBuf, String> {
    let dir = exe.parent().map(Path::to_path_buf);
    #[cfg(target_os = "linux")]
    {
        let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME isn't set")?);
        let game = qs_library::Game {
            id: id.to_string(),
            title: title.to_string(),
            source: qs_library::Source::Manual,
            install_dir: None,
            launch: qs_library::Launch::Exe { path: exe.to_path_buf(), args: String::new(), dir: dir.clone() },
            cover: None,
            banner: None,
            hero: None,
            logo: None,
            last_played: 0,
            installed: true,
            genres: Vec::new(),
            wine: None,
        };
        crate::runner::start(&game, exe, "", dir.as_deref())?;
        let c = qs_library::runners::prefix_dir(&home, id).join("drive_c");
        let pf = c.join("Program Files");
        Ok(if pf.is_dir() { pf } else { c })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (id, title);
        crate::os::shell::start_exe(exe, "", dir.as_deref()).map_err(|e| e.to_string())?;
        let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(start_dir);
        Ok(pf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, source: qs_library::Source, launch: Launch) -> Game {
        Game {
            id: id.into(),
            title: "T".into(),
            source,
            install_dir: None,
            launch,
            cover: None,
            banner: None,
            hero: None,
            logo: None,
            last_played: 0,
            installed: true,
            genres: Vec::new(),
            wine: None,
        }
    }

    #[test]
    fn the_file_browser_lists_folders_then_programs() {
        let d = std::env::temp_dir().join(format!("qs-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["Game 10", "Game 9", ".hidden"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        for f in ["setup.exe", "Game.EXE", "readme.txt", "data.dll"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let names: Vec<_> =
            list_dir(&d).into_iter().map(|(n, dir)| format!("{n}{}", if dir { "/" } else { "" })).collect();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(names, ["../", "Game 9/", "Game 10/", "Game.EXE", "setup.exe"]);
        assert!(is_installer("Setup.exe") && is_installer("Install Game.exe"));
        assert!(!is_installer("Game.exe") && !is_installer("setup.txt"));
    }

    #[test]
    fn launch_arguments_reach_the_game() {
        let exe = game(
            "manual:0:T",
            qs_library::Source::Manual,
            Launch::Exe { path: "t.exe".into(), args: "-a".into(), dir: None },
        );
        let Launch::Exe { args, .. } = with_args(&exe, " -dx11 ").launch else { panic!() };
        assert_eq!(args, "-a -dx11");
        let steam = game("steam:730", qs_library::Source::Steam, Launch::Uri("steam://rungameid/730".into()));
        let Launch::Uri(uri) = with_args(&steam, "-novid +fps_max 0").launch else { panic!() };
        assert_eq!(uri, "steam://run/730//-novid%20%2Bfps_max%200/");
        assert_eq!(with_args(&steam, "  ").launch, steam.launch);
    }
}
