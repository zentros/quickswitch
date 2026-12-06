//! The tray icon, drawn in code: a rounded blue tile with a white "pause" sign.

pub fn rgba(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let r = s * 0.22; // corner radius
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance outside the rounded rectangle (negative = inside).
            let dx = (r - fx).max(fx - (s - r)).max(0.0);
            let dy = (r - fy).max(fy - (s - r)).max(0.0);
            let outside = (dx * dx + dy * dy).sqrt() - r;
            let inside_tile = (dx == 0.0 || dy == 0.0) || outside <= 0.0;
            if !inside_tile {
                continue;
            }
            let bar = |x0: f32| fx >= s * x0 && fx < s * (x0 + 0.16) && fy >= s * 0.27 && fy < s * 0.73;
            let white = bar(0.30) || bar(0.54);
            let i = ((y * size + x) * 4) as usize;
            let c = if white { [255, 255, 255] } else { [38, 110, 235] };
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    px
}

/// 3x5 pixel digits for the badge, one row per entry, high bit on the left.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

/// The icon with an orange badge showing how many games are frozen (9 at most). `count == 0`
/// gives the plain icon.
pub fn rgba_badged(size: u32, count: usize) -> Vec<u8> {
    let mut px = rgba(size);
    if count == 0 {
        return px;
    }
    let s = size as f32;
    let (cx, cy, rad) = (s * 0.70, s * 0.70, s * 0.30);
    let scale = (size / 16).max(1);
    let digit = DIGITS[count.min(9)];
    let (dw, dh) = (3 * scale, 5 * scale);
    let (dx0, dy0) = ((cx - dw as f32 / 2.0).round() as u32, (cy - dh as f32 / 2.0).round() as u32);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            if d > rad + 1.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            // A thin dark ring separates the badge from the tile.
            let mut c = if d > rad { [20, 40, 90] } else { [245, 130, 32] };
            if x >= dx0 && x < dx0 + dw && y >= dy0 && y < dy0 + dh {
                let (gx, gy) = ((x - dx0) / scale, (y - dy0) / scale);
                if digit[gy as usize] & (4 >> gx) != 0 {
                    c = [255, 255, 255];
                }
            }
            px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_shows_the_count() {
        let plain = rgba(32);
        assert_eq!(rgba_badged(32, 0), plain);
        let one = rgba_badged(32, 1);
        let three = rgba_badged(32, 3);
        assert_ne!(one, plain);
        assert_ne!(one, three);
        let orange = one.chunks_exact(4).filter(|p| p[..3] == [245, 130, 32]).count();
        assert!(orange > 40, "badge too small: {orange} px");
        // Set QS_DUMP_ICON to a folder to look at the result.
        if let Some(dir) = std::env::var_os("QS_DUMP_ICON") {
            for (n, size) in [(2, 32), (2, 64)] {
                let f = std::fs::File::create(std::path::Path::new(&dir).join(format!("badge-{size}.png"))).unwrap();
                let mut enc = png::Encoder::new(f, size, size);
                enc.set_color(png::ColorType::Rgba);
                enc.write_header().unwrap().write_image_data(&rgba_badged(size, n)).unwrap();
            }
        }
    }
}
