use eframe::egui::{self, Color32, RichText, Stroke};
use qs_core::chord::bits;
use qs_ipc::service::{MemoryInfo, ServiceReply, ServiceRequest, SessionInfo, client::Client};
use qs_platform::human_bytes;
use qs_platform::state::SessionState;
use qs_platform_linux::gamepad::{Pads, SLOTS};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

// The Frontier palette: black and dark grey, red as the only accent.
const BASE: Color32 = Color32::from_rgb(0x0e, 0x0e, 0x0e);
const SURFACE: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
const SURFACE1: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe6, 0xe6);
const SUBTEXT: Color32 = Color32::from_rgb(0x9a, 0x9a, 0x9a);
const RED: Color32 = Color32::from_rgb(0xc4, 0x16, 0x1c);
const BRIGHT_RED: Color32 = Color32::from_rgb(0xe0, 0x38, 0x3e);

/// A second Close within this time confirms it.
const CONFIRM: Duration = Duration::from_secs(3);

pub struct MakeRoom {
    pub message: String,
    pub offer: Option<u64>,
    pub block: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Key {
    Up,
    Down,
    Accept,
    Close,
    Back,
}

/// What the background thread learned from the service.
enum Update {
    Sessions(Vec<SessionInfo>, Option<MemoryInfo>),
    Said(String),
    Offline,
}

/// Talks to the service off the UI thread: requests in, updates out.
fn worker(rx: Receiver<ServiceRequest>, tx: Sender<Update>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut client: Option<Client> = None;
        loop {
            let req = rx.recv_timeout(Duration::from_millis(500)).ok();
            if client.is_none() {
                client = Client::connect().ok();
            }
            let Some(c) = client.as_mut() else {
                let _ = tx.send(Update::Offline);
                ctx.request_repaint();
                continue;
            };
            if let Some(req) = req {
                let said = match c.call(&req) {
                    Ok(ServiceReply::Accepted { state, .. }) => format!("OK: {state}"),
                    Ok(ServiceReply::Busy { state, .. }) => format!("Busy ({state}), try again"),
                    Ok(ServiceReply::Ok) => "Done".into(),
                    Ok(ServiceReply::Error { message }) => message,
                    Ok(other) => format!("{other:?}"),
                    Err(e) => {
                        client = None;
                        format!("Lost the service: {e}")
                    }
                };
                let _ = tx.send(Update::Said(said));
            }
            let Some(c) = client.as_mut() else { continue };
            match c.call(&ServiceRequest::Memory) {
                Ok(ServiceReply::Memory { memory, sessions }) => {
                    let _ = tx.send(Update::Sessions(sessions, Some(memory)));
                }
                _ => client = None,
            }
            ctx.request_repaint();
        }
    });
}

struct App {
    room: Option<MakeRoom>,
    sessions: Vec<SessionInfo>,
    memory: Option<MemoryInfo>,
    offline: bool,
    sel: usize,
    said: Option<(String, Instant)>,
    armed_close: Option<(u64, Instant)>,
    req: Sender<ServiceRequest>,
    updates: Receiver<Update>,
    pads: Option<Pads>,
    prev: u32,
    preview: Option<(u64, egui::TextureHandle)>,
    exit_code: std::sync::Arc<std::sync::atomic::AtomicI32>,
}

impl App {
    fn keys(&mut self, ctx: &egui::Context) -> Vec<Key> {
        let mut out = Vec::new();
        if let Some(p) = &self.pads {
            let now = (0..SLOTS).filter_map(|s| p.read(s)).fold(0u32, |a, g| a | u32::from(g.buttons));
            let pressed = now & !self.prev;
            self.prev = now;
            for (bit, k) in [(bits::UP, Key::Up), (bits::DOWN, Key::Down), (bits::A, Key::Accept), (bits::X, Key::Close), (bits::B, Key::Back)] {
                if pressed & bit != 0 {
                    out.push(k);
                }
            }
        }
        ctx.input(|i| {
            for (key, k) in [
                (egui::Key::ArrowUp, Key::Up),
                (egui::Key::ArrowDown, Key::Down),
                (egui::Key::Enter, Key::Accept),
                (egui::Key::Delete, Key::Close),
                (egui::Key::Escape, Key::Back),
            ] {
                if i.key_pressed(key) {
                    out.push(k);
                }
            }
        });
        out
    }

    fn say(&mut self, s: impl Into<String>) {
        self.said = Some((s.into(), Instant::now()));
    }

    fn leave(&self, ctx: &egui::Context, code: i32) {
        self.exit_code.store(code, std::sync::atomic::Ordering::Relaxed);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Choices on the make-room screen: (label, what it does).
    fn room_choices(&self) -> Vec<(&'static str, i32)> {
        let mut c = Vec::new();
        if self.room.as_ref().is_some_and(|r| r.offer.is_some()) {
            c.push(("Close the suspended game and start", 2));
        }
        if !self.room.as_ref().is_some_and(|r| r.block) {
            c.push(("Start anyway", 0));
        }
        c.push(("Don't start", 1));
        c
    }

    fn act(&mut self, ctx: &egui::Context, k: Key) {
        if self.room.is_some() {
            let n = self.room_choices().len();
            match k {
                Key::Up => self.sel = self.sel.saturating_sub(1),
                Key::Down => self.sel = (self.sel + 1).min(n - 1),
                Key::Back => self.leave(ctx, 1),
                Key::Accept => {
                    let (_, what) = self.room_choices()[self.sel.min(n - 1)];
                    if what == 2 {
                        if let Some(id) = self.room.as_ref().and_then(|r| r.offer)
                            && let Ok(mut c) = Client::connect()
                        {
                            let _ = c.call(&ServiceRequest::Terminate { id });
                        }
                        self.leave(ctx, 0);
                    } else {
                        self.leave(ctx, what);
                    }
                }
                Key::Close => {}
            }
            return;
        }
        let n = self.sessions.len();
        match k {
            Key::Up => self.sel = self.sel.saturating_sub(1),
            Key::Down => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Key::Back => self.leave(ctx, 0),
            Key::Accept => {
                let Some(s) = self.sessions.get(self.sel) else { return };
                let req = match s.state {
                    SessionState::Suspended | SessionState::RecoveryRequired => ServiceRequest::Resume { id: s.id },
                    SessionState::Running => ServiceRequest::Suspend { id: s.id },
                    st => return self.say(format!("{} is {st}", s.title)),
                };
                let resume = matches!(req, ServiceRequest::Resume { .. });
                let _ = self.req.send(req);
                if resume {
                    // The game comes to the front; the overlay gets out of its way.
                    self.leave(ctx, 0);
                }
            }
            Key::Close => {
                let Some(s) = self.sessions.get(self.sel) else { return };
                let id = s.id;
                if self.armed_close.is_some_and(|(a, at)| a == id && at.elapsed() < CONFIRM) {
                    self.armed_close = None;
                    let _ = self.req.send(ServiceRequest::Terminate { id });
                } else {
                    self.armed_close = Some((id, Instant::now()));
                    let t = s.title.clone();
                    self.say(format!("Press X again to close {t}. Unsaved progress is lost."));
                }
            }
        }
    }

    fn load_preview(&mut self, ctx: &egui::Context) {
        let Some(s) = self.sessions.get(self.sel) else { return };
        if self.preview.as_ref().is_some_and(|(id, _)| *id == s.id) || s.state != SessionState::Suspended {
            return;
        }
        let path = qs_store::default_state_dir().join("service").join("shots").join(format!("{}.png", s.id));
        let Some(img) = read_png(&path) else { return };
        let tex = ctx.load_texture(format!("shot{}", s.id), img, egui::TextureOptions::LINEAR);
        self.preview = Some((s.id, tex));
    }
}

fn read_png(path: &std::path::Path) -> Option<egui::ColorImage> {
    let mut dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        _ => return None,
    };
    Some(egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba))
}

fn state_color(s: SessionState) -> Color32 {
    match s {
        SessionState::Running => TEXT,
        SessionState::Suspended => SUBTEXT,
        SessionState::RecoveryRequired => BRIGHT_RED,
        _ => RED,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(u) = self.updates.try_recv() {
            match u {
                Update::Sessions(s, m) => {
                    self.sessions = s;
                    self.memory = m;
                    self.offline = false;
                    self.sel = self.sel.min(self.sessions.len().saturating_sub(1));
                }
                Update::Said(s) => self.say(s),
                Update::Offline => self.offline = true,
            }
        }
        for k in self.keys(&ctx) {
            self.act(&ctx, k);
        }
        self.load_preview(&ctx);
        ctx.request_repaint_after(Duration::from_millis(16));

        egui::Frame::new().fill(BASE).inner_margin(32.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if let Some(room) = &self.room {
                ui.label(RichText::new("Video memory is short").size(30.0).color(TEXT).strong());
                ui.add_space(8.0);
                ui.label(RichText::new(&room.message).size(18.0).color(SUBTEXT));
                ui.add_space(24.0);
                for (i, (label, _)) in self.room_choices().iter().enumerate() {
                    row(ui, i == self.sel, |ui| {
                        ui.label(RichText::new(*label).size(22.0).color(TEXT));
                    });
                }
                return;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("QuickSwitch").size(30.0).color(TEXT).strong());
                ui.add_space(24.0);
                if let Some(m) = &self.memory {
                    let ram = format!("RAM {} free of {}", human_bytes(m.ram_available), human_bytes(m.ram_total));
                    ui.label(RichText::new(ram).size(16.0).color(SUBTEXT));
                    if let (Some(u), Some(t)) = (m.vram_used, m.vram_total) {
                        let low = t.saturating_sub(u) < (768 << 20);
                        let vram = format!("   VRAM {} used of {}", human_bytes(u), human_bytes(t));
                        ui.label(RichText::new(vram).size(16.0).color(if low { BRIGHT_RED } else { SUBTEXT }));
                    }
                }
            });
            ui.add_space(16.0);
            if self.offline {
                ui.label(RichText::new("The QuickSwitch service isn't running.").size(20.0).color(BRIGHT_RED));
                ui.label(RichText::new("systemctl --user start quickswitch").size(16.0).color(SUBTEXT).monospace());
            } else if self.sessions.is_empty() {
                ui.label(RichText::new("No games yet. Start one from Steam (with qs-wrap %command% in its launch options).").size(18.0).color(SUBTEXT));
            }
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() * 0.55);
                    for (i, s) in self.sessions.iter().enumerate() {
                        row(ui, i == self.sel, |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&s.title).size(22.0).color(TEXT));
                                let vram = s.vram.map(|v| format!(" · VRAM {}", human_bytes(v))).unwrap_or_default();
                                let detail = format!("RAM {} · swap {}{vram}", human_bytes(s.resident), human_bytes(s.swapped));
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(s.state.label()).size(15.0).color(state_color(s.state)).strong());
                                    ui.label(RichText::new(detail).size(15.0).color(SUBTEXT));
                                });
                                if let Some(e) = &s.last_error {
                                    ui.label(RichText::new(e).size(14.0).color(BRIGHT_RED));
                                }
                            });
                        });
                    }
                });
                if let Some((_, tex)) = &self.preview
                    && self.sessions.get(self.sel).is_some_and(|s| s.state == SessionState::Suspended)
                {
                    let w = ui.available_width().min(640.0);
                    let size = tex.resolution_vec2();
                    ui.add(egui::Image::new(tex).fit_to_exact_size(egui::vec2(w, w * size.y / size.x.max(1.0))).corner_radius(10.0));
                }
            });
            ui.add_space(16.0);
            let hint = match self.sessions.get(self.sel).map(|s| s.state) {
                Some(SessionState::Running) => "A suspend · X close · B back",
                Some(SessionState::Suspended | SessionState::RecoveryRequired) => "A resume · X close · B back",
                _ => "B back",
            };
            ui.label(RichText::new(hint).size(16.0).color(SUBTEXT));
            if let Some((msg, at)) = &self.said
                && at.elapsed() < Duration::from_secs(5)
            {
                ui.label(RichText::new(msg).size(16.0).color(TEXT));
            }
        });
    }
}

fn row(ui: &mut egui::Ui, selected: bool, body: impl FnOnce(&mut egui::Ui)) {
    let stroke = if selected { Stroke::new(2.0, RED) } else { Stroke::new(1.0, SURFACE1) };
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(stroke)
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(16, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    ui.add_space(8.0);
}

pub fn run(room: Option<MakeRoom>) -> i32 {
    let exit_code = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(if room.is_some() { 1 } else { 0 }));
    let code = exit_code.clone();
    let viewport = egui::ViewportBuilder::default()
        .with_title("QuickSwitch")
        .with_decorations(false)
        .with_fullscreen(std::env::var_os("QS_WINDOWED").is_none())
        .with_inner_size([1280.0, 720.0]);
    let r = eframe::run_native(
        "QuickSwitch overlay",
        eframe::NativeOptions { viewport, ..Default::default() },
        Box::new(move |cc| {
            let mut v = egui::Visuals::dark();
            v.panel_fill = BASE;
            v.window_fill = BASE;
            v.override_text_color = Some(TEXT);
            v.selection.bg_fill = RED;
            cc.egui_ctx.set_visuals(v);
            let (req_tx, req_rx) = channel();
            let (up_tx, up_rx) = channel();
            worker(req_rx, up_tx, cc.egui_ctx.clone());
            Ok(Box::new(App {
                room,
                sessions: Vec::new(),
                memory: None,
                offline: false,
                sel: 0,
                said: None,
                armed_close: None,
                req: req_tx,
                updates: up_rx,
                pads: Pads::open(),
                prev: 0,
                preview: None,
                exit_code: code,
            }))
        }),
    );
    if let Err(e) = r {
        eprintln!("qs-overlay: {e}");
        return 1;
    }
    exit_code.load(std::sync::atomic::Ordering::Relaxed)
}
