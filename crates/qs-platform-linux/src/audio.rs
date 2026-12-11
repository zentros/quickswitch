//! Sound on Linux: PipeWire. What is there comes from `pw-dump` (JSON); changes go through
//! `wpctl` (WirePlumber). Both ship with PipeWire on every distro that uses it.

use qs_platform::{Error, Result};
use serde_json::Value;
use std::process::Command;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

/// How long a PipeWire tool may take. `pw-dump` asks every stream for its parameters, and a
/// stream that lives in a frozen game can't answer until the game is thawed: without a limit,
/// any call made while a game is suspended would wait for that game.
const TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn run(cmd: &'static str, args: &[&str]) -> Result<String> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::os(cmd, e))?;
    // Read while it runs (pw-dump writes far more than a pipe holds).
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = std::time::Instant::now() + TOOL_TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(|e| Error::os(cmd, e))? {
            Some(s) => break s,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Error::Other(format!(
                    "{cmd} {}: no answer within {} s (a suspended game's audio stream can't answer)",
                    args.join(" "),
                    TOOL_TIMEOUT.as_secs()
                )));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    };
    let out = reader.join().unwrap_or_default();
    if !status.success() {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.read_to_string(&mut err);
        }
        return Err(Error::Other(format!("{cmd} {}: {}", args.join(" "), err.trim())));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn dump() -> Result<Vec<Value>> {
    let text = run("pw-dump", &[])?;
    serde_json::from_str(&text).map_err(|e| Error::Other(format!("pw-dump: {e}")))
}

fn props(o: &Value) -> &Value {
    &o["info"]["props"]
}

fn class(o: &Value) -> &str {
    props(o)["media.class"].as_str().unwrap_or_default()
}

/// A property that PipeWire writes as a number or as a string.
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

/// The process a stream plays for: on the stream itself (programs using PulseAudio, Wine's
/// included), or on the PipeWire client it belongs to (native PipeWire programs).
fn pid_of(objects: &[Value], stream: &Value) -> Option<u32> {
    let p = props(stream);
    let pid = number(&p["application.process.id"]).or_else(|| {
        let client = number(&p["client.id"])?;
        let c = objects.iter().find(|o| o["id"].as_u64() == Some(client))?;
        number(&props(c)["application.process.id"])
    })?;
    u32::try_from(pid).ok()
}

/// The audio streams playing from `pids`.
pub fn streams_of(objects: &[Value], pids: &[u32]) -> Vec<u64> {
    objects
        .iter()
        .filter(|o| class(o) == "Stream/Output/Audio")
        .filter(|o| pid_of(objects, o).is_some_and(|p| pids.contains(&p)))
        .filter_map(|o| o["id"].as_u64())
        .collect()
}

/// Everything PipeWire has, from `pw-dump`.
pub fn dump_objects() -> Result<Vec<Value>> {
    dump()
}

/// Mutes or unmutes the sound of `pids`; returns how many streams changed.
pub fn set_muted(pids: &[u32], muted: bool) -> Result<usize> {
    let ids = streams_of(&dump()?, pids);
    for id in &ids {
        run("wpctl", &["set-mute", &id.to_string(), if muted { "1" } else { "0" }])?;
    }
    Ok(ids.len())
}

/// A sound output (speakers, headphones, a TV over HDMI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// The `node.name` of the default sink, from the "default" metadata.
fn default_sink(objects: &[Value]) -> Option<String> {
    // A metadata object keeps its props at the top level (nodes keep theirs under "info").
    let named = |o: &Value| [&o["props"], props(o)].iter().any(|p| p["metadata.name"].as_str() == Some("default"));
    let meta = objects.iter().find(|o| o["type"].as_str() == Some("PipeWire:Interface:Metadata") && named(o))?;
    let entry = meta["metadata"].as_array()?.iter().find(|e| e["key"].as_str() == Some("default.audio.sink"))?;
    // The value is `{"name": "..."}`, or that as a JSON string in older versions.
    let v = &entry["value"];
    let v = match v.as_str() {
        Some(s) => serde_json::from_str::<Value>(s).ok()?,
        None => v.clone(),
    };
    v["name"].as_str().map(String::from)
}

fn parse_outputs(objects: &[Value]) -> Vec<Output> {
    let default = default_sink(objects);
    objects
        .iter()
        .filter(|o| class(o) == "Audio/Sink")
        .filter_map(|o| {
            let p = props(o);
            let node = p["node.name"].as_str().unwrap_or_default();
            let name = p["node.description"].as_str().or(p["node.nick"].as_str()).unwrap_or(node);
            Some(Output {
                id: o["id"].as_u64()?.to_string(),
                name: name.to_string(),
                default: default.as_deref() == Some(node),
            })
        })
        .collect()
}

pub fn outputs() -> Result<Vec<Output>> {
    Ok(parse_outputs(&dump()?))
}

pub fn set_default_output(id: &str) -> Result<()> {
    run("wpctl", &["set-default", id]).map(drop)
}

/// `wpctl get-volume`: "Volume: 0.40", with " [MUTED]" when muted.
fn parse_volume(text: &str) -> Option<(f32, bool)> {
    let rest = text.trim().strip_prefix("Volume:")?;
    let level: f32 = rest.split_whitespace().next()?.parse().ok()?;
    Some((level.clamp(0.0, 1.0), rest.contains("[MUTED]")))
}

/// Master volume (0.0 to 1.0) and whether it is muted.
pub fn volume() -> Result<(f32, bool)> {
    let text = run("wpctl", &["get-volume", SINK])?;
    parse_volume(&text).ok_or_else(|| Error::Other(format!("wpctl get-volume: {}", text.trim())))
}

pub fn set_volume(level: f32) -> Result<()> {
    run("wpctl", &["set-volume", SINK, &format!("{:.2}", level.clamp(0.0, 1.0))]).map(drop)
}

pub fn set_output_muted(muted: bool) -> Result<()> {
    run("wpctl", &["set-mute", SINK, if muted { "1" } else { "0" }]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Value> {
        serde_json::from_str(
            r#"[
            {"id": 0, "type": "PipeWire:Interface:Core", "info": {"props": {}}},
            {"id": 31, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "settings"},
             "metadata": []},
            {"id": 32, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
             "metadata": [
                {"subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON",
                 "value": {"name": "alsa_output.hdmi"}}
             ]},
            {"id": 50, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Audio/Sink", "node.name": "alsa_output.analog",
                "node.description": "Speakers"}}},
            {"id": 51, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Audio/Sink", "node.name": "alsa_output.hdmi", "node.nick": "LG TV"}}},
            {"id": 70, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Output/Audio", "application.process.id": "4242"}}},
            {"id": 71, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Output/Audio", "application.process.id": 4300}}},
            {"id": 80, "type": "PipeWire:Interface:Client", "info": {"props": {
                "application.process.id": 5000}}},
            {"id": 73, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Output/Audio", "client.id": 80}}},
            {"id": 72, "type": "PipeWire:Interface:Node", "info": {"props": {
                "media.class": "Stream/Input/Audio", "application.process.id": 4242}}}
        ]"#,
        )
        .unwrap()
    }

    #[test]
    fn lists_sinks_and_the_default() {
        let outs = parse_outputs(&sample());
        assert_eq!(
            outs,
            [
                Output { id: "50".into(), name: "Speakers".into(), default: false },
                Output { id: "51".into(), name: "LG TV".into(), default: true },
            ]
        );
    }

    #[test]
    fn finds_a_programs_playing_streams() {
        let objects = sample();
        assert_eq!(streams_of(&objects, &[4242]), [70]);
        assert_eq!(streams_of(&objects, &[4242, 4300]), [70, 71]);
        assert_eq!(streams_of(&objects, &[5000]), [73]);
        assert!(streams_of(&objects, &[1]).is_empty());
    }

    #[test]
    fn reads_wpctl_volume() {
        assert_eq!(parse_volume("Volume: 0.40\n"), Some((0.4, false)));
        assert_eq!(parse_volume("Volume: 1.20 [MUTED]\n"), Some((1.0, true)));
        assert_eq!(parse_volume("nope"), None);
    }
}
