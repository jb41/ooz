//! ooz-bridge's errors carry the kinds and exit codes of `ooz help errors`.

use std::process::Command;

const BRIDGE: &str = env!("CARGO_BIN_EXE_ooz-bridge");

#[test]
fn no_session_is_not_configured() {
    let run = |args: &[&str]| {
        Command::new(BRIDGE)
            .args(args)
            .env_remove("OOZ_URL")
            .env_remove("OOZ_SESSION_TOKEN")
            .output()
            .expect("run ooz-bridge")
    };
    if std::path::Path::new("/run/ooz/session.json").exists() {
        return; // inside a machine: there is a session
    }
    let o = run(&["whoami", "--json"]);
    let e: serde_json::Value = serde_json::from_slice(&o.stderr).expect("JSON error on stderr");
    assert_eq!(o.status.code(), Some(4), "{e}");
    assert_eq!(e["error"]["kind"], "not_configured");
    let o = run(&["whoami"]);
    assert!(
        o.status.code() == Some(4)
            && String::from_utf8_lossy(&o.stderr).starts_with("ooz-bridge: no ooz session here")
    );
    assert!(run(&["--help"]).status.success());
    assert!(run(&["help", "post"]).status.success() && run(&["read", "--help"]).status.success());
    assert!(String::from_utf8_lossy(&run(&["--skill"]).stdout).contains("What is worth posting"));
    // Usage errors come before the session check, with the help to read.
    let o = run(&["read", "--json"]);
    let e: serde_json::Value = serde_json::from_slice(&o.stderr).expect("JSON error on stderr");
    assert_eq!(
        (
            o.status.code(),
            e["error"]["kind"].as_str(),
            e["error"]["hint"].as_str()
        ),
        (Some(2), Some("usage"), Some("ooz-bridge help read"))
    );
    let o = run(&["pots", "#x", "hi"]);
    assert!(
        o.status.code() == Some(2)
            && String::from_utf8_lossy(&o.stderr).contains("did you mean `post`?")
    );
    assert_eq!(run(&["inbox", "--bogus"]).status.code(), Some(2));
}
