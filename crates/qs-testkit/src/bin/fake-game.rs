//! A stand-in for a game: holds memory, keeps it hot, and proves it is running by bumping a
//! counter in a file every 10 ms. Freezing it must stop the counter; thawing must restart it.
//!
//! fake-game [--mb N] [--children K] [--tick-file PATH] [--lifetime SECS]

use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

fn main() {
    let args: Vec<String> = env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let mb: usize = arg("--mb").and_then(|v| v.parse().ok()).unwrap_or(256);
    let children: usize = arg("--children").and_then(|v| v.parse().ok()).unwrap_or(0);
    let tick_file = arg("--tick-file");
    let lifetime = Duration::from_secs(arg("--lifetime").and_then(|v| v.parse().ok()).unwrap_or(600));

    let mut kids = Vec::new();
    for i in 0..children {
        let mut cmd = process::Command::new(env::current_exe().expect("own path"));
        cmd.args(["--mb", "16", "--lifetime", &lifetime.as_secs().to_string()]);
        if let Some(t) = &tick_file {
            cmd.args(["--tick-file", &format!("{t}.child{i}")]);
        }
        kids.push(cmd.spawn().expect("spawn child"));
    }

    // Touch every page so the memory is really resident, like a loaded game level.
    let mut mem = vec![0u8; mb * 1024 * 1024];
    for (i, b) in mem.iter_mut().enumerate().step_by(4096) {
        *b = i as u8;
    }

    let t0 = Instant::now();
    let mut tick: u64 = 0;
    while t0.elapsed() < lifetime {
        tick += 1;
        // Keep one page per MiB warm per tick.
        let page = (tick as usize * 4096) % mem.len().max(1);
        if let Some(b) = mem.get_mut(page) {
            *b = b.wrapping_add(1);
        }
        if let Some(t) = &tick_file {
            let _ = fs::write(t, tick.to_string());
        }
        thread::sleep(Duration::from_millis(10));
    }
    for mut k in kids {
        let _ = k.kill();
    }
    std::hint::black_box(&mem);
}
