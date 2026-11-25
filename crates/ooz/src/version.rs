//! What `ooz --version` and `ooz version` say: the release, the commit it was built from and when it was built
//! (scripts/build_version.rs), so a person can tell which build a terminal or a running daemon uses.

use serde_json::{Value, json};

/// `0.2.0 (d94867b9a 2026-11-25 10:37 +0100, built 2026-11-25 10:52 +0100)`; `+dirty` after the hash when the
/// build had uncommitted changes.
pub const LINE: &str = env!("OOZ_VERSION");

/// This binary's build, as `ooz version --json` and the daemon's `/v1/health` report it.
pub fn build() -> Value {
    json!({
        "line": LINE,
        "version": env!("CARGO_PKG_VERSION"),
        "commit": env!("OOZ_GIT_COMMIT"),
        "dirty": !env!("OOZ_GIT_DIRTY").is_empty(),
        "commit_time": env!("OOZ_GIT_TIME"),
        "built": env!("OOZ_BUILD_TIME"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })
}

/// The local time now, in the same form as the build times: `2026-11-25 10:52 +0100`.
pub fn local_now() -> String {
    // SAFETY: plain libc calls on a zeroed tm and a stack buffer whose length strftime is told.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let mut buf = [0u8; 64];
        let n = libc::strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            c"%Y-%m-%d %H:%M %z".as_ptr(),
            &tm,
        );
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// The daemon's build as `ooz up` hands it over: this binary's, plus its pid and start time.
pub fn daemon_build() -> Value {
    let mut b = build();
    b["pid"] = json!(std::process::id());
    b["started"] = json!(local_now());
    b
}

/// One line about a daemon's build compared with this CLI's, for `ooz version` and `ooz status`.
pub fn daemon_line(health: &Value) -> (String, bool) {
    let b = &health["build"];
    match b["line"].as_str() {
        None => (
            "a build from before 0.2.0 (it does not report one); restart it to run this ooz: ooz down && ooz up -d"
                .to_string(),
            false,
        ),
        Some(line) => {
            let since = format!(
                "pid {}, up since {}",
                b["pid"].as_u64().unwrap_or(0),
                b["started"].as_str().unwrap_or("?")
            );
            if line == LINE {
                (format!("{line}  {since}"), true)
            } else {
                (
                    format!(
                        "{line}  {since}\n         another build than this ooz; restart it on this one: ooz down && ooz up -d \
(sessions running: ooz down --force, then ooz up -d re-attaches them)"
                    ),
                    false,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_line_compares_builds() {
        let (old, same) = daemon_line(&json!({"ok": true}));
        assert!(!same && old.contains("from before 0.2.0"), "{old}");
        let (other, same) = daemon_line(
            &json!({"build": {"line": "0.1.9 (abc 2026-11-01)", "pid": 7, "started": "x"}}),
        );
        assert!(
            !same && other.contains("another build") && other.contains("pid 7"),
            "{other}"
        );
        let (me, same) = daemon_line(&json!({"build": {"line": LINE, "pid": 7, "started": "x"}}));
        assert!(same && me.starts_with(LINE), "{me}");
        assert_eq!(local_now().len(), "2026-11-25 10:52 +0100".len());
    }
}
