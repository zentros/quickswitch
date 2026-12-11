//! Muting and unmuting games' sound, in order, off the engine lock.
//!
//! On Linux each change runs `pw-dump` and `wpctl`: tens of milliseconds normally, seconds when
//! the system is busy paging a game back in. Holding the engine for that made Guide and resume
//! wait. Requests run one at a time in the order they were made, so "mute, then unmute" can
//! never land the wrong way round.

use crate::os::audio;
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
                    let r = audio::set_muted(&pids, muted);
                    let verb = if muted { "mute" } else { "unmute" };
                    match r {
                        Ok(n) => crate::log_line(
                            "audio",
                            format_args!("{verb} {title}: {n} stream(s) in {} ms", t0.elapsed().as_millis()),
                        ),
                        Err(e) => crate::log_line("audio", format_args!("{verb} {title} failed: {e}")),
                    }
                }
            })
            .expect("spawn audio thread");
        Self(tx)
    }

    /// Queues a change; returns at once.
    pub fn set(&self, pids: Vec<u32>, muted: bool, title: &str) {
        if !pids.is_empty() {
            let _ = self.0.send((pids, muted, title.to_string()));
        }
    }
}

impl Default for AudioQueue {
    fn default() -> Self {
        Self::new()
    }
}
