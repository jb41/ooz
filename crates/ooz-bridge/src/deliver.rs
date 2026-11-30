//! `ooz-bridge deliver ID…`: started by the daemon in the machine (not an agent's tool, so not in --help). For each
//! message it runs the harness's `deliver` command: the text on stdin, `OOZ_MSG_ID`, `OOZ_MSG_FROM` and
//! `OOZ_MSG_THREAD` in its environment, the answer on stdout. The answer goes back to the daemon, which posts it to the
//! sender as a reply (`via: channel`); a failed command or one that takes too long sends its error instead, so the
//! sender is never left waiting. Messages go one at a time, in order: a command that takes too long is killed with
//! everything it started (its process group, like `timeout`) before the next message goes.

use crate::{Ctx, ErrorKind, Fail, enc, fail};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Answers longer than this are cut by the daemon anyway; keep no more.
const OUT_MAX: usize = 1 << 20;
/// Of stderr only the last lines are shown; keep its last 64 KiB.
const ERR_MAX: usize = 64 << 10;
/// After the command exits, how long its output may still take to end: a process it left in the background (a server
/// it started) can hold the output open for good.
const LINGER: Duration = Duration::from_secs(2);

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
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot run the deliver command: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let text = s("text");
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let out = Drain::start(child.stdout.take(), OUT_MAX, false);
    let err = Drain::start(child.stderr.take(), ERR_MAX, true);
    let t0 = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if t0.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                // SAFETY: kill(2) on the group this spawn made; its leader is not reaped yet, so the ID is still its.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                return Err(format!("no answer within {}s", timeout.as_secs()));
            }
            Err(e) => return Err(format!("waiting for the deliver command: {e}")),
        }
    };
    let until = Instant::now() + LINGER;
    let out = out.text(until);
    let err = err.text(until);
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

/// A pipe read to its end in a thread, so the command never blocks writing to it: keeps the first `max` bytes (with
/// `tail`, the last ones) and throws the rest away.
struct Drain {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Drain {
    fn start(r: Option<impl Read + Send + 'static>, max: usize, tail: bool) -> Drain {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let b = buf.clone();
        std::thread::spawn(move || {
            if let Some(mut r) = r {
                let mut chunk = vec![0u8; 64 << 10];
                loop {
                    let n = match r.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let mut b = b.lock().unwrap_or_else(|e| e.into_inner());
                    if tail {
                        b.extend_from_slice(&chunk[..n]);
                        let over = b.len().saturating_sub(max);
                        b.drain(..over);
                    } else {
                        let room = max.saturating_sub(b.len()).min(n);
                        b.extend_from_slice(&chunk[..room]);
                    }
                }
            }
            let _ = tx.send(());
        });
        Drain { buf, done }
    }

    /// What it kept, once the pipe has ended or at `until`, whichever comes first.
    fn text(self, until: Instant) -> String {
        let _ = self
            .done
            .recv_timeout(until.saturating_duration_since(Instant::now()));
        let b = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&b).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg() -> Value {
        json!({"id": "m1", "from": "@a", "text": "hi"})
    }

    #[test]
    fn output_past_the_limit_neither_blocks_nor_kills_the_command() {
        let t0 = Instant::now();
        let out = one(
            "head -c 3000000 /dev/zero | tr '\\0' e >&2; head -c 3000000 /dev/zero | tr '\\0' o; echo",
            &msg(),
            Duration::from_secs(20),
        )
        .expect("answered");
        assert_eq!(out.len(), OUT_MAX);
        assert!(t0.elapsed() < Duration::from_secs(10));
        let e = one(
            "head -c 3000000 /dev/zero | tr '\\0' e >&2; echo last words >&2; exit 3",
            &msg(),
            Duration::from_secs(20),
        )
        .unwrap_err();
        assert!(
            e.starts_with("the deliver command exited 3") && e.ends_with("last words"),
            "the end of stderr: {e:.80}"
        );
    }

    #[test]
    fn a_process_left_in_the_background_does_not_hold_the_answer() {
        let t0 = Instant::now();
        let out = one("sleep 30 & echo answer", &msg(), Duration::from_secs(60)).unwrap();
        assert_eq!(out, "answer\n");
        assert!(
            t0.elapsed() < LINGER + Duration::from_secs(3),
            "{:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn a_timeout_kills_everything_the_command_started() {
        let dir = std::env::temp_dir().join(format!("ooz-deliver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let late = dir.join("late");
        // A subshell is a process of its own: killing only `sh` would leave it to write the file.
        let cmd = format!("(sleep 1; touch {}); true", late.display());
        let e = one(&cmd, &msg(), Duration::from_millis(300)).unwrap_err();
        assert!(e.starts_with("no answer within"), "{e}");
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!late.exists(), "the subshell was killed too");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
