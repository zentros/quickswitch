//! Tray icon, global hotkey and the small QuickSwitch window.

use crate::core::{Core, SessionView, now_ms};
use crate::{autostart, icon, server};
use eframe::egui::{self, Color32, RichText, ViewportCommand};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use qs_ipc::{Conn, Reply, Request, pipe};
use qs_platform::human_bytes;
use qs_platform_windows::desktop;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::str::FromStr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SW_HIDE, SW_RESTORE, SW_SHOW, ShowWindow};

static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);
static UI_CTX: OnceLock<egui::Context> = OnceLock::new();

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

/// The freeze hotkey: freeze whatever game is in front, or open the window if there is none.
fn on_hotkey(core: &Arc<Mutex<Core>>) {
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

fn qs_launch_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("qs-launch.exe")))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "qs-launch.exe".into())
}

fn ago(ms: u64) -> String {
    let mins = now_ms().saturating_sub(ms) / 60_000;
    match mins {
        0 => "just now".into(),
        1 => "1 min ago".into(),
        m if m < 60 => format!("{m} min ago"),
        m => format!("{} h {} min ago", m / 60, m % 60),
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

struct App {
    core: Arc<Mutex<Core>>,
    _tray: Option<TrayIcon>,
    hotkeys: Option<GlobalHotKeyManager>,
    hotkey: Option<HotKey>,
    capturing: bool,
    confirm_quit: Option<u64>,
    // Snapshot of the core for drawing, refreshed whenever the core isn't busy.
    views: Vec<SessionView>,
    settings: qs_store::Settings,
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

    fn change_hotkey(&mut self, text: String) {
        let Ok(new) = HotKey::from_str(&text) else {
            return self.set_status(format!("{text} can't be used as a shortcut"));
        };
        let Some(mgr) = &self.hotkeys else { return };
        if let Some(old) = self.hotkey.take() {
            let _ = mgr.unregister(old);
        }
        match mgr.register(new) {
            Ok(()) => {
                self.hotkey = Some(new);
                let mut s = self.settings.clone();
                s.hotkey = text.clone();
                self.apply_settings(s);
                self.set_status(format!("Shortcut is now {text}"));
            }
            Err(_) => {
                // Put the old one back.
                if let Ok(old) = HotKey::from_str(&self.settings.hotkey)
                    && mgr.register(old).is_ok()
                {
                    self.hotkey = Some(old);
                }
                self.set_status(format!("{text} is already used by another app"));
            }
        }
    }

    /// While capturing, turns the next key press into a shortcut string like "Ctrl+Alt+F9".
    fn capture_hotkey(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                _ => None,
            })
        });
        let Some((key, m)) = pressed else { return };
        self.capturing = false;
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
        self.change_hotkey(text);
    }

    fn game_card(&mut self, ui: &mut egui::Ui, v: &SessionView) {
        egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&v.title).strong().size(15.0));
            let detail = match v.frozen_at_ms {
                Some(t) if v.evicted && v.bytes_evicted > 0 => {
                    format!("Frozen {} · {} moved to disk", ago(t), human_bytes(v.bytes_evicted))
                }
                Some(t) => format!("Frozen {} · kept in memory", ago(t)),
                None => "Running".into(),
            };
            ui.label(RichText::new(detail).color(Color32::GRAY));
            ui.horizontal(|ui| {
                if v.frozen_at_ms.is_some() && ui.button("Resume").clicked() {
                    let id = v.id;
                    with_core(&self.core, move |c| {
                        if let Err(e) = c.resume(id) {
                            c.note(e);
                        }
                    });
                }
                if ui.button("Desktop shortcut").on_hover_text("Double-click it to start or resume this game").clicked()
                {
                    let r = desktop_shortcut(v);
                    self.set_status(r.unwrap_or_else(|e| format!("Couldn't create shortcut: {e}")));
                }
                if v.frozen_at_ms.is_some() {
                    if self.confirm_quit == Some(v.id) {
                        let warn = RichText::new("Quit without saving?").color(Color32::from_rgb(230, 90, 80));
                        if ui.button(warn).clicked() {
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
                self.busy = false;
            }
            Err(_) => self.busy = true,
        }
        if self.capturing {
            self.capture_hotkey(&ctx);
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(4.0);
            ui.heading("Frozen games");
            ui.add_space(6.0);
            let views = self.views.clone();
            let (frozen, running): (Vec<_>, Vec<_>) = views.iter().partition(|v| v.frozen_at_ms.is_some());
            egui::ScrollArea::vertical().max_height(ui.available_height() - 190.0).show(ui, |ui| {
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
            });

            ui.add_space(8.0);
            ui.separator();
            egui::CollapsingHeader::new("Settings").default_open(false).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Freeze shortcut:");
                    if self.capturing {
                        ui.label(RichText::new("press keys…  (Esc cancels)").italics());
                    } else {
                        ui.monospace(&self.settings.hotkey);
                        if ui.button("Change").clicked() {
                            self.capturing = true;
                        }
                    }
                });
                let mut s = self.settings.clone();
                ui.checkbox(&mut s.evict_on_freeze, "Move frozen games' memory to disk")
                    .on_hover_text("Frees RAM for the next game. Resuming takes a moment longer.");
                ui.checkbox(&mut s.hide_frozen_windows, "Hide frozen games from the taskbar");
                ui.checkbox(&mut s.start_with_windows, "Start QuickSwitch with Windows");
                if s != self.settings {
                    self.apply_settings(s);
                }
                ui.add_space(6.0);
                ui.label("Steam: paste this into a game's Properties → Launch Options so Play resumes it:");
                let opt = format!("\"{}\" %command%", qs_launch_path());
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(&opt).monospace().size(11.0)).truncate());
                    if ui.button("Copy").clicked() {
                        ctx.copy_text(opt.clone());
                        self.set_status("Launch option copied");
                    }
                });
            });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                let text = if self.busy { "Working…".to_string() } else { self.status.clone() };
                ui.label(RichText::new(text).color(Color32::GRAY).size(12.0));
            });
        });
        // Keep "frozen N min ago" fresh without burning CPU.
        ctx.request_repaint_after(Duration::from_secs(20));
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
    {
        let c = core.lock().unwrap();
        let _ = autostart::set(c.settings.start_with_windows);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("QuickSwitch")
            .with_inner_size([420.0, 520.0])
            .with_min_inner_size([340.0, 360.0])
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

            // Tray icon and menu.
            let open = MenuItem::new("Open QuickSwitch", true, None);
            let resume_all = MenuItem::new("Resume all games", true, None);
            let quit = MenuItem::new("Quit QuickSwitch", true, None);
            let menu = Menu::new();
            let _ = menu.append_items(&[&open, &resume_all, &PredefinedMenuItem::separator(), &quit]);
            let tray = tray_icon::Icon::from_rgba(icon::rgba(32), 32, 32).ok().and_then(|icon| {
                TrayIconBuilder::new()
                    .with_tooltip("QuickSwitch")
                    .with_icon(icon)
                    .with_menu(Box::new(menu))
                    .with_menu_on_left_click(false)
                    .build()
                    .ok()
            });
            let (open_id, resume_id, quit_id) = (open.id().clone(), resume_all.id().clone(), quit.id().clone());
            let c = core.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                if e.id == open_id {
                    show_main_window();
                } else if e.id == resume_id {
                    with_core(&c, |c| c.resume_all());
                } else if e.id == quit_id {
                    // Never leave a game frozen and hidden with nobody to bring it back.
                    c.lock().unwrap().resume_all();
                    std::process::exit(0);
                }
            })));
            TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    show_main_window();
                }
            }));

            // Global hotkey.
            let hotkeys = GlobalHotKeyManager::new().ok();
            let configured = core.lock().unwrap().settings.hotkey.clone();
            let hotkey = HotKey::from_str(&configured)
                .ok()
                .filter(|hk| hotkeys.as_ref().is_some_and(|m| m.register(*hk).is_ok()));
            if hotkey.is_none() {
                core.lock().unwrap().status =
                    format!("Couldn't register {configured}; pick another shortcut in Settings");
            }
            let c = core.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed {
                    on_hotkey(&c);
                }
            }));

            server::spawn(core.clone(), show_main_window);

            // Forget games that were closed.
            let c = core.clone();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(3));
                    if c.lock().unwrap().prune() {
                        repaint();
                    }
                }
            });

            let settings = core.lock().unwrap().settings.clone();
            Ok(Box::new(App {
                core,
                _tray: tray,
                hotkeys,
                hotkey,
                capturing: false,
                confirm_quit: None,
                views: Vec::new(),
                settings,
                status: String::new(),
                busy: false,
            }))
        }),
    );
    if let Err(e) = result {
        eprintln!("QuickSwitch window failed: {e}");
    }
}
