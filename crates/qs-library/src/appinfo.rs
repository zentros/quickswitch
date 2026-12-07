//! Steam's `appcache/appinfo.vdf`: the details Steam keeps about every app in the library
//! (name, type, genres), in Valve's binary key-value format. Versions 27, 28 and 29 are read;
//! anything else is ignored (an empty list).

use std::collections::HashMap;

/// One app's details.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppInfo {
    pub appid: u32,
    pub name: String,
    /// "game", "dlc", "tool", "application"... (lower case).
    pub kind: String,
    /// Steam genre ids, see [`genre_name`].
    pub genres: Vec<u32>,
}

/// Steam's genre ids for games (store categories that aren't genres are left out).
pub fn genre_name(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "Action",
        2 => "Strategy",
        3 => "RPG",
        4 => "Casual",
        9 => "Racing",
        18 => "Sports",
        23 => "Indie",
        25 => "Adventure",
        28 => "Simulation",
        29 => "Massively Multiplayer",
        37 => "Free to Play",
        70 => "Early Access",
        _ => return None,
    })
}

#[derive(Debug)]
enum Node {
    Map(Vec<(String, Node)>),
    Str(String),
    Int(i64),
    Other,
}

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Map(m) => m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v),
            _ => None,
        }
    }

    fn text(&self) -> Option<String> {
        match self {
            Node::Str(s) => Some(s.clone()),
            Node::Int(i) => Some(i.to_string()),
            _ => None,
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    /// Version 29: keys are indices into this table.
    strings: Option<Vec<String>>,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
    }

    fn cstr(&mut self) -> Option<String> {
        let rest = self.data.get(self.pos..)?;
        let len = rest.iter().position(|&b| b == 0)?;
        let s = String::from_utf8_lossy(&rest[..len]).into_owned();
        self.pos += len + 1;
        Some(s)
    }

    fn wstr(&mut self) -> Option<String> {
        let mut units = Vec::new();
        loop {
            let b = self.take(2)?;
            let u = u16::from_le_bytes([b[0], b[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        Some(String::from_utf16_lossy(&units))
    }

    fn key(&mut self) -> Option<String> {
        match &self.strings {
            Some(_) => {
                let i = self.u32()? as usize;
                self.strings.as_ref()?.get(i).cloned()
            }
            None => self.cstr(),
        }
    }

    /// A map's entries up to its end marker.
    fn map(&mut self, depth: usize) -> Option<Node> {
        if depth > 32 {
            return None;
        }
        let mut entries = Vec::new();
        loop {
            let t = self.u8()?;
            if t == 8 || t == 11 {
                return Some(Node::Map(entries));
            }
            let key = self.key()?;
            let value = match t {
                0 => self.map(depth + 1)?,
                1 => Node::Str(self.cstr()?),
                2 => Node::Int(i64::from(self.u32()? as i32)),
                3 | 4 | 6 => {
                    self.take(4)?;
                    Node::Other
                }
                5 => Node::Str(self.wstr()?),
                7 => Node::Int(self.u64()? as i64),
                10 => Node::Int(self.u64()? as i64),
                _ => return None,
            };
            entries.push((key, value));
        }
    }
}

/// Every app in `appinfo.vdf`.
pub fn parse(data: &[u8]) -> Vec<AppInfo> {
    let mut r = Reader { data, pos: 0, strings: None };
    let (Some(magic), Some(_universe)) = (r.u32(), r.u32()) else { return Vec::new() };
    let version = match magic {
        0x0756_4427 => 27,
        0x0756_4428 => 28,
        0x0756_4429 => 29,
        _ => return Vec::new(),
    };
    if version == 29 {
        let Some(offset) = r.u64() else { return Vec::new() };
        let mut t = Reader { data, pos: offset as usize, strings: None };
        let Some(count) = t.u32() else { return Vec::new() };
        let mut strings = Vec::with_capacity(count.min(1 << 20) as usize);
        for _ in 0..count {
            match t.cstr() {
                Some(s) => strings.push(s),
                None => return Vec::new(),
            }
        }
        r.strings = Some(strings);
    }
    let mut apps = Vec::new();
    while let Some(appid) = r.u32() {
        if appid == 0 {
            break;
        }
        let Some(size) = r.u32() else { break };
        let next = r.pos + size as usize;
        // info state, last updated, PICS token, SHA-1, change number, (binary SHA-1)
        let header = 4 + 4 + 8 + 20 + 4 + if version >= 28 { 20 } else { 0 };
        if r.take(header).is_some()
            && let Some(root) = r.map(0)
            && let Some(common) = root.get("appinfo").and_then(|a| a.get("common"))
        {
            let genres = match common.get("genres") {
                Some(Node::Map(m)) => m.iter().filter_map(|(_, v)| v.text()?.parse().ok()).collect(),
                _ => Vec::new(),
            };
            apps.push(AppInfo {
                appid,
                name: common.get("name").and_then(Node::text).unwrap_or_default(),
                kind: common.get("type").and_then(Node::text).unwrap_or_default().to_lowercase(),
                genres,
            });
        }
        r.pos = next;
    }
    apps
}

/// `appinfo.vdf` from a Steam folder, by app id.
pub fn load(steam: &std::path::Path) -> HashMap<u32, AppInfo> {
    let Ok(data) = std::fs::read(steam.join("appcache").join("appinfo.vdf")) else { return HashMap::new() };
    parse(&data).into_iter().map(|a| (a.appid, a)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 29 file with one app.
    fn sample() -> Vec<u8> {
        let strings = ["appinfo", "common", "name", "type", "genres", "0", "1"];
        let mut kv = Vec::new();
        let key = |kv: &mut Vec<u8>, t: u8, k: &str| {
            kv.push(t);
            let i = strings.iter().position(|s| *s == k).unwrap() as u32;
            kv.extend(i.to_le_bytes());
        };
        key(&mut kv, 0, "appinfo");
        key(&mut kv, 0, "common");
        key(&mut kv, 1, "name");
        kv.extend(b"Red Dead Redemption 2\0");
        key(&mut kv, 1, "type");
        kv.extend(b"Game\0");
        key(&mut kv, 0, "genres");
        key(&mut kv, 1, "0");
        kv.extend(b"1\0");
        key(&mut kv, 2, "1");
        kv.extend(25u32.to_le_bytes());
        kv.extend([8, 8, 8, 8]);
        let mut entry = vec![0u8; 4 + 4 + 8 + 20 + 4 + 20];
        entry.extend(&kv);
        let mut out = Vec::new();
        out.extend(0x0756_4429u32.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        let table_at = out.len() + 8 + 4 + 4 + entry.len() + 4;
        out.extend((table_at as u64).to_le_bytes());
        out.extend(1_174_180u32.to_le_bytes());
        out.extend((entry.len() as u32).to_le_bytes());
        out.extend(&entry);
        out.extend(0u32.to_le_bytes());
        out.extend((strings.len() as u32).to_le_bytes());
        for s in strings {
            out.extend(s.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn reads_name_type_and_genres() {
        let apps = parse(&sample());
        assert_eq!(apps.len(), 1);
        let a = &apps[0];
        assert_eq!(a.appid, 1_174_180);
        assert_eq!(a.name, "Red Dead Redemption 2");
        assert_eq!(a.kind, "game");
        assert_eq!(a.genres, vec![1, 25]);
        assert_eq!(genre_name(25), Some("Adventure"));
    }

    #[test]
    fn garbage_is_empty() {
        assert!(parse(b"nope").is_empty());
        assert!(parse(&[]).is_empty());
    }
}
