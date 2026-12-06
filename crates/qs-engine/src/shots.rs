//! Last-frame screenshots of frozen games: `shots\<id>.png` (full size, for the resume cover)
//! and `shots\<id>-thumb.png` (for the game card), in the state folder.

use qs_platform_windows::system::Shot;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::Arc;

pub const THUMB_WIDTH: u32 = 320;

fn dir() -> PathBuf {
    qs_store::default_state_dir().join("shots")
}

pub fn full_path(id: u64) -> PathBuf {
    dir().join(format!("{id}.png"))
}

pub fn thumb_path(id: u64) -> PathBuf {
    dir().join(format!("{id}-thumb.png"))
}

/// Box-filter downscale to `width` pixels wide, keeping the aspect ratio.
pub fn downscale(shot: &Shot, width: u32) -> Shot {
    if shot.width <= width {
        return shot.clone();
    }
    let height = ((shot.height as u64 * width as u64) / shot.width as u64).max(1) as u32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let (y0, y1) = (y * shot.height / height, ((y + 1) * shot.height / height).max(y * shot.height / height + 1));
        for x in 0..width {
            let (x0, x1) = (x * shot.width / width, ((x + 1) * shot.width / width).max(x * shot.width / width + 1));
            let mut sum = [0u32; 3];
            let mut n = 0;
            for sy in y0..y1.min(shot.height) {
                for sx in x0..x1.min(shot.width) {
                    let i = ((sy * shot.width + sx) * 4) as usize;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += shot.rgba[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            rgba.extend_from_slice(&[(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
        }
    }
    Shot { width, height, rgba }
}

fn write_png(path: &PathBuf, shot: &Shot) -> Result<(), String> {
    let f = File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(BufWriter::new(f), shot.width, shot.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&shot.rgba).map_err(|e| e.to_string())
}

/// Saves both images on a background thread (encoding a 4K frame takes a moment).
pub fn save_async(id: u64, shot: Arc<Shot>) {
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(dir());
        // Thumbnail first: the window shows it as soon as it exists.
        let thumb = downscale(&shot, THUMB_WIDTH);
        let tmp = thumb_path(id).with_extension("tmp");
        if write_png(&tmp, &thumb).is_ok() {
            let _ = std::fs::rename(&tmp, thumb_path(id));
        }
        let tmp = full_path(id).with_extension("tmp");
        if write_png(&tmp, &shot).is_ok() {
            let _ = std::fs::rename(&tmp, full_path(id));
        }
    });
}

pub fn load(path: &PathBuf) -> Option<Shot> {
    let dec = png::Decoder::new(std::io::BufReader::new(File::open(path).ok()?));
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(Shot { width: info.width, height: info.height, rgba: buf })
}

pub fn remove(id: u64) {
    let _ = std::fs::remove_file(full_path(id));
    let _ = std::fs::remove_file(thumb_path(id));
}

/// Deletes pictures of games QuickSwitch no longer tracks.
pub fn clean(keep: &[u64]) {
    let Ok(entries) = std::fs::read_dir(dir()) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let id = name.split(['.', '-']).next().and_then(|s| s.parse::<u64>().ok());
        if id.is_none_or(|id| !keep.contains(&id)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_and_keeps_aspect() {
        // 4x2 image: left half black, right half white.
        let mut rgba = Vec::new();
        for _ in 0..2 {
            for x in 0..4 {
                let v = if x < 2 { 0 } else { 255 };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let s = downscale(&Shot { width: 4, height: 2, rgba }, 2);
        assert_eq!((s.width, s.height), (2, 1));
        assert_eq!(&s.rgba, &[0, 0, 0, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn png_round_trip() {
        let dir = std::env::temp_dir().join(format!("qs-shot-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.png");
        let shot = Shot { width: 3, height: 2, rgba: (0..24).map(|i| i as u8 * 10).collect() };
        write_png(&p, &shot).unwrap();
        let back = load(&p).unwrap();
        assert_eq!((back.width, back.height, back.rgba), (3, 2, shot.rgba));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
