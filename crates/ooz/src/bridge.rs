//! Where the daemon takes `ooz-bridge` for machines from (`ooz help backends`, "ooz-bridge in every machine"):
//! `OOZ_BRIDGE_DIR` (`none`: machines get none), a source build's own `target/bridge`, else the bridges of this
//! version's release on GitHub, downloaded once by `ooz up` into a cache folder named after the version, each checked
//! against the release's SHA-256.

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The machines' CPUs, as the plugins name them in `caps.arch`.
pub const ARCHS: [&str; 2] = ["x86_64", "aarch64"];

/// Where releases are downloaded from: `<RELEASES>/v<version>/<asset>`.
const RELEASES: &str = "https://github.com/jb41/ooz/releases/download";

/// A bridge's file name in a release; `<asset>.sha256` next to it holds its hash.
pub fn asset(arch: &str) -> String {
    format!("ooz-bridge-{arch}-unknown-linux-musl")
}

/// `$XDG_CACHE_HOME/ooz/bridge/<version>`, else `~/.cache/ooz/bridge/<version>` (also on macOS, like uv).
pub fn cache_dir(version: &str) -> PathBuf {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache")
        });
    root.join("ooz").join("bridge").join(version)
}

fn has(dir: &Path, arch: &str) -> bool {
    dir.join(arch).join("ooz-bridge").is_file()
}

/// The folder the daemon uploads bridges from (None: none, `OOZ_BRIDGE_DIR=none`), downloading this version's into
/// the cache when it is not there yet.
pub async fn ensure() -> Result<Option<PathBuf>> {
    match std::env::var("OOZ_BRIDGE_DIR") {
        Ok(v) if v == "none" => return Ok(None),
        Ok(v) if !v.is_empty() => return Ok(Some(PathBuf::from(v))),
        _ => {}
    }
    // A source build uses the bridges built from the same source (scripts/build-bridge.sh), even only one CPU's.
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/bridge");
    if ARCHS.iter().any(|a| has(&built, a)) {
        return Ok(Some(built));
    }
    let version = env!("CARGO_PKG_VERSION");
    let dir = cache_dir(version);
    if ARCHS.iter().all(|a| has(&dir, a)) {
        return Ok(Some(dir));
    }
    let base = format!("{RELEASES}/v{version}");
    eprintln!(
        "downloading ooz-bridge {version} for machines ({}) into {} (once per version)",
        ARCHS.join(", "),
        dir.display()
    );
    let http = reqwest::Client::builder()
        .user_agent(concat!("ooz/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    if let Err(e) = fetch(&http, &base, &dir).await {
        fail!(
            Failed,
            "cannot download ooz-bridge {version} from {base}: {e:#}\nput <arch>/ooz-bridge for {} into {}, or point \
             OOZ_BRIDGE_DIR at a folder that has them\n→ ooz help backends",
            ARCHS.join(" and "),
            dir.display()
        );
    }
    Ok(Some(dir))
}

/// Download each CPU's bridge and its `.sha256` from `base`, check the hash, and write it (executable) into
/// `dir/<arch>/ooz-bridge`; a file appears only once it is complete and checked.
pub async fn fetch(http: &reqwest::Client, base: &str, dir: &Path) -> Result<()> {
    for arch in ARCHS {
        let name = asset(arch);
        let get = |url: String| async move {
            http.get(&url)
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| failure!(Failed, "{url}: {e}"))
        };
        let bin = get(format!("{base}/{name}")).await?.bytes().await?;
        let sums = get(format!("{base}/{name}.sha256")).await?.text().await?;
        let want = sums
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let have = hex::encode(Sha256::digest(&bin));
        if want != have {
            bail!("{name}: its SHA-256 is {have}, the release says {want:?}");
        }
        let d = dir.join(arch);
        std::fs::create_dir_all(&d)?;
        let part = d.join("ooz-bridge.part");
        std::fs::write(&part, &bin)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&part, d.join("ooz-bridge"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A tiny HTTP server: GET path → body (404 for the rest). Returns its base URL.
    async fn serve(files: HashMap<String, Vec<u8>>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                let files = files.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, body) = match files.get(&path) {
                        Some(b) => ("200 OK", b.clone()),
                        None => ("404 Not Found", b"no".to_vec()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(head.as_bytes()).await;
                    let _ = s.write_all(&body).await;
                });
            }
        });
        format!("http://{addr}/v9.9.9")
    }

    fn release(tamper: bool) -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::new();
        for arch in ARCHS {
            let bin = format!("bridge for {arch}").into_bytes();
            let sum = if tamper {
                "0".repeat(64)
            } else {
                hex::encode(Sha256::digest(&bin))
            };
            files.insert(
                format!("/v9.9.9/{}.sha256", asset(arch)),
                format!("{sum}  {}\n", asset(arch)).into_bytes(),
            );
            files.insert(format!("/v9.9.9/{}", asset(arch)), bin);
        }
        files
    }

    #[tokio::test]
    async fn fetch_checks_and_installs_both_bridges() {
        let http = reqwest::Client::new();
        let dir = std::env::temp_dir().join(format!("ooz-bridge-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        fetch(&http, &serve(release(false)).await, &dir)
            .await
            .unwrap();
        for arch in ARCHS {
            let f = dir.join(arch).join("ooz-bridge");
            assert_eq!(
                std::fs::read_to_string(&f).unwrap(),
                format!("bridge for {arch}")
            );
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        let bad = dir.join("bad");
        let e = fetch(&http, &serve(release(true)).await, &bad)
            .await
            .unwrap_err();
        assert!(format!("{e:#}").contains("the release says"), "{e:#}");
        assert!(
            !has(&bad, "x86_64"),
            "a bridge that fails its check is not kept"
        );
        let e = fetch(&http, &serve(HashMap::new()).await, &bad)
            .await
            .unwrap_err();
        assert!(format!("{e:#}").contains("404"), "{e:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
