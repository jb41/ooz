//! World plugins: external processes speaking JSON-RPC 2.0 over stdio (`ooz help backends`).
//!
//! A plugin process handles one call at a time, so each backend has a small pool: a call takes an idle process or
//! starts a new one, and puts it back when done. A process that breaks (I/O error, exit) is dropped and killed.

use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[derive(Debug, Clone)]
pub enum PluginError {
    /// The plugin answered with a JSON-RPC error.
    Rpc { code: i64, message: String },
    /// The plugin process could not be started or broke mid-call.
    Io(String),
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginError::Rpc { code, message } => write!(f, "plugin error {code}: {message}"),
            PluginError::Io(m) => write!(f, "plugin process: {m}"),
        }
    }
}

pub const NOT_FOUND: i64 = -32001;
pub const UNSUPPORTED: i64 = -32002;

struct Proc {
    _child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Proc {
    fn spawn(
        cmd: &[String],
        env: &HashMap<String, String>,
        cwd: Option<&std::path::Path>,
    ) -> Result<Proc, PluginError> {
        let (prog, args) = cmd
            .split_first()
            .ok_or_else(|| PluginError::Io("empty plugin command".into()))?;
        let mut command = Command::new(prog);
        if let Some(d) = cwd {
            command.current_dir(d);
        }
        let mut child = command
            .args(args)
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| PluginError::Io(format!("cannot start {prog}: {e}")))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
        Ok(Proc {
            _child: child,
            stdin,
            stdout,
            next: 0,
        })
    }

    async fn call(&mut self, method: &str, params: &Value) -> Result<Value, PluginError> {
        self.next += 1;
        let id = self.next;
        let mut line = serde_json::to_string(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .map_err(|e| PluginError::Io(e.to_string()))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| PluginError::Io(e.to_string()))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| PluginError::Io(e.to_string()))?;
        let resp = self
            .stdout
            .next_line()
            .await
            .map_err(|e| PluginError::Io(e.to_string()))?
            .ok_or_else(|| PluginError::Io(format!("plugin exited during {method}")))?;
        let resp: Value =
            serde_json::from_str(&resp).map_err(|e| PluginError::Io(format!("bad reply: {e}")))?;
        if resp.get("id").and_then(Value::as_u64) != Some(id) {
            return Err(PluginError::Io(format!("reply id mismatch in {method}")));
        }
        if let Some(err) = resp.get("error") {
            return Err(PluginError::Rpc {
                code: err.get("code").and_then(Value::as_i64).unwrap_or(-32000),
                message: err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// Machine starts (`create`, `restore`) in flight at once per backend; the rest wait their turn, like Compose's
/// `COMPOSE_PARALLEL_LIMIT`. A big `ooz fork -n` then starts in waves instead of one plugin process and one provider
/// call per copy at the same moment.
pub const PARALLEL_STARTS: usize = 8;

pub struct Pool {
    backend: String,
    cmd: Vec<String>,
    env: HashMap<String, String>,
    /// The backend's `[backends.NAME]` table, sent with every `restore`.
    config: Value,
    cwd: Option<std::path::PathBuf>,
    idle: Mutex<Vec<Proc>>,
    starts: tokio::sync::Semaphore,
    caps: tokio::sync::OnceCell<Value>,
}

impl Pool {
    pub fn new(
        backend: &str,
        cmd: Vec<String>,
        env: HashMap<String, String>,
        config: Value,
        cwd: Option<std::path::PathBuf>,
    ) -> Pool {
        Pool {
            backend: backend.to_string(),
            cmd,
            env,
            config,
            cwd,
            idle: Mutex::new(Vec::new()),
            starts: tokio::sync::Semaphore::new(PARALLEL_STARTS),
            caps: tokio::sync::OnceCell::new(),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
        let taken = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut proc = match taken {
            Some(p) => p,
            None => {
                tracing::info!(
                    "world {}: starting plugin process: {}",
                    self.backend,
                    self.cmd.join(" ")
                );
                Proc::spawn(&self.cmd, &self.env, self.cwd.as_deref())?
            }
        };
        let t0 = std::time::Instant::now();
        let res = proc.call(method, &params).await;
        log_call(&self.backend, method, &params, &res, t0.elapsed());
        if !matches!(res, Err(PluginError::Io(_))) {
            self.idle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(proc);
        }
        res
    }

    pub async fn caps(&self) -> Result<Value, PluginError> {
        self.caps
            .get_or_try_init(|| self.call("caps", json!({})))
            .await
            .cloned()
    }

    // ---------- typed helpers ----------

    /// `meta` names and tags the machine at the provider (Docker container name and labels, E2B metadata).
    pub async fn create(&self, recipe: &Value, meta: &Value) -> Result<String, PluginError> {
        let _turn = self.starts.acquire().await;
        let r = self
            .call("create", json!({"recipe": recipe, "meta": meta}))
            .await?;
        str_field(&r, "live")
    }

    pub async fn exec(
        &self,
        live: &str,
        cmd: &str,
        env: &Value,
        workdir: Option<&str>,
        timeout: u64,
    ) -> Result<Exec, PluginError> {
        let r = self
            .call("exec", json!({"live": live, "cmd": cmd, "env": env, "workdir": workdir, "timeout": timeout}))
            .await?;
        Ok(Exec {
            exit: r.get("exit").and_then(Value::as_i64).unwrap_or(-1),
            stdout: r
                .get("stdout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            stderr: r
                .get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }

    pub async fn spawn(
        &self,
        live: &str,
        cmd: &str,
        env: &Value,
        workdir: Option<&str>,
        stdin: Option<&str>,
    ) -> Result<String, PluginError> {
        let r = self
            .call(
                "spawn",
                json!({"live": live, "cmd": cmd, "env": env, "workdir": workdir, "stdin": stdin}),
            )
            .await?;
        str_field(&r, "proc")
    }

    /// `Some(exit)` once the process has ended.
    pub async fn proc_status(&self, live: &str, proc: &str) -> Result<Option<i64>, PluginError> {
        let r = self
            .call("proc_status", json!({"live": live, "proc": proc}))
            .await?;
        if r.get("running").and_then(Value::as_bool).unwrap_or(false) {
            Ok(None)
        } else {
            Ok(Some(r.get("exit").and_then(Value::as_i64).unwrap_or(-1)))
        }
    }

    pub async fn proc_output(
        &self,
        live: &str,
        proc: &str,
    ) -> Result<(String, String), PluginError> {
        let r = self
            .call("proc_output", json!({"live": live, "proc": proc}))
            .await?;
        Ok((
            r.get("stdout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            r.get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ))
    }

    pub async fn write(
        &self,
        live: &str,
        path: &str,
        bytes: &[u8],
        mode: Option<&str>,
    ) -> Result<(), PluginError> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.call(
            "files_write",
            json!({"live": live, "path": path, "content_b64": b64, "mode": mode}),
        )
        .await?;
        Ok(())
    }

    pub async fn read(&self, live: &str, path: &str) -> Result<Vec<u8>, PluginError> {
        let r = self
            .call("files_read", json!({"live": live, "path": path}))
            .await?;
        base64::engine::general_purpose::STANDARD
            .decode(str_field(&r, "content_b64")?)
            .map_err(|e| PluginError::Io(format!("files_read gave bad base64: {e}")))
    }

    pub async fn freeze(
        &self,
        live: &str,
        holds: &[&str],
    ) -> Result<(String, Vec<String>), PluginError> {
        self.freeze_opts(live, holds, false).await
    }

    /// `keep`: the daemon goes on using the machine after the freeze (a fork of a live agent), so the plugin leaves
    /// it running; E2B does anyway.
    pub async fn freeze_opts(
        &self,
        live: &str,
        holds: &[&str],
        keep: bool,
    ) -> Result<(String, Vec<String>), PluginError> {
        let mut params = json!({"live": live, "holds": holds});
        if keep {
            params["keep"] = json!(true);
        }
        let r = self.call("freeze", params).await?;
        let holds = r
            .get("holds")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        Ok((str_field(&r, "snapshot")?, holds))
    }

    /// The copies get the backend's settings from ooz.toml as they are now (`config`, the table `create` gets in its
    /// recipe): a snapshot does not carry them, and the daemon passes them, so a plugin keeps no state.
    pub async fn restore(
        &self,
        snapshot: &str,
        n: usize,
        meta: &Value,
    ) -> Result<Vec<String>, PluginError> {
        let _turn = self.starts.acquire().await;
        let r = self
            .call(
                "restore",
                json!({"snapshot": snapshot, "n": n, "meta": meta, "config": self.config}),
            )
            .await?;
        Ok(r.get("lives")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub async fn delete_snapshot(&self, snapshot: &str) -> Result<(), PluginError> {
        self.call("delete_snapshot", json!({"snapshot": snapshot}))
            .await
            .map(|_| ())
    }

    pub async fn destroy(&self, live: &str) -> Result<(), PluginError> {
        self.call("destroy", json!({"live": live}))
            .await
            .map(|_| ())
    }
}

/// One log line per plugin call (status polls only at debug level), so the oozd log shows what happens at the provider.
fn log_call(
    backend: &str,
    method: &str,
    params: &Value,
    res: &Result<Value, PluginError>,
    took: std::time::Duration,
) {
    let live = params
        .get("live")
        .and_then(Value::as_str)
        .map(short)
        .unwrap_or_default();
    let what = match (method, res) {
        (_, Err(e)) => format!("FAILED: {e}"),
        ("create", Ok(r)) => format!(
            "machine {} up",
            r.get("live")
                .and_then(Value::as_str)
                .map(short)
                .unwrap_or_default()
        ),
        ("restore", Ok(r)) => format!(
            "{} → machines {}",
            params.get("snapshot").and_then(Value::as_str).unwrap_or(""),
            r.get("lives")
                .and_then(Value::as_array)
                .map(|a| a
                    .iter()
                    .filter_map(Value::as_str)
                    .map(short)
                    .collect::<Vec<_>>()
                    .join(" "))
                .unwrap_or_default()
        ),
        ("exec", Ok(r)) => format!(
            "{live}: `{}` → exit {}",
            clip(params.get("cmd").and_then(Value::as_str).unwrap_or(""), 90),
            r.get("exit").map(|v| v.to_string()).unwrap_or_default()
        ),
        ("spawn", Ok(r)) => format!(
            "{live}: `{}` started as proc {}",
            clip(params.get("cmd").and_then(Value::as_str).unwrap_or(""), 90),
            r.get("proc").and_then(Value::as_str).unwrap_or("")
        ),
        ("files_write", Ok(_)) => format!(
            "{live}: wrote {} ({} B)",
            params.get("path").and_then(Value::as_str).unwrap_or(""),
            params
                .get("content_b64")
                .and_then(Value::as_str)
                .map(|b| b.len() * 3 / 4)
                .unwrap_or(0)
        ),
        ("freeze", Ok(r)) => format!(
            "{live}: disk frozen → snapshot {}",
            r.get("snapshot").and_then(Value::as_str).unwrap_or("")
        ),
        ("destroy", Ok(_)) => format!("{live}: machine destroyed"),
        (m, Ok(_)) => format!("{m} {live}"),
    };
    let quiet = matches!(method, "proc_status" | "proc_output" | "caps") && res.is_ok();
    if quiet {
        tracing::debug!(
            "world {backend}: {method} {what} ({:.1}s)",
            took.as_secs_f64()
        );
    } else {
        tracing::info!(
            "world {backend}: {method:<11} {what} ({:.1}s)",
            took.as_secs_f64()
        );
    }
}

/// Last 8 characters of a provider ID (enough to tell machines apart in logs and `docker ps`).
pub fn short(id: &str) -> String {
    let n = id.chars().count();
    if n <= 12 {
        id.to_string()
    } else {
        id.chars().skip(n - 8).collect()
    }
}

fn clip(s: &str, n: usize) -> String {
    let one = s.replace('\n', " ");
    if one.chars().count() > n {
        format!("{}…", one.chars().take(n).collect::<String>())
    } else {
        one
    }
}

pub struct Exec {
    pub exit: i64,
    pub stdout: String,
    pub stderr: String,
}

fn str_field(v: &Value, k: &str) -> Result<String, PluginError> {
    v.get(k)
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| PluginError::Io(format!("reply without {k}")))
}
