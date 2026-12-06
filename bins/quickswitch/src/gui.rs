//! Global hotkeys, power events and the QuickSwitch window. The tray icon lives in `tray`.

use crate::core::{Core, HIBERNATE_OFF, SessionView, now_ms};
use crate::{autostart, icon, notify, server, shots, tray};
use eframe::egui::{self, Color32, RichText, ViewportCommand};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use qs_ipc::{Conn, Reply, Request, RoomOffer, pipe};
use qs_platform::human_bytes;
use qs_platform_windows::desktop;
use qs_platform_windows::system::{self, MemoryStatus, PowerEvent};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_HIDE, SW_RESTORE, SW_SHOW, ShowWindow};

static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();
/// Ids of the registered shortcuts, so the hotkey handler knows which one fired.
static FREEZE_KEY: AtomicU32 = AtomicU32::new(0);
static RESUME_KEY: AtomicU32 = AtomicU32::new(0);

const ORANGE: Color32 = Color32::from_rgb(240, 150, 60);
const RED: Color32 = Color32::from_rgb(230, 90, 80);
const THUMB: egui::Vec2 = egui::vec2(160.0, 90.0);

fn repaint() {
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

/// Shows and focuses the QuickSwitch window (from the tray, the hotkey or a second instance).
pub fn show_main_window() {
    let w = MAIN_WINDOW.load(Ordering::Relaxed);
    if w != 0 {
        // SAFETY: w is our own top-level window handle.
        unsafe {
            ShowWindow(w as HWND, if IsIconic(w as HWND) != 0 { SW_RESTORE } else { SW_SHOW });
        }
        desktop::focus(w);
    }
    if let Some(ctx) = UI_CTX.get() {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.request_repaint();
    }
}

fn hide_main_window() {
    let w = MAIN_WINDOW.load(Ordering::Relaxed);
    if w != 0 {
        // SAFETY: as above.
        unsafe { ShowWindow(w as HWND, SW_HIDE) };
    }
}

/// Runs `f` on a worker thread with the core locked, then repaints the window.
fn with_core(core: &Arc<Mutex<Core>>, f: impl FnOnce(&mut Core) + Send + 'static) {
    let core = core.clone();
    std::thread::spawn(move || {
        f(&mut core.lock().unwrap());
        repaint();
    });
}

/// The freeze shortcut: freeze whatever game is in front, or open the window if there is none.
fn on_freeze_key(core: &Arc<Mutex<Core>>) {
    // Read the foreground window *now*, before anything else can take focus.
    let Some((pid, window, title)) = desktop::foreground() else {
        show_main_window();
        return;
    };
    if pid == std::process::id() {
        hide_main_window();
        return;
    }
    with_core(core, move |c| {
        if let Err(msg) = c.freeze_foreground(pid, window, title) {
            let not_a_game = msg.contains("isn't a game");
            c.note(msg);
            if not_a_game {
                show_main_window();
            }
        }
    });
}

fn on_resume_key(core: &Arc<Mutex<Core>>) {
    with_core(core, |c| {
        if let Err(e) = c.resume_last() {
            c.note(e);
            show_main_window();
        }
    });
}

/// "Power off and keep my games": freeze everything, hibernate, and greet the player on return.
fn power_off(core: &Arc<Mutex<Core>>) {
    let core = core.clone();
    std::thread::spawn(move || {
        let prepared = core.lock().unwrap().prepare_power_off();
        if let Err(e) = prepared {
            core.lock().unwrap().note(e);
            show_main_window();
            return;
        }
        repaint();
        hide_main_window();
        // The core stays unlocked: the sleep notification handler needs it while we hibernate.
        let result = system::hibernate();
        let mut c = core.lock().unwrap();
        match result {
            Ok(()) => c.after_power_on(),
            Err(e) => c.note(format!("Couldn't hibernate: {e}. Your games are frozen; resume them here.")),
        }
        drop(c);
        show_main_window();
    });
}

/// Turns hibernate on (`powercfg /hibernate on`), which needs administrator rights: Windows
/// shows its own permission prompt.
fn enable_hibernate() -> Result<(), String> {
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file, args) = (wide("runas"), wide("powercfg.exe"), wide("/hibernate on"));
    // SAFETY: NUL-terminated strings; the result is only compared.
    let r = unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ptr(), std::ptr::null(), SW_HIDE)
    };
    if (r as isize) > 32 {
        Ok(())
    } else {
        Err("Hibernate wasn't turned on (the permission prompt was declined)".into())
    }
}

fn qs_launch_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("qs-launch.exe")))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "qs-launch.exe".into())
}

/// "5 min", "2 h 14 min", "3 days".
fn duration_since(ms: u64) -> String {
    let mins = now_ms().saturating_sub(ms) / 60_000;
    match mins {
        0 => "less than a minute".into(),
        m if m < 60 => format!("{m} min"),
        m if m < 48 * 60 => format!("{} h {} min", m / 60, m % 60),
        m => format!("{} days", m / (24 * 60)),
    }
}

fn desktop_shortcut(view: &SessionView) -> Result<String, String> {
    let desktop = directories::UserDirs::new()
        .and_then(|d| d.desktop_dir().map(|p| p.to_path_buf()))
        .ok_or("couldn't find your desktop folder")?;
    let name: String = view.title.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
    let path = desktop.join(format!("{} (QuickSwitch).lnk", name.trim()));
    let mut lnk = mslnk::ShellLink::new(qs_launch_path()).map_err(|e| e.to_string())?;
    lnk.set_arguments(Some(format!("\"{}\"", view.exe.display())));
    lnk.set_icon_location(Some(view.exe.display().to_string()));
    if let Some(dir) = view.exe.parent() {
        lnk.set_working_dir(Some(dir.display().to_string()));
    }
    lnk.set_name(Some(format!("Play or resume {}", view.title)));
    lnk.create_lnk(&path).map_err(|e| e.to_string())?;
    Ok(format!("Created {}", path.display()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Freeze,
    Resume,
}

struct App {
    core: Arc<Mutex<Core>>,
    hotkeys: Option<GlobalHotKeyManager>,
    freeze_key: Option<HotKey>,
    resume_key: Option<HotKey>,
    capturing: Option<Shortcut>,
    confirm_quit: Option<u64>,
    confirm_power_off: bool,
    /// Card thumbnails: session id → (frozen_at_ms they were taken at, texture).
    thumbs: HashMap<u64, (u64, egui::TextureHandle)>,
    // Snapshot of the core for drawing, refreshed whenever the core isn't busy.
    views: Vec<SessionView>,
    settings: qs_store::Settings,
    memory: MemoryStatus,
    room_offer: Option<RoomOffer>,
    status: String,
    busy: bool,
}

impl App {
    fn set_status(&mut self, s: impl Into<String>) {
        let s = s.into();
        self.status = s.clone();
        self.core.lock().unwrap().status = s;
    }

    fn apply_settings(&mut self, new: qs_store::Settings) {
        let mut core = self.core.lock().unwrap();
        if new.start_with_windows != core.settings.start_with_windows
            && let Err(e) = autostart::set(new.start_with_windows)
        {
            core.status = e;
        }
        core.settings = new.clone();
        if let Err(e) = new.save() {
            core.status = format!("Couldn't save settings: {e}");
        }
        self.settings = new;
    }

    fn change_hotkey(&mut self, which: Shortcut, text: String) {
        let Ok(new) = HotKey::from_str(&text) else {
            return self.set_status(format!("{text} can't be used as a shortcut"));
        };
        let other = match which {
            Shortcut::Freeze => self.resume_key,
            Shortcut::Resume => self.freeze_key,
        };
        if other.is_some_and(|o| o.id() == new.id()) {
            return self.set_status(format!("{text} is already the other shortcut"));
        }
        let Some(mgr) = &self.hotkeys else { return };
        let slot = match which {
            Shortcut::Freeze => &mut self.freeze_key,
            Shortcut::Resume => &mut self.resume_key,
        };
        let old = slot.take();
        if let Some(old) = old {
            let _ = mgr.unregister(old);
        }
        let id_store = match which {
            Shortcut::Freeze => &FREEZE_KEY,
            Shortcut::Resume => &RESUME_KEY,
        };
        if mgr.register(new).is_ok() {
            *slot = Some(new);
            id_store.store(new.id(), Ordering::Relaxed);
            let mut s = self.settings.clone();
            match which {
                Shortcut::Freeze => s.hotkey = text.clone(),
                Shortcut::Resume => s.resume_hotkey = text.clone(),
            }
            self.apply_settings(s);
            self.set_status(format!("Shortcut is now {text}"));
        } else {
            // Put the old one back.
            if let Some(old) = old
                && mgr.register(old).is_ok()
            {
                *slot = Some(old);
            }
            self.set_status(format!("{text} is already used by another app"));
        }
    }

    /// While capturing, turns the next key press into a shortcut string like "Ctrl+Alt+F9".
    fn capture_hotkey(&mut self, ctx: &egui::Context) {
        let Some(which) = self.capturing else { return };
        let pressed = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        let Some((key, m)) = pressed else { return };
        self.capturing = None;
        if key == egui::Key::Escape && !m.any() {
            return;
        }
        let mut text = String::new();
        if m.ctrl {
            text.push_str("Ctrl+");
        }
        if m.alt {
            text.push_str("Alt+");
        }
        if m.shift {
            text.push_str("Shift+");
        }
        text.push_str(key.name());
        self.change_hotkey(which, text);
    }

    /// The card picture: the game's last frame, loaded once per freeze.
    fn thumb(&mut self, ctx: &egui::Context, v: &SessionView) -> Option<egui::TextureHandle> {
        let taken = v.frozen_at_ms?;
        if let Some((t, tex)) = self.thumbs.get(&v.id)
            && *t == taken
        {
            return Some(tex.clone());
        }
        let Some(shot) = shots::load(&shots::thumb_path(v.id)) else {
            // Saved in the background right after freezing: look again shortly.
            if now_ms().saturating_sub(taken) < 5_000 {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
            return None;
        };
        let img = egui::ColorImage::from_rgba_unmultiplied([shot.width as usize, shot.height as usize], &shot.rgba);
        let tex = ctx.load_texture(format!("thumb-{}-{taken}", v.id), img, egui::TextureOptions::LINEAR);
        self.thumbs.insert(v.id, (taken, tex.clone()));
        Some(tex)
    }

    fn game_card(&mut self, ui: &mut egui::Ui, v: &SessionView) {
        let thumb = self.thumb(ui.ctx(), v);
        egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if v.frozen_at_ms.is_some() {
                    match &thumb {
                        Some(tex) => {
                            ui.add(egui::Image::new(tex).fit_to_exact_size(THUMB).corner_radius(4.0));
                        }
                        None => {
                            let (r, _) = ui.allocate_exact_size(THUMB, egui::Sense::hover());
                            ui.painter().rect_filled(r, 4.0, Color32::from_gray(40));
                        }
                    }
                }
                ui.vertical(|ui| self.card_text(ui, v));
            });
        });
    }

    fn card_text(&mut self, ui: &mut egui::Ui, v: &SessionView) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&v.title).strong().size(15.0));
            if v.pinned {
                ui.label(RichText::new("PINNED").small().color(ORANGE))
                    .on_hover_text("QuickSwitch never offers to close this game to free memory");
            }
        });
        let mem = v.mem.map(|m| {
            let total = m.private.max(m.resident);
            if total > m.resident + (64 << 20) {
                format!("uses {} · {} in RAM", human_bytes(total), human_bytes(m.resident))
            } else {
                format!("uses {} in RAM", human_bytes(total))
            }
        });
        let detail = match (v.frozen_at_ms, mem) {
            (Some(t), Some(mem)) => format!("Paused for {}\n{mem}", duration_since(t)),
            (Some(t), None) if v.evicted => {
                format!("Paused for {}\n{} moved to disk", duration_since(t), human_bytes(v.bytes_evicted))
            }
            (Some(t), None) => format!("Paused for {}", duration_since(t)),
            (None, Some(mem)) => format!("Running · {mem}"),
            (None, None) => "Running".into(),
        };
        ui.label(RichText::new(detail).color(Color32::GRAY));
        ui.horizontal_wrapped(|ui| {
            let frozen = v.frozen_at_ms.is_some();
            if frozen && ui.button("Resume").clicked() {
                let id = v.id;
                with_core(&self.core, move |c| {
                    if let Err(e) = c.resume(id) {
                        c.note(e);
                    }
                });
            }
            if frozen {
                let (label, tip) = if v.pinned {
                    ("Unpin", "Let QuickSwitch offer to close it when memory runs out")
                } else {
                    ("Pin", "Never offer to close this game to free memory")
                };
                if ui.button(label).on_hover_text(tip).clicked() {
                    let (id, pin) = (v.id, !v.pinned);
                    with_core(&self.core, move |c| {
                        let _ = c.set_pinned(id, pin);
                    });
                }
            }
            if ui.button("Desktop shortcut").on_hover_text("Double-click it to start or resume this game").clicked() {
                let r = desktop_shortcut(v);
                self.set_status(r.unwrap_or_else(|e| format!("Couldn't create shortcut: {e}")));
            }
            if frozen {
                if self.confirm_quit == Some(v.id) {
                    if ui.button(RichText::new("Quit without saving?").color(RED)).clicked() {
                        let id = v.id;
                        self.confirm_quit = None;
                        with_core(&self.core, move |c| {
                            if let Err(e) = c.quit_game(id) {
                                c.note(e);
                            }
                        });
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_quit = None;
                    }
                } else if ui.button("Quit game").clicked() {
                    self.confirm_quit = Some(v.id);
                }
            }
        });
    }

    fn room_banner(&mut self, ui: &mut egui::Ui, o: &RoomOffer) {
        egui::Frame::group(ui.style()).fill(Color32::from_rgb(70, 45, 20)).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Memory is almost full").strong().color(ORANGE));
            ui.label(format!(
                "Close {} (paused for {}, uses {}) to make room? Anything not saved in it will be lost.",
                o.title,
                duration_since(o.frozen_at_ms),
                human_bytes(o.bytes)
            ));
            ui.horizontal(|ui| {
                if ui.button(RichText::new(format!("Close {}", o.title)).color(RED)).clicked() {
                    let id = o.id;
                    with_core(&self.core, move |c| {
                        if let Err(e) = c.quit_game(id) {
                            c.note(e);
                        }
                    });
                }
                if ui.button("Not now").clicked() {
                    with_core(&self.core, |c| c.snooze_room_offer());
                }
            });
        });
        ui.add_space(6.0);
    }

    fn shortcut_row(&mut self, ui: &mut egui::Ui, which: Shortcut, label: &str, current: &str) {
        ui.horizontal(|ui| {
            ui.label(label);
            if self.capturing == Some(which) {
                ui.label(RichText::new("press keys…  (Esc cancels)").italics());
            } else {
                ui.monospace(current);
                if ui.button("Change").clicked() {
                    self.capturing = Some(which);
                }
            }
        });
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let (fk, rk) = (self.settings.hotkey.clone(), self.settings.resume_hotkey.clone());
        self.shortcut_row(ui, Shortcut::Freeze, "Freeze game:", &fk);
        self.shortcut_row(ui, Shortcut::Resume, "Resume last game:", &rk);
        let mut s = self.settings.clone();
        ui.checkbox(&mut s.evict_on_freeze, "Move frozen games' memory to disk")
            .on_hover_text("Frees RAM for the next game. Resuming takes a moment longer.");
        ui.checkbox(&mut s.hide_frozen_windows, "Hide frozen games from the taskbar");
        ui.checkbox(&mut s.mute_frozen, "Mute frozen games")
            .on_hover_text("Stops crackling or looping sound from a paused game");
        ui.checkbox(&mut s.freeze_on_sleep, "Freeze games when the PC sleeps, resume them on wake")
            .on_hover_text("Saves battery and avoids games glitching after a long sleep");
        ui.checkbox(&mut s.manage_memory, "Manage memory automatically").on_hover_text(
            "Moves frozen games to disk when RAM runs low, and offers to close the oldest one when memory runs out",
        );
        ui.checkbox(&mut s.notifications, "Show notifications");
        ui.checkbox(&mut s.start_with_windows, "Start QuickSwitch with Windows");
        if s != self.settings {
            self.apply_settings(s);
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Power off").strong());
        if system::hibernate_available() {
            ui.label(RichText::new("Hibernate is on: games survive a power-off.").color(Color32::GRAY));
        } else {
            ui.label(RichText::new(HIBERNATE_OFF).color(ORANGE));
            if ui.button("Turn on hibernate").on_hover_text("Windows asks for administrator permission").clicked() {
                let r = enable_hibernate();
                self.set_status(r.map(|_| "Hibernate turned on".to_string()).unwrap_or_else(|e| e));
            }
        }
    }

    fn power_off_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.confirm_power_off {
                ui.label("Freeze your games and turn off the PC?");
                if ui.button("Power off").clicked() {
                    self.confirm_power_off = false;
                    power_off(&self.core);
                }
                if ui.button("Cancel").clicked() {
                    self.confirm_power_off = false;
                }
            } else if ui
                .button("Power off and keep my games")
                .on_hover_text("Freezes every game and hibernates the PC. Turn it on to pick up where you left off.")
                .clicked()
            {
                self.confirm_power_off = true;
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            // Closing the window keeps QuickSwitch running in the tray.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            hide_main_window();
        }
        match self.core.try_lock() {
            Ok(core) => {
                self.views = core.views();
                self.settings = core.settings.clone();
                self.status = core.status.clone();
                self.memory = core.memory;
                self.room_offer = core.room_offer.clone();
                self.busy = false;
            }
            Err(_) => self.busy = true,
        }
        if self.capturing.is_some() {
            self.capture_hotkey(&ctx);
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Frozen games");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let m = self.memory;
                    let color = if m.load_pct >= 85 { ORANGE } else { Color32::GRAY };
                    ui.label(RichText::new(format!("RAM {}% used", m.load_pct)).color(color)).on_hover_text(format!(
                        "{} of {} free. RAM + pagefile: {}% used.",
                        human_bytes(m.avail_phys),
                        human_bytes(m.total_phys),
                        m.commit_used_pct()
                    ));
                });
            });
            ui.add_space(6.0);
            if let Some(o) = self.room_offer.clone() {
                self.room_banner(ui, &o);
            }
            let views = self.views.clone();
            let (frozen, running): (Vec<_>, Vec<_>) = views.iter().partition(|v| v.frozen_at_ms.is_some());
            egui::ScrollArea::vertical().max_height(ui.available_height() - 110.0).show(ui, |ui| {
                if frozen.is_empty() {
                    ui.label(format!("Nothing frozen. Press {} while playing to freeze a game.", self.settings.hotkey));
                }
                for v in &frozen {
                    self.game_card(ui, v);
                }
                if !running.is_empty() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Running").strong());
                    for v in &running {
                        self.game_card(ui, v);
                    }
                }
                ui.add_space(8.0);
                ui.separator();
                egui::CollapsingHeader::new("Settings").default_open(false).show(ui, |ui| self.settings_ui(ui));
            });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                let text = if self.busy { "Working…".to_string() } else { self.status.clone() };
                ui.label(RichText::new(text).color(Color32::GRAY).size(12.0));
                ui.separator();
                self.power_off_ui(ui);
            });
        });
        // Keep "paused for N min" and memory fresh without burning CPU.
        ctx.request_repaint_after(Duration::from_secs(5));
    }
}

fn single_instance() -> bool {
    let name: Vec<u16> = "Local\\QuickSwitch-app\0".encode_utf16().collect();
    // SAFETY: name is NUL-terminated. The mutex lives for the life of the process.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// The app has no console, so panics go to `crash.log` in the state folder.
fn log_panics() {
    let path = qs_store::default_state_dir().join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let bt = std::backtrace::Backtrace::force_capture();
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] {info}\n{bt}\n", now_ms());
        }
    }));
}

/// Writes the app icon where Windows notifications can read it, and registers the app for them.
fn setup_notifications() {
    let path = qs_store::default_state_dir().join("icon.png");
    if !path.exists() {
        let _ = std::fs::create_dir_all(qs_store::default_state_dir());
        if let Ok(f) = std::fs::File::create(&path) {
            let mut enc = png::Encoder::new(std::io::BufWriter::new(f), 64, 64);
            enc.set_color(png::ColorType::Rgba);
            if let Ok(mut w) = enc.write_header() {
                let _ = w.write_image_data(&icon::rgba(64));
            }
        }
    }
    notify::register(&path);
}

/// Registers a shortcut; returns it if Windows accepted it.
fn register_key(mgr: &Option<GlobalHotKeyManager>, text: &str, id_store: &AtomicU32) -> Option<HotKey> {
    let hk = HotKey::from_str(text).ok().filter(|hk| mgr.as_ref().is_some_and(|m| m.register(*hk).is_ok()))?;
    id_store.store(hk.id(), Ordering::Relaxed);
    Some(hk)
}

pub fn run() {
    log_panics();
    let background = std::env::args().any(|a| a == "--background");
    if !single_instance() {
        if !background && let Ok(f) = pipe::connect(&pipe::name(), Duration::from_secs(2)) {
            let mut c = Conn::new(f);
            let _ = c.send(&Request::Show);
            let _ = c.recv::<Reply>();
        }
        return;
    }

    let core = match Core::new() {
        Ok(c) => Arc::new(Mutex::new(c)),
        Err(e) => {
            eprintln!("QuickSwitch couldn't start: {e}");
            return;
        }
    };
    let settings = core.lock().unwrap().settings.clone();
    let _ = autostart::set(settings.start_with_windows);
    setup_notifications();
    tray::spawn(settings.resume_hotkey.clone());

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QuickSwitch")
            .with_inner_size([520.0, 620.0])
            .with_min_inner_size([400.0, 420.0])
            .with_visible(!background)
            .with_icon(egui::IconData { rgba: icon::rgba(64), width: 64, height: 64 }),
        ..Default::default()
    };

    let result = eframe::run_native(
        "QuickSwitch",
        options,
        Box::new(move |cc| {
            if let Ok(h) = cc.window_handle()
                && let RawWindowHandle::Win32(w) = h.as_raw()
            {
                MAIN_WINDOW.store(w.hwnd.get(), Ordering::Relaxed);
            }
            let _ = UI_CTX.set(cc.egui_ctx.clone());

            // Tray menu.
            let c = core.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| match e.id.0.as_str() {
                tray::OPEN => show_main_window(),
                tray::RESUME_LAST => on_resume_key(&c),
                tray::RESUME_ALL => with_core(&c, |c| c.resume_all()),
                tray::POWER_OFF => power_off(&c),
                tray::QUIT => {
                    // Never leave a game frozen and hidden with nobody to bring it back.
                    c.lock().unwrap().resume_all();
                    std::process::exit(0);
                }
                _ => {}
            })));
            TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    show_main_window();
                }
            }));

            // Global shortcuts.
            let hotkeys = GlobalHotKeyManager::new().ok();
            let freeze_key = register_key(&hotkeys, &settings.hotkey, &FREEZE_KEY);
            let resume_key = register_key(&hotkeys, &settings.resume_hotkey, &RESUME_KEY);
            let failed: Vec<&str> = [(&freeze_key, &settings.hotkey), (&resume_key, &settings.resume_hotkey)]
                .into_iter()
                .filter(|(k, _)| k.is_none())
                .map(|(_, t)| t.as_str())
                .collect();
            if !failed.is_empty() {
                core.lock().unwrap().status =
                    format!("Couldn't register {}; pick another shortcut in Settings", failed.join(" and "));
            }
            let c = core.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state != HotKeyState::Pressed {
                    return;
                }
                if e.id == FREEZE_KEY.load(Ordering::Relaxed) {
                    on_freeze_key(&c);
                } else if e.id == RESUME_KEY.load(Ordering::Relaxed) {
                    on_resume_key(&c);
                }
            }));

            server::spawn(core.clone(), show_main_window);

            // Sleep and wake.
            let c = core.clone();
            let watched = system::on_power_events(move |e| {
                let mut core = c.lock().unwrap();
                match e {
                    PowerEvent::Suspend => core.on_sleep(),
                    PowerEvent::Resume => core.on_wake(),
                }
                drop(core);
                repaint();
            });
            if let Err(e) = watched {
                core.lock().unwrap().note(format!("Can't watch for sleep: {e}"));
            }

            // Forget closed games, refresh memory numbers, run the memory manager.
            let c = core.clone();
            std::thread::spawn(move || {
                loop {
                    {
                        let mut core = c.lock().unwrap();
                        core.prune();
                        core.tick();
                    }
                    repaint();
                    std::thread::sleep(Duration::from_secs(3));
                }
            });

            Ok(Box::new(App {
                core,
                hotkeys,
                freeze_key,
                resume_key,
                capturing: None,
                confirm_quit: None,
                confirm_power_off: false,
                thumbs: HashMap::new(),
                views: Vec::new(),
                settings,
                memory: MemoryStatus::default(),
                room_offer: None,
                status: String::new(),
                busy: false,
            }))
        }),
    );
    if let Err(e) = result {
        eprintln!("QuickSwitch window failed: {e}");
    }
}
