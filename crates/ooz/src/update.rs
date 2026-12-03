//! A newer ooz: the notice and `ooz self update` (docs/DECISIONS.md "Telling about a newer ooz").
//!
//! Like `gh`: at most once a day the CLI asks GitHub for the newest release while a command runs, and when the command
//! has worked it prints one line on stderr if a newer one exists. Only for a person at a terminal: never with
//! `--json` or `-q`, when stderr is not a terminal (an agent, a script), in CI (`CI` set), or with
//! `OOZ_NO_UPDATE_NOTIFIER` set. The daemon never checks. `ooz version` always checks.
//!
//! `ooz self update`, like `rustup self update` and `uv self update`: for an ooz the installer put in place (its receipt
//! names this binary's folder), it runs the newest release's installer into the same folder; a build from source or
//! an ooz installed another way gets the command that updates it instead.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const REPO: &str = "jb41/ooz";
const DAY_S: u64 = 24 * 3600;

/// The check started for this run, if one was due.
static CHECK: OnceLock<Mutex<Option<tokio::task::JoinHandle<Option<String>>>>> = OnceLock::new();

/// `MAJOR.MINOR.PATCH` and the pre-release part (`0.8.0-rc.1`), compared as semver does: a release is newer than its
/// pre-releases.
pub fn newer(candidate: &str, current: &str) -> bool {
    fn parse(v: &str) -> Option<([u64; 3], Option<&str>)> {
        let v = v.strip_prefix('v').unwrap_or(v);
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (v, None),
        };
        let mut n = core.split('.').map(|x| x.parse::<u64>().ok());
        Some(([n.next()??, n.next()??, n.next()??], pre))
    }
    let (Some((a, ap)), Some((b, bp))) = (parse(candidate), parse(current)) else {
        return false;
    };
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (ap, bp) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => x > y,
            _ => false,
        },
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(fallback))
}

/// `$XDG_CACHE_HOME/ooz/update.json`, else `~/.cache/ooz/update.json`: when the last check ran and what it found.
fn state_file() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
        .join("ooz")
        .join("update.json")
}

/// The installer's receipt: `$XDG_CONFIG_HOME/ooz/ooz-receipt.json`, else `~/.config/ooz/ooz-receipt.json`.
fn receipt_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
        .join("ooz")
        .join("ooz-receipt.json")
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether a check is due: none yet, or the last one is a day old.
pub fn due(state: &Value, now: u64) -> bool {
    state["checked"]
        .as_u64()
        .is_none_or(|t| now.saturating_sub(t) >= DAY_S)
}

/// How this ooz was installed, which decides how it updates.
#[derive(Debug, PartialEq)]
pub enum Install {
    /// By ooz's installer (dist): its receipt names this binary's folder.
    Installer(PathBuf),
    /// Built from a clone (the binary sits in a cargo `target/` folder).
    Source,
    /// Anything else (copied by hand, a package manager).
    Other,
}

/// `exe` is this binary; `receipt` the installer's receipt, if there is one.
pub fn install_of(exe: &Path, receipt: Option<&Value>) -> Install {
    let prefix = receipt
        .and_then(|r| r["install_prefix"].as_str())
        .map(PathBuf::from);
    if let (Some(prefix), Some(dir)) = (prefix, exe.parent()) {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if canon(&prefix) == canon(dir) {
            return Install::Installer(dir.to_path_buf());
        }
    }
    let s = exe.to_string_lossy();
    if s.contains("/target/release/") || s.contains("/target/debug/") || s.contains("/target/dist/")
    {
        Install::Source
    } else {
        Install::Other
    }
}

fn this_install() -> (PathBuf, Install) {
    let exe = std::env::current_exe()
        .and_then(|e| e.canonicalize())
        .unwrap_or_default();
    let receipt = std::fs::read_to_string(receipt_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let how = install_of(&exe, receipt.as_ref());
    (exe, how)
}

/// The command that brings this ooz up to date.
pub fn update_command(how: &Install) -> &'static str {
    match how {
        Install::Installer(_) => "ooz self update",
        Install::Source => "git pull && cargo build --release, in your clone",
        Install::Other => "curl -fsSL https://ooz.sh/install | sh",
    }
}

/// The notice, as `gh` words its own.
pub fn notice(current: &str, latest: &str, how: &Install) -> String {
    format!(
        "A new release of ooz is available: {current} → {latest}\nTo update: {}\nhttps://github.com/{REPO}/releases/tag/v{latest}",
        update_command(how)
    )
}

async fn latest(timeout: Duration) -> Result<String> {
    let http = reqwest::Client::builder()
        .user_agent(concat!("ooz/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .build()?;
    crate::newest_release(&http, &format!("github:{REPO}")).await
}

fn save(latest: Option<&str>) {
    let f = state_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(
        &f,
        json!({"checked": now_s(), "latest": latest}).to_string(),
    );
}

/// Whether this run may print the notice: a person at a terminal, not turned off.
pub fn wanted(json: bool, quiet: bool) -> bool {
    use std::io::IsTerminal;
    let set = |v: &str| std::env::var_os(v).is_some_and(|x| !x.is_empty());
    !json
        && !quiet
        && std::io::stderr().is_terminal()
        && !set("OOZ_NO_UPDATE_NOTIFIER")
        && !set("CI")
        && !set("OOZ_UP_CHILD")
}

/// Start this run's check when one is due. A failed check counts too, so an offline computer tries once a day.
pub fn start() {
    let state = std::fs::read_to_string(state_file())
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    if !due(&state, now_s()) {
        return;
    }
    let h = tokio::spawn(async {
        let found = latest(Duration::from_secs(2)).await.ok();
        save(found.as_deref());
        found
    });
    let _ = CHECK.set(Mutex::new(Some(h)));
}

/// After a command that worked: the notice, when this run's check found a newer release.
pub async fn finish() {
    let Some(h) = CHECK
        .get()
        .and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).take())
    else {
        return;
    };
    let Ok(Ok(Some(latest))) = tokio::time::timeout(Duration::from_secs(3), h).await else {
        return;
    };
    let current = env!("CARGO_PKG_VERSION");
    if newer(&latest, current) {
        let (_, how) = this_install();
        eprintln!(
            "\n{}",
            crate::color::yellow(&notice(current, &latest, &how))
        );
    }
}

/// For `ooz version`: the newest release, or why it is unknown.
pub async fn newest_for_version() -> Value {
    let current = env!("CARGO_PKG_VERSION");
    match latest(Duration::from_secs(3)).await {
        Ok(l) => {
            save(Some(&l));
            let (_, how) = this_install();
            json!({"version": l, "newer": newer(&l, current), "update": update_command(&how)})
        }
        Err(e) => json!({"error": format!("{e:#}")}),
    }
}

/// `ooz self update`.
pub async fn self_update() -> Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let (exe, how) = this_install();
    let dir = match &how {
        Install::Installer(dir) => dir.clone(),
        Install::Source => fail!(
            Conflict,
            "this ooz is built from source ({}): update the clone instead, `git pull && cargo build --release`",
            exe.display()
        ),
        Install::Other => fail!(
            Conflict,
            "this ooz ({}) was not put there by ooz's installer (no receipt names its folder): install the newest \
             with `curl -fsSL https://ooz.sh/install | sh`, or update it the way you installed it",
            exe.display()
        ),
    };
    let latest = latest(Duration::from_secs(20))
        .await
        .map_err(|e| failure!(Failed, "cannot ask GitHub for the newest release: {e:#}"))?;
    save(Some(&latest));
    if !newer(&latest, current) {
        println!("ooz {current} is the newest release");
        return Ok(());
    }
    println!("updating ooz {current} → {latest} in {}", dir.display());
    let url = format!("https://github.com/{REPO}/releases/download/v{latest}/ooz-installer.sh");
    let http = reqwest::Client::builder()
        .user_agent(concat!("ooz/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;
    let script = http
        .get(&url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| failure!(Failed, "{url}: {e}"))?
        .bytes()
        .await?;
    let tmp =
        std::env::temp_dir().join(format!("ooz-installer-{latest}-{}.sh", std::process::id()));
    std::fs::write(&tmp, &script)?;
    // A running binary cannot be overwritten on Linux ("text file busy"): it moves aside, and comes back if the
    // installer fails.
    let aside = dir.join(".ooz.old");
    std::fs::rename(&exe, &aside)
        .with_context(|| format!("cannot move {} aside", exe.display()))?;
    let status = std::process::Command::new("sh")
        .arg(&tmp)
        .env("OOZ_INSTALL_DIR", &dir)
        .env("OOZ_NO_MODIFY_PATH", "1")
        .status();
    let _ = std::fs::remove_file(&tmp);
    match status {
        Ok(s) if s.success() && exe.is_file() => {
            let _ = std::fs::remove_file(&aside);
        }
        other => {
            let _ = std::fs::rename(&aside, &exe);
            fail!(
                Failed,
                "the installer of ooz {latest} failed ({}); this ooz {current} stays",
                match other {
                    Ok(s) => s.to_string(),
                    Err(e) => e.to_string(),
                }
            );
        }
    }
    println!(
        "ooz {latest} is installed. A daemon started before keeps its build until `ooz down && ooz up -d` in its \
         project (`ooz version` shows both)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.9.0", "0.8.0"));
        assert!(newer("v0.8.1", "0.8.0"));
        assert!(newer("1.0.0", "0.10.3"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(
            newer("0.8.0", "0.8.0-rc.1"),
            "a release is newer than its pre-release"
        );
        assert!(newer("0.8.0-rc.2", "0.8.0-rc.1"));
        assert!(!newer("0.8.0", "0.8.0"));
        assert!(!newer("0.8.0-rc.1", "0.8.0"));
        assert!(!newer("0.7.9", "0.8.0"));
        assert!(!newer("garbage", "0.8.0"));
    }

    #[test]
    fn once_a_day() {
        assert!(due(&Value::Null, 1000));
        assert!(due(&json!({"checked": 0}), DAY_S));
        assert!(!due(&json!({"checked": 1000}), 1000 + DAY_S - 1));
        assert!(due(&json!({"checked": 1000, "latest": null}), 1000 + DAY_S));
    }

    #[test]
    fn how_it_was_installed() {
        let dir = std::env::temp_dir().join(format!("ooz-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("ooz");
        let receipt =
            json!({"install_prefix": dir.to_string_lossy(), "source": {"app_name": "ooz"}});
        assert_eq!(
            install_of(&exe, Some(&receipt)),
            Install::Installer(dir.clone())
        );
        let other = json!({"install_prefix": "/somewhere/else"});
        assert_eq!(install_of(&exe, Some(&other)), Install::Other);
        assert_eq!(
            install_of(Path::new("/home/a/ooz/target/release/ooz"), None),
            Install::Source
        );
        assert_eq!(
            install_of(Path::new("/opt/homebrew/bin/ooz"), None),
            Install::Other
        );
        assert!(
            notice("0.8.0", "0.9.0", &Install::Installer(dir.clone()))
                .contains("To update: ooz self update")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
