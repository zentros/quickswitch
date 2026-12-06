//! Pictures: decoded and shrunk on a background thread, turned into textures on the UI thread.
//! Each picture also gets an accent colour (for glows) and a load time (for fading in), and can
//! be asked for in a soft, blurred version for backgrounds.

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// Largest size kept for a picture.
const MAX_W: u32 = 1920;
const MAX_H: u32 = 1080;
/// Blurred backgrounds are this wide before blurring (then stretched: cheap and very soft).
const BLUR_W: u32 = 240;

#[derive(Clone)]
pub struct Pic {
    pub tex: TextureHandle,
    /// A saturated colour taken from the picture.
    pub color: Color32,
    pub loaded: Instant,
}

impl Pic {
    /// 0 → 1 over the first quarter second after loading.
    pub fn fade(&self) -> f32 {
        (self.loaded.elapsed().as_secs_f32() / 0.25).min(1.0)
    }
}

type Key = (PathBuf, bool);

pub struct Art {
    pics: HashMap<Key, Option<Pic>>,
    requested: HashSet<Key>,
    to_loader: Sender<Key>,
    from_loader: Receiver<(Key, Option<(ColorImage, Color32)>)>,
}

/// The picture's most vivid colour, brightened enough to glow.
fn accent(img: &image::RgbaImage) -> Color32 {
    let small = image::imageops::thumbnail(img, 24, 24);
    let (mut r, mut g, mut b, mut wsum) = (0f32, 0f32, 0f32, 0f32);
    for p in small.pixels() {
        let [pr, pg, pb, pa] = p.0.map(f32::from);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        // Saturated, reasonably bright pixels count most.
        let w = ((max - min) / 255.0).powi(2) * (max / 255.0) * (pa / 255.0) + 0.002;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        wsum += w;
    }
    let (r, g, b) = (r / wsum, g / wsum, b / wsum);
    let max = r.max(g).max(b).max(1.0);
    let k = 225.0 / max;
    Color32::from_rgb((r * k) as u8, (g * k) as u8, (b * k) as u8)
}

fn decode(path: &Path, blur: bool) -> Option<(ColorImage, Color32)> {
    let img = image::open(path).ok()?;
    let img = if blur {
        let small = img.thumbnail(BLUR_W, BLUR_W);
        image::DynamicImage::ImageRgba8(image::imageops::blur(&small.to_rgba8(), 3.0))
    } else if img.width() > MAX_W || img.height() > MAX_H {
        img.thumbnail(MAX_W, MAX_H)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let color = accent(&rgba);
    let ci = ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    Some((ci, color))
}

impl Art {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (to_loader, jobs) = channel::<Key>();
        let (done, from_loader) = channel();
        std::thread::Builder::new()
            .name("art".into())
            .spawn(move || {
                for key in jobs {
                    let img = decode(&key.0, key.1);
                    if done.send((key, img)).is_err() {
                        return;
                    }
                    wake();
                }
            })
            .expect("spawn art thread");
        Art { pics: HashMap::new(), requested: HashSet::new(), to_loader, from_loader }
    }

    /// Turns finished decodes into textures. Call once per frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((key, img)) = self.from_loader.try_recv() {
            let pic = img.map(|(i, color)| Pic {
                tex: ctx.load_texture(format!("{}:{}", key.0.display(), key.1), i, TextureOptions::LINEAR),
                color,
                loaded: Instant::now(),
            });
            self.pics.insert(key, pic);
        }
    }

    fn fetch(&mut self, path: &Path, blur: bool) -> Option<Pic> {
        let key = (path.to_path_buf(), blur);
        if let Some(p) = self.pics.get(&key) {
            return p.clone();
        }
        if self.requested.insert(key.clone()) {
            let _ = self.to_loader.send(key);
        }
        None
    }

    /// Whether loading `path` has finished (successfully or not).
    pub fn done(&self, path: &Path, blur: bool) -> bool {
        self.pics.contains_key(&(path.to_path_buf(), blur))
    }

    /// The picture at `path`, loading it in the background the first time.
    pub fn get(&mut self, path: Option<&Path>) -> Option<Pic> {
        self.fetch(path?, false)
    }

    /// A soft, blurred version, for backgrounds.
    pub fn blurred(&mut self, path: Option<&Path>) -> Option<Pic> {
        self.fetch(path?, true)
    }

    /// Forgets a picture so it is read again (a new screenshot under the same name).
    pub fn forget(&mut self, path: &Path) {
        for blur in [false, true] {
            let key = (path.to_path_buf(), blur);
            self.pics.remove(&key);
            self.requested.remove(&key);
        }
    }
}
