//! Cover art: decoded and shrunk on a background thread, turned into textures on the UI thread.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

/// Largest size kept for a picture; covers are drawn at most about this big.
const MAX_W: u32 = 480;
const MAX_H: u32 = 720;

pub struct Art {
    textures: HashMap<PathBuf, Option<TextureHandle>>,
    requested: HashSet<PathBuf>,
    to_loader: Sender<PathBuf>,
    from_loader: Receiver<(PathBuf, Option<ColorImage>)>,
}

fn decode(path: &Path) -> Option<ColorImage> {
    let img = image::open(path).ok()?;
    let img = if img.width() > MAX_W || img.height() > MAX_H { img.thumbnail(MAX_W, MAX_H) } else { img };
    let rgba = img.to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}

impl Art {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (to_loader, jobs) = channel::<PathBuf>();
        let (done, from_loader) = channel();
        std::thread::Builder::new()
            .name("art".into())
            .spawn(move || {
                for path in jobs {
                    let img = decode(&path);
                    if done.send((path, img)).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .expect("spawn art thread");
        Art { textures: HashMap::new(), requested: HashSet::new(), to_loader, from_loader }
    }

    /// Turns finished decodes into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.from_loader.try_recv() {
            let tex = img.map(|i| ctx.load_texture(path.display().to_string(), i, TextureOptions::LINEAR));
            self.textures.insert(path, tex);
        }
    }

    /// The texture for `path`, loading it in the background the first time.
    pub fn get(&mut self, path: &Path) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(path) {
            return t.clone();
        }
        if self.requested.insert(path.to_path_buf()) {
            let _ = self.to_loader.send(path.to_path_buf());
        }
        None
    }

    /// Forgets a picture so it is read again (a new screenshot under the same name).
    pub fn forget(&mut self, path: &Path) {
        self.textures.remove(path);
        self.requested.remove(path);
    }
}
