//! `ooz-bridge exited CODE`, which the daemon runs after the harness's command: it posts the exit code with the
//! session's token, gives up after a few seconds when the daemon does not answer (the machine waits for it), and is
//! not among the commands an agent is told about.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const BRIDGE: &str = env!("CARGO_BIN_EXE_ooz-bridge");

fn run(args: &[&str], url: Option<&str>) -> Output {
    let mut c = Command::new(BRIDGE);
    c.args(args)
        .env_remove("OOZ_URL")
        .env_remove("OOZ_SESSION_TOKEN");
    if let Some(u) = url {
        c.env("OOZ_URL", u).env("OOZ_SESSION_TOKEN", "tok-1");
    }
    c.output().expect("run ooz-bridge")
}

/// Inside a machine the session file wins over the variables these tests set.
fn in_a_machine() -> bool {
    std::path::Path::new("/run/ooz/session.json").exists()
}

#[test]
fn exited_posts_the_exit_code_with_the_session_token() {
    if in_a_machine() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let (mut auth, mut len) = (String::new(), 0usize);
        loop {
            let mut h = String::new();
            r.read_line(&mut h).unwrap();
            let Some((k, v)) = h.trim_end().split_once(':') else {
                break;
            };
            match k.to_ascii_lowercase().as_str() {
                "authorization" => auth = v.trim().to_string(),
                "content-length" => len = v.trim().parse().unwrap(),
                _ => {}
            }
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        let _ = s.write_all(
            b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
        );
        tx.send((line, auth, String::from_utf8_lossy(&body).into_owned()))
            .unwrap();
    });
    let o = run(&["exited", "7"], Some(&url));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(
        o.stdout.is_empty() && o.stderr.is_empty(),
        "a report prints nothing"
    );
    let (line, auth, body) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(line.starts_with("POST /v1/bridge/exited "), "{line}");
    assert_eq!(auth, "Bearer tok-1");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"exit_code": 7})
    );
}

#[test]
fn exited_gives_up_on_a_daemon_that_does_not_answer() {
    if in_a_machine() {
        return;
    }
    // Accepts the connection and says nothing, like a daemon behind a tunnel that is gone.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let t0 = Instant::now();
    let o = run(&["exited", "0"], Some(&url));
    let took = t0.elapsed();
    assert_eq!(
        o.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        (Duration::from_secs(4)..Duration::from_secs(9)).contains(&took),
        "gave up after {took:?}"
    );
    drop(silent);
    // Nothing listens: the same error, at once.
    let t0 = Instant::now();
    let o = run(&["exited", "0"], Some(&url));
    assert_eq!(o.status.code(), Some(5));
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
}

#[test]
fn exited_is_the_daemons_command() {
    if in_a_machine() {
        return;
    }
    // The daemon's check that this bridge knows the command: no session needed, nothing sent.
    let o = run(&["exited", "0", "--dry-run"], None);
    assert!(
        o.status.success() && o.stdout.is_empty() && o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    // Without a session: the usual error, and a usage error before that.
    assert_eq!(run(&["exited", "0"], None).status.code(), Some(4));
    for bad in [&["exited"][..], &["exited", "x"], &["exited", "1", "2"]] {
        let o = run(bad, None);
        assert!(
            o.status.code() == Some(2)
                && String::from_utf8_lossy(&o.stderr).contains("usage: ooz-bridge exited CODE"),
            "{bad:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    // Agents are not told about it: not in the help, not in the skill, no help page of its own.
    for args in [&["--help"][..], &["--skill"]] {
        let text = String::from_utf8_lossy(&run(args, None).stdout).into_owned();
        assert!(
            !text.is_empty() && !text.contains("exited"),
            "{args:?} names it"
        );
    }
    assert_eq!(run(&["help", "exited"], None).status.code(), Some(2));
}
