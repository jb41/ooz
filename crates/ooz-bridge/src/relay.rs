//! `ooz-bridge relay`: the harness's model address, on localhost inside the machine (docs/DECISIONS.md, "in-machine relay").
//!
//! The daemon starts it before the harness and points `OPENAI_BASE_URL` at it. Each request is forwarded to the ooz
//! proxy with the current session's token, read from `/run/ooz/session.json` at every request: after a wake from a
//! memory snapshot the process in the machine still holds the old session's token, and the daemon rewrites that file
//! with the new one. A freeze drops every open connection to the outside, so a request whose connection to the proxy
//! fails before any answer is sent again (up to three more times); the harness's own connection is on localhost and
//! survives a freeze. A 401 waits up to 10 s for the file to name a new token and is sent again with it: a woken harness
//! runs before the daemon has rewritten the file. Answers pass through as they come, so streaming works; each answer
//! ends the connection.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub const PORT: u16 = 7779;
pub const SESSION_FILE: &str = "/run/ooz/session.json";
/// How long a refused token waits for the daemon to write the session's new one into the file.
const TOKEN_WAIT: Duration = Duration::from_secs(10);

/// Serve until killed.
pub fn serve(port: u16, session_file: &str) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("relay cannot listen on 127.0.0.1:{port}: {e}"))?;
    eprintln!(
        "ooz-bridge relay on http://127.0.0.1:{port}/v1; the token comes from {session_file}"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .max_idle_age(Duration::from_secs(30))
        .build()
        .into();
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let (agent, file) = (agent.clone(), session_file.to_string());
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, &agent, &file) {
                eprintln!("relay: {e}");
            }
        });
    }
    Ok(())
}

/// Wait until a relay listens on the port (the daemon calls this before it starts the harness).
pub fn wait(port: u16, timeout: Duration) -> Result<(), String> {
    let t0 = Instant::now();
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Ok(());
        }
        if t0.elapsed() > timeout {
            return Err(format!(
                "no relay on 127.0.0.1:{port} after {}s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(r: &mut BufReader<TcpStream>, w: &mut TcpStream) -> Result<Request, String> {
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let mut parts = line.split_whitespace();
    let (method, path) = match (parts.next(), parts.next()) {
        (Some(m), Some(p)) => (m.to_string(), p.to_string()),
        _ => return Err(format!("bad request line {line:?}")),
    };
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).map_err(|e| e.to_string())?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    if get("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        w.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .map_err(|e| e.to_string())?;
    }
    let mut body = Vec::new();
    if get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).map_err(|e| e.to_string())?;
            let n = usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16)
                .map_err(|e| format!("bad chunk size: {e}"))?;
            let mut chunk = vec![0; n + 2];
            r.read_exact(&mut chunk).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(n) = get("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.resize(n, 0);
        r.read_exact(&mut body).map_err(|e| e.to_string())?;
    }
    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

/// Where the relay sends a request (the proxy's address, or the daemon's for `/mcp`) and the session token, as the
/// daemon wrote them for this session.
fn session(file: &str, path: &str) -> Result<(String, String), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("bad {file}: {e}"))?;
    let key = if is_mcp(path) {
        "daemon_url"
    } else {
        "proxy_url"
    };
    match (v[key].as_str(), v["session_token"].as_str()) {
        (Some(p), Some(t)) => Ok((p.to_string(), t.to_string())),
        _ => Err(format!("{file} lacks {key} or session_token")),
    }
}

/// The daemon's MCP endpoint (`OOZ_MCP_URL` points at the relay when it runs); everything else is a model call.
fn is_mcp(path: &str) -> bool {
    path == "/mcp" || path.starts_with("/mcp?") || path.starts_with("/mcp/")
}

/// `/v1/chat/completions` on the relay → the same path on the proxy (`proxy_url` ends in `/v1`); `/mcp` → the same
/// path on the daemon.
fn target(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/').trim_end_matches("/v1");
    format!("{base}{path}")
}

/// Headers that belong to one connection or that the relay sets itself.
fn hop(name: &str) -> bool {
    [
        "host",
        "authorization",
        "connection",
        "keep-alive",
        "content-length",
        "transfer-encoding",
        "accept-encoding",
        "content-encoding",
        "expect",
        "proxy-connection",
        "upgrade",
        "te",
        "trailer",
    ]
    .iter()
    .any(|h| name.eq_ignore_ascii_case(h))
}

fn handle(stream: TcpStream, agent: &ureq::Agent, file: &str) -> Result<(), String> {
    let mut out = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let req = read_request(&mut reader, &mut out)?;
    let mut last_err = String::new();
    let mut pause = Duration::ZERO;
    for attempt in 0..4u32 {
        std::thread::sleep(pause);
        pause = Duration::from_millis(500 << attempt);
        let (proxy, token) = match session(file, &req.path) {
            Ok(v) => v,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let mut b = ureq::http::Request::builder()
            .method(req.method.as_str())
            .uri(target(&proxy, &req.path));
        for (k, v) in &req.headers {
            if !hop(k) {
                b = b.header(k.as_str(), v.as_str());
            }
        }
        b = b.header("authorization", format!("Bearer {token}"));
        let request = b.body(req.body.clone()).map_err(|e| e.to_string())?;
        match agent.run(request) {
            // A token that is no longer valid: the daemon has just woken or forked this machine and writes the new
            // one into the file (after a wake from memory, maybe only after this call). Send it again with that one.
            Ok(resp) if resp.status() == 401 && attempt < 3 => {
                if !token_changes(file, &req.path, &token, TOKEN_WAIT) {
                    return answer(&mut out, resp);
                }
                last_err = "the token changed".into();
                pause = Duration::ZERO;
            }
            Ok(resp) => return answer(&mut out, resp),
            Err(e) => last_err = e.to_string(),
        }
    }
    let body = serde_json::json!({"error": {"message": format!("ooz-bridge relay: the ooz proxy is unreachable: {last_err}"), "type": "relay_error", "code": "proxy_unreachable"}}).to_string();
    let head = format!(
        "HTTP/1.1 502 Bad Gateway\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    out.write_all(head.as_bytes())
        .and_then(|_| out.write_all(body.as_bytes()))
        .map_err(|e| e.to_string())
}

/// Whether the session file names a token other than `token` within `wait`.
fn token_changes(file: &str, path: &str, token: &str, wait: Duration) -> bool {
    let t0 = Instant::now();
    loop {
        if session(file, path).is_ok_and(|(_, t)| t != token) {
            return true;
        }
        if t0.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Pass the proxy's answer through as it arrives (streams too); the connection ends with it.
fn answer(out: &mut TcpStream, resp: ureq::http::Response<ureq::Body>) -> Result<(), String> {
    let status = resp.status();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    );
    for (k, v) in resp.headers() {
        if !hop(k.as_str())
            && let Ok(v) = v.to_str()
        {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str("connection: close\r\n\r\n");
    out.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    let mut body = resp.into_body().into_reader();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = body.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_map_onto_the_proxy() {
        assert_eq!(
            target(
                "http://host.docker.internal:7778/v1",
                "/v1/chat/completions"
            ),
            "http://host.docker.internal:7778/v1/chat/completions"
        );
        assert_eq!(
            target("https://x.trycloudflare.com/v1/", "/v1/models"),
            "https://x.trycloudflare.com/v1/models"
        );
        assert!(hop("Authorization") && hop("content-length") && !hop("content-type"));
        assert!(
            is_mcp("/mcp")
                && is_mcp("/mcp?x=1")
                && !is_mcp("/mcpx")
                && !is_mcp("/v1/chat/completions")
        );
        assert_eq!(
            target("http://host.docker.internal:7777", "/mcp"),
            "http://host.docker.internal:7777/mcp"
        );
    }
}
