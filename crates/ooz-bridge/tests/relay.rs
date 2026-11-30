//! `ooz-bridge relay` against a fake proxy: the token comes from the session file at every request, a request is sent
//! again when the proxy is briefly unreachable or the token changed under it (a wake, also when the file is rewritten
//! only after the refusal), and answers pass through.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BRIDGE: &str = env!("CARGO_BIN_EXE_ooz-bridge");

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// What the fake proxy saw: (path, authorization, body).
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

/// A fake proxy on `listener`: answers 401 to `bad_token` (after rewriting the session file to `fresh_token`, as a
/// daemon does at a wake) and to tokens that start with `dead-` (leaving the file as it is), else a streamed answer in
/// two parts.
fn fake_proxy(
    listener: TcpListener,
    seen: Seen,
    file: String,
    bad_token: &'static str,
    fresh_token: &'static str,
) {
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            let (mut auth, mut len) = (String::new(), 0usize);
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                let (k, v) = h.split_once(':').unwrap();
                match k.to_ascii_lowercase().as_str() {
                    "authorization" => auth = v.trim().to_string(),
                    "content-length" => len = v.trim().parse().unwrap(),
                    _ => {}
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            seen.lock()
                .unwrap()
                .push((path, auth.clone(), String::from_utf8_lossy(&body).into()));
            if auth == format!("Bearer {bad_token}") {
                let new = std::fs::read_to_string(&file)
                    .unwrap()
                    .replace(bad_token, fresh_token);
                std::fs::write(&file, new).unwrap();
                let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
                continue;
            }
            if auth.starts_with("Bearer dead-") {
                let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
                continue;
            }
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: one\n\n");
            let _ = s.flush();
            std::thread::sleep(Duration::from_millis(100));
            let _ = s.write_all(b"data: two\n\n");
        }
    });
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn post(relay: u16, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", relay)).unwrap();
    write!(
        s,
        "POST /v1/chat/completions HTTP/1.1\r\nhost: x\r\nauthorization: Bearer stale\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let code = out
        .split_whitespace()
        .nth(1)
        .unwrap_or("0")
        .parse()
        .unwrap_or(0);
    (code, out.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}

#[test]
fn relay_forwards_with_the_current_token_and_retries() {
    let dir = std::env::temp_dir().join(format!("ooz-relay-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("session.json");
    let file_s = file.to_string_lossy().to_string();
    let up = free_port();
    std::fs::write(
        &file,
        format!(r#"{{"proxy_url": "http://127.0.0.1:{up}/v1", "session_token": "tok-1"}}"#),
    )
    .unwrap();
    let seen: Seen = Arc::default();
    fake_proxy(
        TcpListener::bind(("127.0.0.1", up)).unwrap(),
        seen.clone(),
        file_s.clone(),
        "tok-old",
        "tok-new",
    );

    let relay = free_port();
    let _r = Kill(
        Command::new(BRIDGE)
            .args([
                "relay",
                "--port",
                &relay.to_string(),
                "--session-file",
                &file_s,
            ])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let ok = Command::new(BRIDGE)
        .args(["relay", "--wait", "--port", &relay.to_string()])
        .status()
        .unwrap();
    assert!(ok.success(), "relay --wait returns once the relay listens");

    // The request reaches the proxy with the session's token (not the one the harness sent), the answer streams back.
    let (code, body) = post(relay, r#"{"model": "m"}"#);
    assert_eq!((code, body.as_str()), (200, "data: one\n\ndata: two\n\n"));
    assert_eq!(
        seen.lock().unwrap().last().cloned().unwrap(),
        (
            "/v1/chat/completions".into(),
            "Bearer tok-1".into(),
            r#"{"model": "m"}"#.into()
        )
    );

    // A wake rewrites the file: the next request carries the new token.
    std::fs::write(
        &file,
        format!(r#"{{"proxy_url": "http://127.0.0.1:{up}/v1", "session_token": "tok-old"}}"#),
    )
    .unwrap();
    let (code, _) = post(relay, "{}");
    let tokens: Vec<String> = seen.lock().unwrap().iter().map(|s| s.1.clone()).collect();
    assert_eq!(
        code, 200,
        "after the 401 the relay read the newer token and sent the request again"
    );
    assert_eq!(
        &tokens[tokens.len() - 2..],
        ["Bearer tok-old", "Bearer tok-new"]
    );

    // The woken harness calls before the daemon has rewritten the file: the 401 waits for the new token.
    std::fs::write(
        &file,
        format!(r#"{{"proxy_url": "http://127.0.0.1:{up}/v1", "session_token": "dead-1"}}"#),
    )
    .unwrap();
    let f = file.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        std::fs::write(
            &f,
            format!(r#"{{"proxy_url": "http://127.0.0.1:{up}/v1", "session_token": "tok-3"}}"#),
        )
        .unwrap();
    });
    let (code, _) = post(relay, "{}");
    let tokens: Vec<String> = seen.lock().unwrap().iter().map(|s| s.1.clone()).collect();
    assert_eq!(code, 200, "the 401 waited for the file and was sent again");
    assert_eq!(
        &tokens[tokens.len() - 2..],
        ["Bearer dead-1", "Bearer tok-3"]
    );

    // The proxy unreachable for a moment (as right after a wake): the relay sends the request again.
    let later = free_port();
    std::fs::write(
        &file,
        format!(r#"{{"proxy_url": "http://127.0.0.1:{later}/v1", "session_token": "tok-2"}}"#),
    )
    .unwrap();
    let (seen2, file2) = (seen.clone(), file_s.clone());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        fake_proxy(
            TcpListener::bind(("127.0.0.1", later)).unwrap(),
            seen2,
            file2,
            "none",
            "none",
        );
    });
    let (code, body) = post(relay, "{}");
    assert_eq!((code, body.as_str()), (200, "data: one\n\ndata: two\n\n"));
    assert_eq!(seen.lock().unwrap().last().unwrap().1, "Bearer tok-2");

    // Never reachable: a 502 that says why, in the shape OpenAI clients read.
    let dead = free_port();
    std::fs::write(
        &file,
        format!(r#"{{"proxy_url": "http://127.0.0.1:{dead}/v1", "session_token": "t"}}"#),
    )
    .unwrap();
    let (code, body) = post(relay, "{}");
    assert!(
        code == 502 && body.contains("proxy_unreachable"),
        "{code} {body}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
