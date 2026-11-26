//! `ooz-bridge deliver ID…`: started by the daemon in the machine (not an agent's tool, so not in --help). For each
//! message it runs the harness's `deliver` command: the text on stdin, `OOZ_MSG_ID`, `OOZ_MSG_FROM` and
//! `OOZ_MSG_THREAD` in its environment, the answer on stdout. The answer goes back to the daemon, which posts it to the
//! sender as a reply (`via: channel`); a failed command or one that takes too long sends its error instead, so the
//! sender is never left waiting. Messages go one at a time, in order.

use crate::{Ctx, ErrorKind, Fail, enc, fail};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Answers longer than this are cut by the daemon anyway; read no more.
const OUT_MAX: usize = 1 << 20;

pub fn run(ctx: &Ctx, ids: &[String]) -> Result<(), Fail> {
    let v = ctx.call(
        "GET",
        &format!("/v1/bridge/deliver?ids={}", enc(&ids.join(","))),
        None,
    )?;
    let command = v["command"]
        .as_str()
        .ok_or_else(|| fail(ErrorKind::Invalid, "the daemon sent no deliver command"))?;
    let timeout = Duration::from_secs(v["timeout_s"].as_u64().unwrap_or(600));
    for m in v["messages"].as_array().into_iter().flatten() {
        let id = m["id"].as_str().unwrap_or("");
        eprintln!(
            "ooz-bridge deliver: message {id} from {}",
            m["from"].as_str().unwrap_or("?")
        );
        let t0 = Instant::now();
        let body = match one(command, m, timeout) {
            Ok(out) => {
                eprintln!(
                    "ooz-bridge deliver: answered in {}s ({} B)",
                    t0.elapsed().as_secs(),
                    out.len()
                );
                let out = if out.trim().is_empty() {
                    "(the harness answered nothing)".to_string()
                } else {
                    out
                };
                json!({"reply": out})
            }
            Err(e) => {
                eprintln!("ooz-bridge deliver: {e}");
                json!({"error": e})
            }
        };
        ctx.call(
            "POST",
            &format!("/v1/bridge/deliver/{}", enc(id)),
            Some(body),
        )?;
    }
    Ok(())
}

/// Run the deliver command for one message; its stdout, or why there is none.
fn one(command: &str, m: &Value, timeout: Duration) -> Result<String, String> {
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .env("OOZ_MSG_ID", s("id"))
        .env("OOZ_MSG_FROM", s("from"))
        .env("OOZ_MSG_THREAD", s("thread"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run the deliver command: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let text = s("text");
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let read = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(r) = r {
                let _ = r.take(OUT_MAX as u64).read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = read(
        child
            .stdout
            .take()
            .map(|o| Box::new(o) as Box<dyn Read + Send>),
    );
    let err = read(
        child
            .stderr
            .take()
            .map(|e| Box::new(e) as Box<dyn Read + Send>),
    );
    let t0 = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if t0.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {}s", timeout.as_secs()));
            }
            Err(e) => return Err(format!("waiting for the deliver command: {e}")),
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if status.success() {
        return Ok(out);
    }
    let lines: Vec<&str> = err.trim().lines().collect();
    let tail = lines[lines.len().saturating_sub(10)..].join("\n");
    let tail: String = tail
        .chars()
        .rev()
        .take(2000)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Err(format!(
        "the deliver command exited {}{}",
        status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "on a signal".into()),
        if tail.is_empty() {
            String::new()
        } else {
            format!(": {tail}")
        }
    ))
}
