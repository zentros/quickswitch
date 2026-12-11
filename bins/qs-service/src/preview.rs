//! A picture of a game as it was suspended, for frontends (the overlay shows it):
//! `$XDG_STATE_HOME/quickswitch/service/shots/<id>.png`. Taken after the freeze, on a thread
//! of its own; the frozen game is still what the display shows.

use std::path::PathBuf;

pub fn path(id: u64) -> PathBuf {
    qs_store::default_state_dir().join("service").join("shots").join(format!("{id}.png"))
}

/// `pids`: the game's processes. Under gamescope the picture is what the screen shows, so call
/// this before anything else (Steam) comes to the front.
pub fn save(id: u64, pids: &[u32]) {
    {
        let t0 = std::time::Instant::now();
        let Some(&window) = qs_platform_linux::desktop::visible_windows(pids).first() else {
            crate::log!("no picture of session {id} (no window of its own found)");
            return;
        };
        let Some(shot) = qs_platform_linux::system::capture_window(window) else {
            crate::log!("no picture of session {id} (no gamescope or X11 picture available)");
            return;
        };
        let p = path(id);
        let _ = std::fs::create_dir_all(p.parent().unwrap_or(&p));
        let ok = std::fs::File::create(&p).ok().is_some_and(|f| {
            let mut enc = png::Encoder::new(std::io::BufWriter::new(f), shot.width, shot.height);
            enc.set_color(png::ColorType::Rgba);
            enc.set_compression(png::Compression::Fast);
            enc.write_header().and_then(|mut w| w.write_image_data(&shot.rgba)).is_ok()
        });
        if ok {
            crate::log!("picture of session {id} in {} ms", t0.elapsed().as_millis());
        }
    }
}
