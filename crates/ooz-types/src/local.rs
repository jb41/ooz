//! Things every local ooz binary needs: the project store location, key files and `.env` values.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Read `KEY=VALUE` lines from a `.env` file. Values are returned, never printed; the process environment is not
/// touched (child processes get them explicitly). Missing file: empty map.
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
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(v);
        if !v.is_empty() {
            out.insert(k.trim().to_string(), v.to_string());
        }
    }
    out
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
}
