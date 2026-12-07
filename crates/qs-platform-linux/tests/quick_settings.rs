//! Quick settings against the real system services (docs/LINUX.md §5c, phase 7).
//!
//! `QS_PIPEWIRE_TEST=1`: PipeWire and WirePlumber run for this user with a null sink (CI starts
//! them); checks the outputs, the default, volume, mute, and muting one program's stream.
//! `QS_SLEEP_TEST=1`: logind runs; checks the launcher holds its sleep delay lock.
//! Skipped otherwise.
#![cfg(target_os = "linux")]

use qs_platform_linux::audio;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A WAV file of `secs` seconds of silence.
fn silence(secs: u32) -> Vec<u8> {
    let (rate, ch, bits) = (48_000u32, 2u16, 16u16);
    let data = rate * secs * u32::from(ch) * u32::from(bits / 8);
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&ch.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * u32::from(ch) * u32::from(bits / 8)).to_le_bytes());
    w.extend_from_slice(&(ch * bits / 8).to_le_bytes());
    w.extend_from_slice(&bits.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    w.resize(w.len() + data as usize, 0);
    w
}

/// Whether PipeWire node `id` is muted, from `pw-dump`.
fn node_muted(id: u64) -> Option<bool> {
    let out = Command::new("pw-dump").arg(id.to_string()).output().ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let props = v.as_array()?.first()?["info"]["params"]["Props"].as_array()?.clone();
    props.iter().find_map(|p| p["mute"].as_bool())
}

fn stream_of(pid: u32) -> Option<u64> {
    let out = Command::new("pw-dump").output().ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    v.as_array()?.iter().find_map(|o| {
        let p = &o["info"]["props"];
        let of = p["application.process.id"].as_u64().or_else(|| p["application.process.id"].as_str()?.parse().ok());
        (p["media.class"] == "Stream/Output/Audio" && of == Some(u64::from(pid))).then(|| o["id"].as_u64()).flatten()
    })
}

#[test]
fn pipewire_sound_settings() {
    if std::env::var_os("QS_PIPEWIRE_TEST").is_none() {
        return eprintln!("skipped: QS_PIPEWIRE_TEST isn't set");
    }
    // Two outputs, made here, so there is a default to change.
    // (They stay after pw-cli exits: object.linger.)
    for (name, desc) in [("qs-one", "QS Speakers"), ("qs-two", "QS TV")] {
        let props = format!(
            "{{ factory.name=support.null-audio-sink node.name={name} node.description=\"{desc}\" \
             media.class=Audio/Sink object.linger=true audio.position=[FL FR] }}"
        );
        let ok = Command::new("pw-cli").args(["create-node", "adapter", &props]).stdin(Stdio::null()).status().unwrap();
        assert!(ok.success(), "pw-cli create-node failed");
    }
    let outs = until("both outputs", || {
        let o = audio::outputs().ok()?;
        (o.iter().filter(|o| o.name.starts_with("QS ")).count() == 2).then_some(o)
    });
    eprintln!("outputs: {outs:?}");
    let tv = outs.iter().find(|o| o.name == "QS TV").unwrap().clone();
    audio::set_default_output(&tv.id).unwrap();
    until("QS TV as the default", || audio::outputs().ok()?.iter().any(|o| o.id == tv.id && o.default).then_some(()));

    audio::set_volume(0.3).unwrap();
    let (level, muted) = audio::volume().unwrap();
    assert!((level - 0.3).abs() < 0.02 && !muted, "{level} {muted}");
    audio::set_output_muted(true).unwrap();
    assert!(audio::volume().unwrap().1);
    audio::set_output_muted(false).unwrap();
    assert!(!audio::volume().unwrap().1);

    // A game playing sound: muted when it freezes, by its pid.
    let wav = std::env::temp_dir().join(format!("qs-silence-{}.wav", std::process::id()));
    std::fs::write(&wav, silence(60)).unwrap();
    let player = Kill(Command::new("pw-play").arg(&wav).spawn().unwrap());
    let pid = player.0.id();
    let stream = until("pw-play's stream", || stream_of(pid));
    assert_eq!(audio::set_muted(&[pid], true).unwrap(), 1);
    until("the stream muted", || node_muted(stream).filter(|m| *m).map(drop));
    assert_eq!(audio::set_muted(&[pid], false).unwrap(), 1);
    until("the stream unmuted", || node_muted(stream).filter(|m| !*m).map(drop));
    assert_eq!(audio::set_muted(&[1], true).unwrap(), 0);
    drop(player);
    let _ = std::fs::remove_file(wav);
}

#[test]
fn sleep_delay_lock() {
    if std::env::var_os("QS_SLEEP_TEST").is_none() {
        return eprintln!("skipped: QS_SLEEP_TEST isn't set");
    }
    qs_platform_linux::system::on_power_events(|e| eprintln!("power event: {e:?}")).unwrap();
    until("QS Launcher's delay lock", || {
        let out = Command::new("systemd-inhibit").arg("--list").output().ok()?;
        let list = String::from_utf8_lossy(&out.stdout).into_owned();
        list.lines().find(|l| l.contains("QS Launcher") && l.contains("delay")).map(|l| eprintln!("{l}"))
    });
}
