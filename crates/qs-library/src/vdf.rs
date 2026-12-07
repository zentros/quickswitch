//! A small reader for Valve's text KeyValues format (`libraryfolders.vdf`, `appmanifest_*.acf`).
//!
//! ```text
//! "AppState" { "appid" "730" "name" "Counter-Strike 2" "UserConfig" { "language" "english" } }
//! ```

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Map(Map),
}

/// Keys are compared case-insensitively by Steam, so they are stored lower-cased.
pub type Map = BTreeMap<String, Value>;

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m.get(&key.to_ascii_lowercase()),
            Value::Str(_) => None,
        }
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Str(s) => Some(s),
            Value::Map(_) => None,
        }
    }

    pub fn map(&self) -> Option<&Map> {
        match self {
            Value::Map(m) => Some(m),
            Value::Str(_) => None,
        }
    }
}

enum Tok {
    Str(String),
    Open,
    Close,
}

/// Tokens with the byte range each covers in the text (for editing in place).
fn spans(text: &str) -> Vec<(Tok, usize, usize)> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' => out.push((Tok::Open, i, i + 1)),
            '}' => out.push((Tok::Close, i, i + 1)),
            '"' => {
                let mut s = String::new();
                let mut end = text.len();
                while let Some((j, c)) = chars.next() {
                    match c {
                        '"' => {
                            end = j + 1;
                            break;
                        }
                        '\\' => match chars.next() {
                            Some((_, 'n')) => s.push('\n'),
                            Some((_, 't')) => s.push('\t'),
                            Some((_, other)) => s.push(other),
                            None => break,
                        },
                        other => s.push(other),
                    }
                }
                out.push((Tok::Str(s), i, end));
            }
            '/' if chars.peek().is_some_and(|(_, c)| *c == '/') => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            // Unquoted token (rare in these files): read to whitespace or a brace.
            c => {
                let mut s = String::from(c);
                let mut end = i + c.len_utf8();
                while let Some(&(j, n)) = chars.peek() {
                    if n.is_whitespace() || n == '{' || n == '}' || n == '"' {
                        break;
                    }
                    s.push(n);
                    end = j + n.len_utf8();
                    chars.next();
                }
                out.push((Tok::Str(s), i, end));
            }
        }
    }
    out
}

fn tokens(text: &str) -> Vec<Tok> {
    spans(text).into_iter().map(|(t, _, _)| t).collect()
}

fn parse_map(toks: &mut std::iter::Peekable<std::vec::IntoIter<Tok>>) -> Map {
    let mut map = Map::new();
    loop {
        let key = match toks.next() {
            Some(Tok::Str(k)) => k.to_ascii_lowercase(),
            Some(Tok::Close) | None => return map,
            Some(Tok::Open) => continue, // malformed: skip
        };
        match toks.next() {
            Some(Tok::Str(v)) => {
                map.insert(key, Value::Str(v));
            }
            Some(Tok::Open) => {
                let inner = parse_map(toks);
                map.insert(key, Value::Map(inner));
            }
            Some(Tok::Close) | None => return map,
        }
    }
}

/// Parses a whole file into its top-level map (e.g. `{"appstate": {...}}`). Never fails: broken
/// input gives whatever could be read.
pub fn parse(text: &str) -> Value {
    let mut toks = tokens(text).into_iter().peekable();
    Value::Map(parse_map(&mut toks))
}

/// Where the block at `path` (keys, compared case-insensitively) is: the byte offsets of its
/// `{` and `}`.
fn find_block(text: &str, path: &[&str]) -> Option<(usize, usize)> {
    let toks = spans(text);
    let mut stack: Vec<(String, usize)> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            (Tok::Str(k), _, _) if matches!(toks.get(i + 1), Some((Tok::Open, _, _))) => {
                stack.push((k.to_ascii_lowercase(), toks[i + 1].1));
                i += 2;
                continue;
            }
            // A key and its value.
            (Tok::Str(_), _, _) => i += 1,
            (Tok::Close, at, _) => {
                let here =
                    stack.len() == path.len() && stack.iter().zip(path).all(|((k, _), p)| k.eq_ignore_ascii_case(p));
                if here {
                    return Some((stack.last()?.1, *at));
                }
                stack.pop();
            }
            (Tok::Open, _, _) => {}
        }
        i += 1;
    }
    None
}

/// The keys directly inside the block at `path`, as written (case kept).
pub fn keys_in(text: &str, path: &[&str]) -> Vec<String> {
    let Some((open, close)) = find_block(text, path) else { return Vec::new() };
    let toks = spans(&text[open + 1..close]);
    let (mut out, mut depth, mut i) = (Vec::new(), 0, 0);
    while i < toks.len() {
        match &toks[i] {
            (Tok::Open, ..) => depth += 1,
            (Tok::Close, ..) => depth -= 1,
            (Tok::Str(k), ..) if depth == 0 => {
                out.push(k.clone());
                // Skip its value (a block is skipped by the depth count).
                if matches!(toks.get(i + 1), Some((Tok::Str(_), ..))) {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Sets `key` inside the block at `path` to a block of `entries` (or removes it with `None`),
/// creating the blocks on the way if they are missing. Everything else in the text stays as it
/// was, byte for byte.
pub fn set_block(text: &str, path: &[&str], key: &str, entries: Option<&[(&str, &str)]>) -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut text = text.to_string();
    // Make each missing block of the path, inside the one above it.
    for depth in 1..=path.len() {
        if find_block(&text, &path[..depth]).is_some() {
            continue;
        }
        let tabs = "\t".repeat(depth - 1);
        let block = format!("{tabs}{}\n{tabs}{{\n{tabs}}}\n", quote(path[depth - 1]));
        match find_block(&text, &path[..depth - 1]).filter(|_| depth > 1) {
            Some((_, close)) => text.insert_str(close, &format!("\t{block}{tabs}")[1..]),
            None => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&block);
            }
        }
    }
    let Some((open, close)) = find_block(&text, path) else { return text };
    // Take out the key's current value.
    let inner = spans(&text[open + 1..close]);
    let (mut depth, mut i, mut cut) = (0, 0, None);
    while i < inner.len() {
        match &inner[i] {
            (Tok::Open, ..) => depth += 1,
            (Tok::Close, ..) => depth -= 1,
            (Tok::Str(k), start, _) if depth == 0 => {
                let value_end = match inner.get(i + 1) {
                    Some((Tok::Str(_), _, end)) => Some(*end),
                    Some((Tok::Open, ..)) => {
                        let mut d = 0;
                        inner[i + 1..].iter().find_map(|(t, _, end)| {
                            match t {
                                Tok::Open => d += 1,
                                Tok::Close => d -= 1,
                                Tok::Str(_) => {}
                            }
                            (d == 0).then_some(*end)
                        })
                    }
                    _ => None,
                };
                if k.eq_ignore_ascii_case(key) {
                    cut = value_end.map(|e| (open + 1 + start, open + 1 + e));
                    break;
                }
                if matches!(inner.get(i + 1), Some((Tok::Str(_), ..))) {
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let Some(entries) = entries else {
        if let Some((a, b)) = cut {
            // With the whitespace before it, back to the start of its line.
            let a = text[..a].trim_end_matches([' ', '\t']).len();
            text.replace_range(a..b, "");
        }
        return text;
    };
    // The new value goes where the old one was, or last in the block.
    let mut at = match cut {
        Some((a, b)) => {
            let a = text[..a].trim_end_matches([' ', '\t']).len();
            text.replace_range(a..b, "");
            a
        }
        None => text[..close].trim_end_matches([' ', '\t']).len(),
    };
    if text[..at].ends_with('\n') {
        at -= 1;
    }
    let tabs = "\t".repeat(path.len());
    let mut block = format!("\n{tabs}{}\n{tabs}{{\n", quote(key));
    for (k, v) in entries {
        block += &format!("{tabs}\t{}\t\t{}\n", quote(k), quote(v));
    }
    block += &format!("{tabs}}}");
    text.insert_str(at, &block);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_app_manifest() {
        let v = parse(
            r#""AppState"
{
	"appid"		"730"
	"name"		"Counter-Strike 2"
	"StateFlags"		"4"
	"installdir"		"Counter-Strike Global Offensive"
	"UserConfig"
	{
		"language"		"english"
	}
}"#,
        );
        let app = v.get("AppState").unwrap();
        assert_eq!(app.str("appid"), Some("730"));
        assert_eq!(app.str("NAME"), Some("Counter-Strike 2"));
        assert_eq!(app.get("userconfig").unwrap().str("language"), Some("english"));
    }

    #[test]
    fn reads_library_folders_with_escaped_paths() {
        let v = parse(
            r#""libraryfolders" { "0" { "path" "C:\\Program Files (x86)\\Steam" "apps" { "228980" "1" } }
               "1" { "path" "D:\\SteamLibrary" } }"#,
        );
        let lf = v.get("libraryfolders").unwrap();
        let paths: Vec<&str> = lf.map().unwrap().values().filter_map(|f| f.str("path")).collect();
        assert_eq!(paths, vec![r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]);
    }

    #[test]
    fn survives_garbage() {
        let v = parse("\"a\" { \"b\" ");
        assert!(v.get("a").is_some());
        assert_eq!(parse("").map().unwrap().len(), 0);
    }

    const CONFIG: &str = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"AutoUpdateWindowEnabled\"\t\t\"0\"\n\t\t\t\t\"CompatToolMapping\"\n\t\t\t\t{\n\t\t\t\t\t\"0\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_9\"\n\t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"priority\"\t\t\"75\"\n\t\t\t\t\t}\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"name\"\t\t\"proton_8\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t}\n\t\t}\n\t}\n}\n";
    const MAPPING: [&str; 5] = ["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"];

    fn tool(text: &str, app: &str) -> Option<String> {
        let v = parse(text);
        let m = ["installconfigstore", "software", "valve", "steam", "compattoolmapping", app]
            .iter()
            .try_fold(&v, |v, k| v.get(k))?;
        m.str("name").map(String::from)
    }

    #[test]
    fn sets_and_removes_a_compat_tool_keeping_the_rest() {
        let set = |t: &str, app: &str, name: Option<&str>| {
            let e = name.map(|n| [("name", n), ("config", ""), ("priority", "250")]);
            set_block(t, &MAPPING, app, e.as_ref().map(|e| &e[..]))
        };
        // Replace one, add one, remove one; the others don't move.
        let a = set(CONFIG, "730", Some("GE-Proton10-4"));
        assert_eq!(tool(&a, "730").as_deref(), Some("GE-Proton10-4"));
        assert_eq!(tool(&a, "0").as_deref(), Some("proton_9"));
        let b = set(&a, "1091500", Some("GE-Proton9-27"));
        assert_eq!(tool(&b, "1091500").as_deref(), Some("GE-Proton9-27"));
        assert_eq!(keys_in(&b, &MAPPING), ["0", "730", "1091500"]);
        let c = set(&b, "730", None);
        assert_eq!(tool(&c, "730"), None);
        assert_eq!(keys_in(&c, &MAPPING), ["0", "1091500"]);
        let back = set(&set(CONFIG, "730", None), "730", Some("proton_8"));
        assert_eq!(tool(&back, "730").as_deref(), Some("proton_8"));
        assert!(back.starts_with("\"InstallConfigStore\"\n{\n\t\"Software\""));
        assert_eq!(set(CONFIG, "nothing", None), CONFIG);
        // A file without the mapping gets one.
        let fresh = set("\"InstallConfigStore\"\n{\n}\n", "730", Some("GE-Proton10-4"));
        assert_eq!(tool(&fresh, "730").as_deref(), Some("GE-Proton10-4"));
        let empty = set("", "730", Some("X"));
        assert_eq!(tool(&empty, "730").as_deref(), Some("X"));
    }

    #[test]
    fn keys_keep_their_case() {
        let t = "\"compatibilitytools\"\n{\n  \"compat_tools\"\n  {\n    \"GE-Proton10-4\"\n    {\n      \"install_path\" \".\"\n    }\n  }\n}\n";
        assert_eq!(keys_in(t, &["compatibilitytools", "compat_tools"]), ["GE-Proton10-4"]);
    }
}
