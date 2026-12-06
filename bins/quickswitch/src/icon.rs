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
