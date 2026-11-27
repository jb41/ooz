//! Things every local ooz binary needs: the project store location, key files and `.env` values.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Read `KEY=VALUE` lines from a `.env` file, like Docker Compose: `#` comment lines, an optional `export `, quotes
/// around a value removed, and in an unquoted value ` #` starts a comment (`KEY=abc  # note` is `abc`). Values are
/// returned, never printed; the process environment is not touched (child processes get them explicitly). Missing
/// file: empty map.
pub fn read_dotenv(path: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = dotenv_value(v);
        if !v.is_empty() {
            out.insert(k.trim().to_string(), v.to_string());
        }
    }
    out
}

/// A `.env` value as Docker Compose reads it: the text between quotes (a comment may follow the closing quote), else
/// the text up to a `#` at its start or after a space.
fn dotenv_value(v: &str) -> &str {
    let v = v.trim();
    for q in ['"', '\''] {
        if let Some(rest) = v.strip_prefix(q)
            && let Some(end) = rest.find(q)
        {
            let after = rest[end + 1..].trim_start();
            if after.is_empty() || after.starts_with('#') {
                return &rest[..end];
            }
        }
    }
    let cut = v
        .char_indices()
        .find(|&(i, c)| c == '#' && (i == 0 || v[..i].ends_with(char::is_whitespace)))
        .map_or(v.len(), |(i, _)| i);
    v[..cut].trim_end()
}

/// A variable from the process environment, else from the `.env` map.
pub fn var(dotenv: &HashMap<String, String>, name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| dotenv.get(name).cloned())
}

/// The project store: `$OOZ_STORE`, else the nearest `.ooz` directory walking up from the current directory.
pub fn find_store() -> Option<PathBuf> {
    if let Ok(s) = std::env::var("OOZ_STORE") {
        return Some(PathBuf::from(s));
    }
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let cand = dir.join(".ooz");
        if cand.is_dir() {
            return Some(cand);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Path of a key file inside the store (`keys/<name>.key`).
pub fn key_path(store: &Path, name: &str) -> PathBuf {
    store.join("keys").join(format!("{name}.key"))
}

/// Contents of a key file, trimmed.
pub fn read_key(store: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(key_path(store, name))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// oozd writes its address here on start, so the CLI and the proxy find it without flags.
pub fn read_addr(store: &Path) -> Option<String> {
    std::fs::read_to_string(store.join("oozd.addr"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_parsing() {
        let dir = std::env::temp_dir().join(format!("ooz-dotenv-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".env");
        std::fs::write(
            &p,
            "# c\nA=1\nexport B=\"two words\"\nC='x'\nEMPTY=\n\nbroken line\n",
        )
        .unwrap();
        let m = read_dotenv(&p);
        assert_eq!(m.get("A").map(String::as_str), Some("1"));
        assert_eq!(m.get("B").map(String::as_str), Some("two words"));
        assert_eq!(m.get("C").map(String::as_str), Some("x"));
        assert!(!m.contains_key("EMPTY"));
        assert_eq!(m.len(), 3);
    }

    /// Comments after a value, like Docker Compose's `.env`.
    #[test]
    fn dotenv_inline_comments() {
        let dir = std::env::temp_dir().join(format!("ooz-dotenv-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".env");
        std::fs::write(
            &p,
            "A=abc   # note\nB=   # only a comment\nC=\"q # kept\"  # note\nD='x' # it's\nE=a#b\nF=\"open\n",
        )
        .unwrap();
        let m = read_dotenv(&p);
        assert_eq!(m.get("A").map(String::as_str), Some("abc"));
        assert!(!m.contains_key("B"), "{m:?}");
        assert_eq!(m.get("C").map(String::as_str), Some("q # kept"));
        assert_eq!(m.get("D").map(String::as_str), Some("x"));
        assert_eq!(m.get("E").map(String::as_str), Some("a#b"));
        assert_eq!(m.get("F").map(String::as_str), Some("\"open"));
    }

    /// The template `.env.example`: each key line, uncommented and given a value, reads as that value alone.
    #[test]
    fn dotenv_example_lines_read_clean() {
        let filled: String = include_str!("../../../.env.example")
            .lines()
            .filter_map(|l| {
                let l = l.strip_prefix("# ").unwrap_or(l);
                let (k, rest) = l.split_once('=')?;
                let key = !k.is_empty()
                    && k.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                key.then(|| format!("{k}=sk-{k}{rest}\n"))
            })
            .collect();
        let dir = std::env::temp_dir().join(format!("ooz-dotenv-{}", crate::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".env");
        std::fs::write(&p, &filled).unwrap();
        let m = read_dotenv(&p);
        assert!(m.len() >= 5, "{filled}");
        for (k, v) in &m {
            assert_eq!(v, &format!("sk-{k}"), "{filled}");
        }
    }
}
