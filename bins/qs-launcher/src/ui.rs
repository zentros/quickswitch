//! The QS Launcher window: Home (Quick Resume row + library), the Guide side panel, settings.
//! Everything can be driven with a controller, the keyboard or the mouse.

use crate::art::Art;
use crate::pad::{self, Button};
use crate::shell::{Mode, Shell, library_file};
use eframe::egui::{self, Align, Align2, Color32, FontId, RichText, Sense, Stroke, Vec2, ViewportCommand};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use qs_engine::server::{self, Hooks};
use qs_engine::{SessionView, autostart, icon, instance, now_ms, shots};
use qs_ipc::{Conn, Reply, Request, pipe};
use qs_library::Game;
use qs_platform::human_bytes;
use qs_platform_windows::system::MemoryStatus;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
static GUIDE_KEY: AtomicU32 = AtomicU32::new(0);
static RESUME_KEY: AtomicU32 = AtomicU32::new(0);

const BG: Color32 = Color32::from_rgb(12, 14, 19);
const TILE_BG: Color32 = Color32::from_rgb(30, 34, 44);
const ACCENT: Color32 = Color32::from_rgb(38, 110, 235);
const DIM: Color32 = Color32::from_rgb(150, 156, 170);
const RED: Color32 = Color32::from_rgb(230, 90, 80);
const RESUME_TILE: Vec2 = Vec2::new(352.0, 198.0);
const COVER_TILE: Vec2 = Vec2::new(184.0, 276.0);
const GAP: f32 = 18.0;
/// A second press within this time confirms "close game" or "power off".
const CONFIRM: Duration = Duration::from_secs(4);

fn repaint() {
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Resume,
    Library,
}

#[derive(Clone, PartialEq, Eq)]
enum Item {
    BackToGame(u64),
    Home(u64),
    Close(u64),
    Switch(u64),
    BootToggle,
    Refresh,
    EditLibrary,
    PowerOff,
    Desktop,
    TrayApp,
    Back,
}

struct App {
    shell: Arc<Shell>,
    art: Art,
    input: Receiver<Button>,
    _hotkeys: Option<GlobalHotKeyManager>,
    zone: Zone,
    sel_resume: usize,
    sel_lib: usize,
    sel_menu: usize,
    settings_open: bool,
    cols: usize,
    /// Scroll the focused tile into view on the next frame (after controller/keyboard moves).
    reveal: bool,
    armed: Option<(Item, Instant)>,
    /// Screenshot time last drawn for each session, to reload a picture that changed.
    shot_seen: HashMap<u64, Option<u64>>,
    views: Vec<SessionView>,
    games: Vec<Game>,
    memory: MemoryStatus,
    boot_into_launcher: bool,
    last_mode: Mode,
    had_focus: bool,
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

impl App {
    fn spawn(&self, f: impl FnOnce(&Arc<Shell>) + Send + 'static) {
        let s = self.shell.clone();
        std::thread::spawn(move || f(&s));
    }

    /// Two presses within a few seconds; returns true on the second.
    fn confirm(&mut self, item: &Item, what: &str) -> bool {
        if let Some((armed, at)) = &self.armed
            && armed == item
            && at.elapsed() < CONFIRM
        {
            self.armed = None;
            return true;
        }
        self.armed = Some((item.clone(), Instant::now()));
        self.shell.say(format!("Press again to {what}"));
        false
    }

    fn panel_items(&self, id: u64) -> Vec<Item> {
        let mut items = vec![Item::BackToGame(id), Item::Home(id), Item::Close(id)];
        items.extend(self.views.iter().filter(|v| v.id != id).map(|v| Item::Switch(v.id)));
        items.push(Item::PowerOff);
        items
    }

    fn settings_items(&self) -> Vec<Item> {
        vec![
            Item::BootToggle,
            Item::Refresh,
            Item::EditLibrary,
            Item::PowerOff,
            Item::Desktop,
            Item::TrayApp,
            Item::Back,
        ]
    }

    fn label(&self, item: &Item) -> String {
        let title = |id: u64| self.views.iter().find(|v| v.id == id).map_or("game".into(), |v| v.title.clone());
        let armed = |i: &Item| self.armed.as_ref().is_some_and(|(a, t)| a == i && t.elapsed() < CONFIRM);
        match item {
            Item::BackToGame(id) => format!("Resume {}", title(*id)),
            Item::Home(_) => "Home".into(),
            Item::Close(id) if armed(item) => format!("Press again to close {}", title(*id)),
            Item::Close(id) => format!("Close {}", title(*id)),
            Item::Switch(id) => format!("Switch to {}", title(*id)),
            Item::BootToggle => {
                format!("Start QS Launcher when I sign in: {}", if self.boot_into_launcher { "On" } else { "Off" })
            }
            Item::Refresh => "Refresh library".into(),
            Item::EditLibrary => "Add or hide games (opens library.toml)".into(),
            Item::PowerOff if armed(item) => "Press again to power off".into(),
            Item::PowerOff => "Power off and keep my games".into(),
            Item::Desktop => "Exit to desktop".into(),
            Item::TrayApp => "Switch to the QuickSwitch tray app".into(),
            Item::Back => "Back".into(),
        }
    }

    fn activate(&mut self, item: Item) {
        match item {
            Item::BackToGame(id) => self.spawn(move |s| s.back_to_game(id)),
            Item::Home(id) => self.spawn(move |s| s.panel_home(id)),
            Item::Close(id) => {
                let name = self.label(&Item::Close(id)).to_lowercase();
                if self.confirm(&item, &name) {
                    self.spawn(move |s| s.close_game(id));
                }
            }
            Item::Switch(id) => self.spawn(move |s| s.switch_to(id)),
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
            Item::Refresh => self.spawn(|s| {
                s.refresh_library();
                s.say("Library refreshed");
            }),
            Item::EditLibrary => {
                let _ = std::process::Command::new("notepad.exe").arg(library_file()).spawn();
                self.shell.say("Save library.toml, then choose Refresh library");
                self.spawn(|s| s.to_desktop());
            }
            Item::PowerOff => {
                if self.confirm(&item, "power off") {
                    self.spawn(|s| {
                        let r = qs_engine::power_off(&s.core, || s.hide());
                        if let Err(e) = r {
                            s.say(e);
                        }
                        s.show_home();
                    });
                }
            }
            Item::Desktop => {
                self.settings_open = false;
                self.spawn(|s| s.to_desktop());
            }
            Item::TrayApp => {
                // QuickSwitch claims the engine; we get a handover request and exit.
                let tray = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("QuickSwitch.exe")));
                match tray.filter(|p| p.exists()) {
                    Some(p) => {
                        if let Err(e) = std::process::Command::new(p).spawn() {
                            self.shell.say(format!("Couldn't start QuickSwitch: {e}"));
                        }
                    }
                    None => self.shell.say("QuickSwitch.exe isn't installed next to QS Launcher"),
                }
            }
            Item::Back => self.settings_open = false,
        }
    }

    fn on_button(&mut self, b: Button) {
        if b != Button::X && b != Button::A {
            self.armed = None;
        }
        self.reveal = true;
        match self.shell.mode() {
            Mode::Away => {}
            Mode::Launching { .. } => {
                if b == Button::B {
                    self.shell.cancel_launch();
                }
            }
            Mode::Panel { id } => {
                let items = self.panel_items(id);
                match b {
                    Button::Up => self.sel_menu = self.sel_menu.saturating_sub(1),
                    Button::Down => self.sel_menu = (self.sel_menu + 1).min(items.len() - 1),
                    Button::A => {
                        let item = items[self.sel_menu.min(items.len() - 1)].clone();
                        self.activate(item);
                    }
                    Button::B => self.spawn(move |s| s.back_to_game(id)),
                    _ => {}
                }
            }
            Mode::Home if self.settings_open => {
                let items = self.settings_items();
                match b {
                    Button::Up => self.sel_menu = self.sel_menu.saturating_sub(1),
                    Button::Down => self.sel_menu = (self.sel_menu + 1).min(items.len() - 1),
                    Button::A => {
                        let item = items[self.sel_menu.min(items.len() - 1)].clone();
                        self.activate(item);
                    }
                    Button::B | Button::Y | Button::Menu => self.settings_open = false,
                    _ => {}
                }
            }
            Mode::Home => self.home_button(b),
        }
    }

    fn home_button(&mut self, b: Button) {
        let (nr, nl, cols) = (self.views.len(), self.games.len(), self.cols.max(1));
        if self.zone == Zone::Resume && nr == 0 {
            self.zone = Zone::Library;
        }
        match (self.zone, b) {
            (_, Button::Y | Button::Menu) => {
                self.settings_open = true;
                self.sel_menu = 0;
            }
            (Zone::Resume, Button::Left) => self.sel_resume = self.sel_resume.saturating_sub(1),
            (Zone::Resume, Button::Right) => self.sel_resume = (self.sel_resume + 1).min(nr.saturating_sub(1)),
            (Zone::Resume, Button::Down) if nl > 0 => {
                self.zone = Zone::Library;
                self.sel_lib = self.sel_lib.min(cols - 1).min(nl - 1);
            }
            (Zone::Resume, Button::A) => {
                if let Some(v) = self.views.get(self.sel_resume) {
                    let id = v.id;
                    self.spawn(move |s| s.switch_to(id));
                }
            }
            (Zone::Resume, Button::X) => {
                if let Some(v) = self.views.get(self.sel_resume).cloned() {
                    let item = Item::Close(v.id);
                    let what = format!("close {}", v.title);
                    if self.confirm(&item, &what) {
                        let id = v.id;
                        self.spawn(move |s| s.close_game(id));
                    }
                }
            }
            (Zone::Library, Button::Left) => self.sel_lib = self.sel_lib.saturating_sub(1),
            (Zone::Library, Button::Right) => self.sel_lib = (self.sel_lib + 1).min(nl.saturating_sub(1)),
            (Zone::Library, Button::Up) => {
                if self.sel_lib >= cols {
                    self.sel_lib -= cols;
                } else if nr > 0 {
                    self.zone = Zone::Resume;
                }
            }
            (Zone::Library, Button::Down) => {
                if self.sel_lib + cols < nl {
                    self.sel_lib += cols;
                } else if self.sel_lib / cols < (nl.saturating_sub(1)) / cols {
                    self.sel_lib = nl - 1;
                }
            }
            (Zone::Library, Button::A) => {
                if let Some(g) = self.games.get(self.sel_lib).cloned() {
                    self.spawn(move |s| s.play(&g));
                }
            }
            _ => {}
        }
    }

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
        ];
        ctx.input(|i| map.iter().filter(|(k, _)| i.key_pressed(*k)).map(|(_, b)| *b).collect())
    }

    // ---- Drawing ----

    fn picture(&mut self, path: Option<&std::path::Path>) -> Option<egui::TextureHandle> {
        self.art.get(path?)
    }

    /// One tile: picture (or the title on a plain card), focus ring, click.
    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        size: Vec2,
        tex: Option<egui::TextureHandle>,
        title: &str,
        focused: bool,
    ) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let p = ui.painter_at(rect.expand(6.0));
        let grow = if focused { 4.0 } else { 0.0 };
        let r = rect.expand(grow);
        match tex {
            Some(t) => {
                egui::Image::new(&t).corner_radius(8.0).paint_at(ui, r);
            }
            None => {
                p.rect_filled(r, 8.0, TILE_BG);
                let galley = p.layout(title.to_string(), FontId::proportional(22.0), Color32::WHITE, r.width() - 24.0);
                p.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
            }
        }
        if focused {
            p.rect_stroke(r, 8.0, Stroke::new(3.0, Color32::WHITE), egui::StrokeKind::Outside);
        } else if resp.hovered() {
            p.rect_stroke(r, 8.0, Stroke::new(2.0, DIM), egui::StrokeKind::Outside);
        }
        if focused && self.reveal {
            resp.scroll_to_me(Some(Align::Center));
        }
        resp
    }

    fn header(&self, ui: &mut egui::Ui, title: &str) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(30.0).strong().color(Color32::WHITE));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(clock()).size(30.0).color(Color32::WHITE));
                ui.add_space(24.0);
                if self.memory.total_phys > 0 {
                    ui.label(
                        RichText::new(format!(
                            "{} of {} free",
                            human_bytes(self.memory.avail_phys),
                            human_bytes(self.memory.total_phys)
                        ))
                        .size(18.0)
                        .color(DIM),
                    );
                }
            });
        });
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        let status = self.shell.status();
        if !status.is_empty() {
            ui.label(RichText::new(status).size(18.0).color(Color32::from_rgb(240, 190, 90)));
        }
    }

    fn footer(ui: &mut egui::Ui, hints: &str) {
        ui.label(RichText::new(hints).size(17.0).color(DIM));
    }

    fn session_tex(&mut self, v: &SessionView) -> Option<egui::TextureHandle> {
        let thumb = shots::thumb_path(v.id);
        let seen = self.shot_seen.entry(v.id).or_insert(v.frozen_at_ms);
        if *seen != v.frozen_at_ms {
            *seen = v.frozen_at_ms;
            self.art.forget(&thumb);
        }
        if thumb.exists() {
            return self.art.get(&thumb);
        }
        let banner =
            v.game.as_ref().and_then(|g| self.games.iter().find(|x| &x.id == g)).and_then(|g| g.banner.clone());
        self.picture(banner.as_deref())
    }

    fn home(&mut self, ui: &mut egui::Ui) {
        self.header(ui, "QS Launcher");
        self.status_line(ui);
        ui.add_space(8.0);
        let footer_h = 40.0;
        let mut clicked: Option<(Zone, usize)> = None;
        let mut area = egui::ScrollArea::vertical();
        if self.reveal && self.zone == Zone::Resume {
            // The Quick Resume row is at the top.
            area = area.vertical_scroll_offset(0.0);
        }
        area.max_height(ui.available_height() - footer_h).auto_shrink([false, false]).show(ui, |ui| {
            if !self.views.is_empty() {
                ui.label(RichText::new("Quick Resume").size(22.0).color(Color32::WHITE));
                ui.add_space(6.0);
                egui::ScrollArea::horizontal().id_salt("resume").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = GAP;
                        for (i, v) in self.views.clone().iter().enumerate() {
                            ui.vertical(|ui| {
                                let tex = self.session_tex(v);
                                let focused = self.zone == Zone::Resume && self.sel_resume == i;
                                if self.tile(ui, RESUME_TILE, tex, &v.title, focused).clicked() {
                                    clicked = Some((Zone::Resume, i));
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new(&v.title).size(19.0).color(Color32::WHITE));
                                let state = match v.frozen_at_ms {
                                    None => RichText::new("Playing").color(ACCENT),
                                    Some(t) => RichText::new(format!("Paused {}", ago(t))).color(DIM),
                                };
                                ui.label(state.size(16.0));
                            });
                        }
                    });
                });
                ui.add_space(18.0);
            }
            ui.label(RichText::new("Library").size(22.0).color(Color32::WHITE));
            ui.add_space(6.0);
            if self.games.is_empty() {
                ui.label(
                    RichText::new("No games found. Install games with Steam, Epic or GOG, or add them in Settings.")
                        .size(18.0)
                        .color(DIM),
                );
            }
            let width = ui.available_width();
            self.cols = (((width + GAP) / (COVER_TILE.x + GAP)).floor() as usize).max(1);
            let games = self.games.clone();
            for (row, chunk) in games.chunks(self.cols).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for (j, g) in chunk.iter().enumerate() {
                        let i = row * self.cols + j;
                        let tex = self.picture(g.cover.as_deref());
                        let focused = self.zone == Zone::Library && self.sel_lib == i;
                        let resp = self.tile(ui, COVER_TILE, tex, &g.title, focused).on_hover_text(&g.title);
                        if resp.clicked() {
                            clicked = Some((Zone::Library, i));
                        }
                    }
                });
                ui.add_space(GAP);
            }
        });
        if let Some((zone, i)) = clicked {
            self.zone = zone;
            match zone {
                Zone::Resume => self.sel_resume = i,
                Zone::Library => self.sel_lib = i,
            }
            self.home_button(Button::A);
        }
        // The focused game's name, under the grid.
        let name = match self.zone {
            Zone::Library => self.games.get(self.sel_lib).map(|g| format!("{}  ·  {}", g.title, g.source.label())),
            Zone::Resume => None,
        };
        ui.horizontal(|ui| {
            Self::footer(ui, "A  Play     X  Close game     Y  Settings     Guide (in a game)  Quick menu");
            if let Some(n) = name {
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(n).size(18.0).color(Color32::WHITE));
                });
            }
        });
    }

    /// A vertical menu (panel and settings); returns the clicked index.
    fn menu(&mut self, ui: &mut egui::Ui, items: &[Item]) -> Option<usize> {
        let mut clicked = None;
        self.sel_menu = self.sel_menu.min(items.len().saturating_sub(1));
        for (i, item) in items.iter().enumerate() {
            let focused = i == self.sel_menu;
            let text = self.label(item);
            let color = if matches!(item, Item::Close(_) | Item::PowerOff) && self.armed.is_some() && focused {
                RED
            } else {
                Color32::WHITE
            };
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 54.0), Sense::click());
            let p = ui.painter();
            if focused {
                p.rect_filled(rect, 8.0, ACCENT);
            } else if resp.hovered() {
                p.rect_filled(rect, 8.0, TILE_BG);
            }
            p.text(
                rect.left_center() + Vec2::new(18.0, 0.0),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(21.0),
                color,
            );
            if resp.clicked() {
                self.sel_menu = i;
                clicked = Some(i);
            }
            ui.add_space(4.0);
        }
        clicked
    }

    fn panel(&mut self, ui: &mut egui::Ui, id: u64) {
        self.header(ui, "");
        self.status_line(ui);
        ui.add_space(12.0);
        if let Some(v) = self.views.iter().find(|v| v.id == id).cloned() {
            let w = ui.available_width();
            let tex = self.session_tex(&v);
            self.tile(ui, Vec2::new(w, w * 9.0 / 16.0), tex, &v.title, false);
            ui.add_space(8.0);
            ui.label(RichText::new(&v.title).size(24.0).strong().color(Color32::WHITE));
            ui.label(RichText::new("Paused").size(17.0).color(DIM));
            ui.add_space(14.0);
        }
        let items = self.panel_items(id);
        if let Some(i) = self.menu(ui, &items) {
            self.activate(items[i].clone());
        }
        ui.with_layout(egui::Layout::bottom_up(Align::Min), |ui| {
            Self::footer(ui, "A  Select     B  Back to game");
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        self.header(ui, "Settings");
        self.status_line(ui);
        ui.add_space(16.0);
        let items = self.settings_items();
        ui.allocate_ui(Vec2::new(ui.available_width().min(720.0), ui.available_height() - 50.0), |ui| {
            if let Some(i) = self.menu(ui, &items) {
                self.activate(items[i].clone());
            }
        });
        ui.with_layout(egui::Layout::bottom_up(Align::Min), |ui| {
            Self::footer(ui, "A  Select     B  Back");
        });
    }

    fn launching(&self, ui: &mut egui::Ui, title: &str) {
        let r = ui.max_rect();
        let p = ui.painter();
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            format!("Starting {title}"),
            FontId::proportional(40.0),
            Color32::WHITE,
        );
        p.text(
            r.center() + Vec2::new(0.0, 56.0),
            Align2::CENTER_CENTER,
            "QS Launcher steps aside when the game opens.   B  Cancel",
            FontId::proportional(19.0),
            DIM,
        );
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            // Alt+F4 hides; quit from the tray app or Task Manager.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.shell.to_desktop();
        }
        self.art.poll(&ctx);
        if let Ok(core) = self.shell.core.try_lock() {
            let mut views = core.views();
            // Running games first, then the most recently paused.
            views.sort_by_key(|v| std::cmp::Reverse(v.frozen_at_ms.map_or(u64::MAX, |t| t)));
            self.views = views;
            self.memory = core.memory;
            self.boot_into_launcher = core.settings.boot_into_launcher;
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
        let mode = self.shell.mode();
        // Left Home for another window (Alt+Tab, taskbar): stop covering it.
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if mode == Mode::Home && self.had_focus && !focused {
            self.shell.not_topmost();
        }
        self.had_focus = focused;
        if mode != self.last_mode {
            self.sel_menu = 0;
            self.armed = None;
            if mode == Mode::Home {
                self.zone = if self.views.is_empty() { Zone::Library } else { Zone::Resume };
                self.sel_resume = 0;
                self.reveal = true;
            }
            self.last_mode = mode.clone();
        }
        self.sel_resume = self.sel_resume.min(self.views.len().saturating_sub(1));
        self.sel_lib = self.sel_lib.min(self.games.len().saturating_sub(1));

        let mut buttons: Vec<Button> = self.input.try_iter().collect();
        buttons.extend(self.keyboard(&ctx));
        for b in buttons {
            self.on_button(b);
        }

        let margin = if matches!(mode, Mode::Panel { .. }) { 28.0 } else { 48.0 };
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG).inner_margin(margin)).show(
            ui,
            |ui| match &mode {
                Mode::Panel { id } => self.panel(ui, *id),
                Mode::Launching { title, .. } => self.launching(ui, title),
                Mode::Home if self.settings_open => self.settings(ui),
                Mode::Home | Mode::Away => self.home(ui),
            },
        );
        self.reveal = false;
        ctx.request_repaint_after(Duration::from_secs(1));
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

fn style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.all_styles_mut(|s| {
        s.visuals.panel_fill = BG;
        s.visuals.window_fill = BG;
        s.visuals.selection.bg_fill = ACCENT;
        s.spacing.item_spacing = Vec2::new(10.0, 6.0);
        s.spacing.scroll.bar_width = 6.0;
    });
}

pub fn run() {
    qs_engine::log_panics();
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
    server::spawn(
        core.clone(),
        Hooks { show: Box::new(move || s.show_home()), handover: Box::new(|| std::process::exit(0)) },
    );
    qs_engine::start_background(core.clone(), repaint);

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
                    s.guide();
                } else if s.mode() != Mode::Away {
                    let _ = ui_tx.send(b);
                    repaint();
                }
            }
        })
        .expect("spawn input thread");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QS Launcher")
            .with_decorations(false)
            .with_inner_size([1280.0, 720.0])
            .with_icon(egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 }),
        ..Default::default()
    };
    let result = eframe::run_native(
        "QS Launcher",
        options,
        Box::new(move |cc| {
            let _ = UI_CTX.set(cc.egui_ctx.clone());
            style(&cc.egui_ctx);
            if let Ok(h) = cc.window_handle()
                && let RawWindowHandle::Win32(w) = h.as_raw()
            {
                shell.set_window(w.hwnd.get());
            }
            // Started while a game is being played (e.g. handed over from the tray app): stay out
            // of the way until Guide. Otherwise open Home.
            if shell.game_is_in_front() {
                shell.to_desktop();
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

            Ok(Box::new(App {
                art: Art::new(repaint),
                shell,
                input: ui_rx,
                _hotkeys: hotkeys,
                zone: Zone::Resume,
                sel_resume: 0,
                sel_lib: 0,
                sel_menu: 0,
                settings_open: false,
                cols: 1,
                reveal: true,
                armed: None,
                shot_seen: HashMap::new(),
                views: Vec::new(),
                games: Vec::new(),
                memory: MemoryStatus::default(),
                boot_into_launcher: false,
                last_mode: Mode::Away,
                had_focus: true,
            }))
        }),
    );
    if let Err(e) = result {
        eprintln!("QS Launcher window failed: {e}");
    }
}
