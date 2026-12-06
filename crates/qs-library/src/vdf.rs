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

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => out.push(Tok::Open),
            '}' => out.push(Tok::Close),
            '"' => {
                let mut s = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => break,
                        },
                        other => s.push(other),
                    }
                }
                out.push(Tok::Str(s));
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {}
            // Unquoted token (rare in these files): read to whitespace or a brace.
            c => {
                let mut s = String::from(c);
                while let Some(&n) = chars.peek() {
                    if n.is_whitespace() || n == '{' || n == '}' || n == '"' {
                        break;
                    }
                    s.push(n);
                    chars.next();
                }
                out.push(Tok::Str(s));
            }
        }
    }
    out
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
}
