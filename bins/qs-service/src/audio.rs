//! Muting and unmuting, one at a time and in order, on a thread of its own (`pw-dump` and
//! `wpctl` take tens of milliseconds, seconds when the system is busy swapping a game back in).

use std::sync::mpsc::{Sender, channel};
use std::time::Instant;

pub struct AudioQueue(Sender<(Vec<u32>, bool, String)>);

impl AudioQueue {
    pub fn new() -> Self {
        let (tx, rx) = channel::<(Vec<u32>, bool, String)>();
        std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || {
                for (pids, muted, title) in rx {
                    let t0 = Instant::now();
                    let verb = if muted { "mute" } else { "unmute" };
                    match qs_platform_linux::audio::set_muted(&pids, muted) {
                        Ok(n) => crate::log!("{verb} {title}: {n} stream(s) in {} ms", t0.elapsed().as_millis()),
                        Err(e) => crate::log!("{verb} {title} failed: {e}"),
                    }
                }
            })
            .expect("spawn audio thread");
        Self(tx)
    }

    pub fn set(&self, pids: Vec<u32>, muted: bool, title: &str) {
        if !pids.is_empty() {
            let _ = self.0.send((pids, muted, title.to_string()));
        }
    }
}
