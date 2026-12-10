//! World plugins: external processes speaking JSON-RPC 2.0 over stdio (`ooz help backends`).
//!
//! A plugin process handles one call at a time, so each backend has a pool: a call takes an idle process or starts a
//! new one, and puts it back when done. The pool has limits (`PoolLimits`, from `[backends.NAME]` in ooz.toml): at
//! most `plugin_processes` processes alive at once (a call past that waits for a free one), and a process not used
//! for `plugin_idle` is ended. A process that breaks (I/O error, exit) is dropped and killed.

use base64::Engine;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{OnceCell, Semaphore, SemaphorePermit};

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
    child: Child,
    /// None once the process is being ended (`end`).
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    next: u64,
    /// The pool's count of processes alive; this one leaves it when dropped.
    alive: Arc<AtomicUsize>,
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.alive.fetch_sub(1, Ordering::Relaxed);
    }
}

/// How long an idle process gets to exit by itself once its stdin is closed, before it is killed.
const END_GRACE: Duration = Duration::from_secs(2);

impl Proc {
    fn spawn(
        cmd: &[String],
        env: &HashMap<String, String>,
        cwd: Option<&std::path::Path>,
        alive: &Arc<AtomicUsize>,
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
        alive.fetch_add(1, Ordering::Relaxed);
        Ok(Proc {
            child,
            stdin: Some(stdin),
            stdout,
            next: 0,
            alive: alive.clone(),
        })
    }

    /// End a process no call is using. The end of its stdin is a plugin's cue to exit (under `uv run` the Python
    /// process reads the same pipe, and `uv` exits after it); one that stays is killed. Returns once it is gone.
    async fn end(mut self) {
        drop(self.stdin.take());
        if tokio::time::timeout(END_GRACE, self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }

    async fn call(&mut self, method: &str, params: &Value) -> Result<Value, PluginError> {
        self.next += 1;
        let id = self.next;
        let mut line = serde_json::to_string(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .map_err(|e| PluginError::Io(e.to_string()))?;
        line.push('\n');
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| PluginError::Io("plugin process is being ended".into()))?;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| PluginError::Io(e.to_string()))?;
        stdin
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

/// `plugin_processes` when ooz.toml does not say.
pub const PLUGIN_PROCESSES: usize = 32;
/// `plugin_idle` when ooz.toml does not say.
pub const PLUGIN_IDLE: Duration = Duration::from_secs(60);
/// `parallel_starts` when neither ooz.toml nor the plugin's `caps` says: machine starts (`create`, `restore`) in
/// flight at once per backend; the rest wait their turn, like Compose's `COMPOSE_PARALLEL_LIMIT`. A big `ooz fork -n`
/// then starts in waves instead of one provider call per copy at the same moment.
pub const PARALLEL_STARTS: usize = 8;

/// The limits of a backend's plugin pool: the daemon's own keys in `[backends.NAME]` of ooz.toml
/// (`ooz help backends`, "Plugin processes and machine starts").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolLimits {
    /// `plugin_processes`: at most this many plugin processes of the backend alive at once; a call past that waits
    /// for a free one.
    pub processes: usize,
    /// `plugin_idle`: a plugin process not used for this long is ended.
    pub idle: Duration,
    /// `parallel_starts`: machine starts in flight at once. None: the plugin's own hint (`parallel_starts` in its
    /// `caps`), else `PARALLEL_STARTS`.
    pub parallel_starts: Option<usize>,
}

impl Default for PoolLimits {
    fn default() -> PoolLimits {
        PoolLimits {
            processes: PLUGIN_PROCESSES,
            idle: PLUGIN_IDLE,
            parallel_starts: None,
        }
    }
}

/// A plugin's own hint in `caps` of how many machine starts its provider takes at once: a whole number, 1 or more.
fn starts_hint(caps: &Value) -> Option<usize> {
    caps.get("parallel_starts")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
}

/// A process waiting for a call, and since when.
struct Idle {
    proc: Proc,
    since: Instant,
}

#[derive(Default)]
struct IdleList {
    /// In the order of last use: a call takes the last one (the most recently used), so steady work keeps reusing
    /// the same few processes, and the ones at the front age until `sweep` ends them.
    procs: std::collections::VecDeque<Idle>,
    /// Whether a `sweep` task runs: one does while there are idle processes.
    sweeping: bool,
}

/// What a pool shares with its `sweep` task.
struct Shared {
    backend: String,
    limits: PoolLimits,
    idle: Mutex<IdleList>,
    /// One place per process that may be alive. A call holds one from before it takes or starts a process until the
    /// process is back in the idle list (or gone), and `sweep` holds one for each process it ends, so the processes
    /// alive (in a call, idle, ending) never outnumber the places.
    slots: Semaphore,
    alive: Arc<AtomicUsize>,
    /// When the log last said that calls wait for a free process.
    said_waiting: Mutex<Option<Instant>>,
}

/// A wait for a free process worth a line in the log, and how often the log says so.
const SLOW_WAIT: Duration = Duration::from_secs(1);
const SLOW_WAIT_EVERY: Duration = Duration::from_secs(30);

impl Shared {
    fn idle(&self) -> std::sync::MutexGuard<'_, IdleList> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Back into the idle list, as the most recently used.
    fn put_back(self: &Arc<Self>, proc: Proc) {
        let start_sweep = {
            let mut idle = self.idle();
            idle.procs.push_back(Idle {
                proc,
                since: Instant::now(),
            });
            !std::mem::replace(&mut idle.sweeping, true)
        };
        if start_sweep {
            tokio::spawn(sweep(Arc::downgrade(self)));
        }
    }

    /// Calls that wait for a free process are the sign that `plugin_processes` is too low for the work: the log says
    /// so, now and then.
    fn waited(&self, method: &str, took: Duration) {
        if took < SLOW_WAIT {
            return;
        }
        let mut said = self.said_waiting.lock().unwrap_or_else(|e| e.into_inner());
        if said.is_some_and(|t| t.elapsed() < SLOW_WAIT_EVERY) {
            return;
        }
        *said = Some(Instant::now());
        tracing::info!(
            "world {}: {method} waited {:.1}s for a free plugin process: all {} are busy (to allow more: \
             plugin_processes in [backends.{}] of ooz.toml, `ooz help backends`)",
            self.backend,
            took.as_secs_f64(),
            self.limits.processes,
            self.backend
        );
    }
}

/// The shortest pause between two looks at the idle list.
const SWEEP_PAUSE: Duration = Duration::from_millis(50);

/// Ends the processes not used for `plugin_idle`. One task per pool runs while the pool has idle processes
/// (`Shared::put_back` starts it); it sleeps until the oldest of them is due.
async fn sweep(pool: Weak<Shared>) {
    loop {
        // The pool may be gone (its processes with it).
        let Some(shared) = pool.upgrade() else { return };
        let mut due = Vec::new();
        let pause = {
            let mut idle = shared.idle();
            while idle
                .procs
                .front()
                .is_some_and(|i| i.since.elapsed() >= shared.limits.idle)
            {
                // No free place means calls that hold places are about to take these processes: look again soon.
                let Ok(slot) = shared.slots.try_acquire() else {
                    break;
                };
                due.extend(idle.procs.pop_front().map(|i| (i.proc, slot)));
            }
            match idle.procs.front() {
                Some(oldest) => Some(
                    shared
                        .limits
                        .idle
                        .saturating_sub(oldest.since.elapsed())
                        .max(SWEEP_PAUSE),
                ),
                None => {
                    idle.sweeping = false;
                    None
                }
            }
        };
        let ended = due.len();
        futures_util::future::join_all(due.into_iter().map(|(proc, slot)| async move {
            proc.end().await;
            drop(slot);
        }))
        .await;
        if ended > 0 {
            tracing::info!(
                "world {}: ended {ended} plugin process{} not used for {}s ({} alive)",
                shared.backend,
                if ended == 1 { "" } else { "es" },
                shared.limits.idle.as_secs(),
                shared.alive.load(Ordering::Relaxed)
            );
        }
        let Some(pause) = pause else { return };
        drop(shared);
        tokio::time::sleep(pause).await;
    }
}

pub struct Pool {
    cmd: Vec<String>,
    env: HashMap<String, String>,
    /// The backend's `[backends.NAME]` table, sent with every `restore`.
    config: Value,
    cwd: Option<std::path::PathBuf>,
    shared: Arc<Shared>,
    /// The turns of machine starts, as many as `parallel_starts` says; made at the first start, since the number may
    /// come from the plugin's `caps`.
    starts: OnceCell<Semaphore>,
    caps: OnceCell<Value>,
}

impl Pool {
    pub fn new(
        backend: &str,
        cmd: Vec<String>,
        env: HashMap<String, String>,
        config: Value,
        cwd: Option<std::path::PathBuf>,
        limits: PoolLimits,
    ) -> Pool {
        let slots = limits.processes.clamp(1, Semaphore::MAX_PERMITS);
        Pool {
            cmd,
            env,
            config,
            cwd,
            shared: Arc::new(Shared {
                backend: backend.to_string(),
                limits,
                idle: Mutex::new(IdleList::default()),
                slots: Semaphore::new(slots),
                alive: Arc::new(AtomicUsize::new(0)),
                said_waiting: Mutex::new(None),
            }),
            starts: OnceCell::new(),
            caps: OnceCell::new(),
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
        let shared = &self.shared;
        // A place among the processes that may be alive; a call past `plugin_processes` waits here.
        let asked = Instant::now();
        let _slot = shared
            .slots
            .acquire()
            .await
            .expect("the pool's semaphore is never closed");
        shared.waited(method, asked.elapsed());
        let taken = shared.idle().procs.pop_back();
        let mut proc = match taken {
            Some(idle) => idle.proc,
            None => {
                let proc = Proc::spawn(&self.cmd, &self.env, self.cwd.as_deref(), &shared.alive)?;
                tracing::info!(
                    "world {}: started plugin process {} of at most {}: {}",
                    shared.backend,
                    shared.alive.load(Ordering::Relaxed),
                    shared.limits.processes,
                    self.cmd.join(" ")
                );
                proc
            }
        };
        let t0 = Instant::now();
        let res = proc.call(method, &params).await;
        log_call(&shared.backend, method, &params, &res, t0.elapsed());
        // A process that broke is dropped here, and killed.
        if !matches!(res, Err(PluginError::Io(_))) {
            shared.put_back(proc);
        }
        res
    }

    pub async fn caps(&self) -> Result<Value, PluginError> {
        self.caps
            .get_or_try_init(|| self.call("caps", json!({})))
            .await
            .cloned()
    }

    /// How many machine starts may be in flight at once, and who says so: `parallel_starts` in ooz.toml, else the
    /// plugin's own hint in `caps`, else `PARALLEL_STARTS`.
    pub async fn parallel_starts(&self) -> Result<(usize, &'static str), PluginError> {
        if let Some(n) = self.shared.limits.parallel_starts {
            return Ok((n, "ooz.toml"));
        }
        let caps = self.caps().await?;
        Ok(match starts_hint(&caps) {
            Some(n) => (n, "the plugin's caps"),
            None => {
                if let Some(odd) = caps.get("parallel_starts") {
                    tracing::warn!(
                        "world {}: the plugin's caps give parallel_starts = {odd}, not a whole number of 1 or more; \
                         using {PARALLEL_STARTS}",
                        self.shared.backend
                    );
                }
                (PARALLEL_STARTS, "the default")
            }
        })
    }

    /// The turn of one machine start (`create`, `restore`): held while the call is in flight.
    async fn start_turn(&self) -> Result<SemaphorePermit<'_>, PluginError> {
        let starts = self
            .starts
            .get_or_try_init(|| async {
                let (n, from) = self.parallel_starts().await?;
                tracing::info!(
                    "world {}: at most {n} machine starts at once ({from})",
                    self.shared.backend
                );
                Ok::<_, PluginError>(Semaphore::new(n.clamp(1, Semaphore::MAX_PERMITS)))
            })
            .await?;
        Ok(starts
            .acquire()
            .await
            .expect("the pool's semaphore is never closed"))
    }

    // ---------- typed helpers ----------

    /// `meta` names and tags the machine at the provider (Docker container name and labels, E2B metadata). `reach`:
    /// the daemon's and the proxy's addresses as the machine will use them (`App::reach`), for a plugin whose
    /// machines run on this computer.
    pub async fn create(
        &self,
        recipe: &Value,
        meta: &Value,
        reach: Option<&[String]>,
    ) -> Result<String, PluginError> {
        let _turn = self.start_turn().await?;
        let mut params = json!({"recipe": recipe, "meta": meta});
        if let Some(reach) = reach {
            params["reach"] = json!(reach);
        }
        let r = self.call("create", params).await?;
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
    /// recipe): a snapshot does not carry them, and the daemon passes them, so a plugin keeps no state. `reach`: as
    /// for `create`. `internet` false: the copies get no internet and reach only the addresses in `reach`
    /// (`App::no_internet`).
    pub async fn restore(
        &self,
        snapshot: &str,
        n: usize,
        meta: &Value,
        reach: Option<&[String]>,
        internet: bool,
    ) -> Result<Vec<String>, PluginError> {
        let _turn = self.start_turn().await?;
        let mut params = json!({"snapshot": snapshot, "n": n, "meta": meta, "config": self.config});
        if let Some(reach) = reach {
            params["reach"] = json!(reach);
        }
        if !internet {
            params["internet"] = json!(false);
        }
        let r = self.call("restore", params).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A world plugin in `sh` for the pool tests. It notes its pid in `$FAKE_DIR/started` when it starts and in
    /// `$FAKE_DIR/ended` when its stdin ends, so the tests see how many processes the pool ran. `caps` answers
    /// `$FAKE_CAPS`; `die` exits without an answer; any other method answers with the pid, which tells the tests
    /// which process took the call. Before it answers, a call whose parameters have `"gate":"NAME"` waits until the
    /// test opens that gate (the file `$FAKE_DIR/NAME`), and one with `"sleep":"SECONDS"` sleeps.
    const FAKE_PLUGIN: &str = r#"
echo $$ >> "$FAKE_DIR/started"
while IFS= read -r line; do
  id=${line#*\"id\":}
  id=${id%%,*}
  case "$line" in
    *'"gate":"'*) g=${line#*\"gate\":\"}; while [ ! -e "$FAKE_DIR/${g%%\"*}" ]; do sleep 0.01; done ;;
  esac
  case "$line" in
    *'"sleep":"'*) s=${line#*\"sleep\":\"}; sleep "${s%%\"*}" ;;
  esac
  case "$line" in
    *'"method":"die"'*) exit 1 ;;
    *'"method":"caps"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{%s}}\n' "$id" "$FAKE_CAPS" ;;
    *) printf '{"jsonrpc":"2.0","id":%s,"result":{"pid":%s,"live":"m-%s","lives":["m-%s"]}}\n' "$id" $$ $$ $$ ;;
  esac
done
echo $$ >> "$FAKE_DIR/ended"
"#;

    /// A pool of fake plugins with its own scratch folder (removed when the test ends).
    struct Fake {
        dir: PathBuf,
        pool: Pool,
    }

    impl Fake {
        fn new(limits: PoolLimits, caps: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("ooz-pool-test-{}", ooz_types::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("plugin.sh");
            std::fs::write(&script, FAKE_PLUGIN).unwrap();
            let env = HashMap::from([
                ("FAKE_DIR".to_string(), dir.to_string_lossy().into_owned()),
                ("FAKE_CAPS".to_string(), caps.to_string()),
            ]);
            let cmd = vec!["sh".to_string(), script.to_string_lossy().into_owned()];
            let pool = Pool::new("fake", cmd, env, json!({}), None, limits);
            Fake { dir, pool }
        }

        /// The pids in `started` or `ended`, in the order the processes wrote them.
        fn pids(&self, file: &str) -> Vec<u64> {
            std::fs::read_to_string(self.dir.join(file))
                .unwrap_or_default()
                .lines()
                .map(|l| l.trim().parse().expect("a pid"))
                .collect()
        }

        fn alive(&self) -> usize {
            self.pool.shared.alive.load(Ordering::Relaxed)
        }

        /// One call that takes `sleep` seconds in the plugin; the pid of the process that answered.
        async fn work(&self, sleep: &str) -> u64 {
            let r = self
                .pool
                .call("work", json!({"sleep": sleep}))
                .await
                .expect("the call works");
            r["pid"].as_u64().expect("a pid in the answer")
        }

        /// One call that stays in the plugin until the test opens `gate`; the pid of the process that answered.
        async fn gated(&self, gate: &str) -> u64 {
            let r = self
                .pool
                .call("work", json!({"gate": gate}))
                .await
                .expect("the call works");
            r["pid"].as_u64().expect("a pid in the answer")
        }

        fn open(&self, gate: &str) {
            std::fs::write(self.dir.join(gate), "").unwrap();
        }

        /// How many processes wait for a call.
        fn idle(&self) -> usize {
            self.pool.shared.idle().procs.len()
        }

        /// Wait (up to 5 s) until `done` holds.
        async fn until(&self, what: &str, done: impl Fn(&Fake) -> bool) {
            let t0 = Instant::now();
            while !done(self) {
                assert!(t0.elapsed() < Duration::from_secs(5), "still not: {what}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Whether a process with this pid exists (`kill -0`).
    fn running(pid: u64) -> bool {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn limits(processes: usize, idle: Duration) -> PoolLimits {
        PoolLimits {
            processes,
            idle,
            parallel_starts: None,
        }
    }

    const LONG: Duration = Duration::from_secs(600);
    /// Long enough for a call that could start a process to have started it.
    const SETTLE: Duration = Duration::from_millis(100);

    /// `plugin_processes`: of twelve calls at once with a limit of three, three are in flight and nine wait; all of
    /// them finish, on three processes.
    #[tokio::test]
    async fn calls_past_the_limit_wait_for_a_free_process() {
        let f = Fake::new(limits(3, LONG), "");
        let calls = futures_util::future::join_all((0..12).map(|_| f.gated("go")));
        let watch = async {
            // Each call in flight needs a process of its own, so the processes started are the calls in flight.
            f.until("three calls are in flight", |f| {
                f.pids("started").len() == 3
            })
            .await;
            tokio::time::sleep(SETTLE).await;
            assert_eq!(f.pids("started").len(), 3, "the other nine wait");
            assert_eq!(f.alive(), 3);
            f.open("go");
        };
        let (pids, ()) = tokio::join!(calls, watch);
        assert_eq!(pids.len(), 12, "every call finished");
        let started = f.pids("started");
        assert_eq!(started.len(), 3, "never a fourth process: {started:?}");
        assert!(
            pids.iter().all(|p| started.contains(p)),
            "{pids:?} answered, {started:?} started"
        );
        assert_eq!((f.alive(), f.idle()), (3, 3), "kept for the next calls");
        assert!(started.iter().all(|p| running(*p)));
    }

    /// `plugin_processes = 1`: calls run one after another on one process.
    #[tokio::test]
    async fn a_limit_of_one_runs_calls_in_turn() {
        let f = Fake::new(limits(1, LONG), "");
        let pids = futures_util::future::join_all((0..5).map(|_| f.work("0.01"))).await;
        assert!(pids.iter().all(|p| *p == pids[0]), "{pids:?}");
        assert_eq!(f.pids("started").len(), 1);
    }

    /// `plugin_idle`: processes nobody used for that long are ended (they exit when their stdin closes), and a call
    /// after that starts a new one.
    #[tokio::test]
    async fn unused_processes_end_after_the_idle_time() {
        let f = Fake::new(limits(4, Duration::from_millis(200)), "");
        let pids = futures_util::future::join_all((0..4).map(|_| f.work("0.05"))).await;
        assert_eq!(f.pids("started").len(), 4);
        f.until("the four processes are gone", |f| f.alive() == 0)
            .await;
        assert!(
            pids.iter().all(|p| !running(*p)),
            "none of {pids:?} is left"
        );
        let mut ended = f.pids("ended");
        ended.sort();
        let mut all = pids.clone();
        all.sort();
        assert_eq!(ended, all, "each one exited by itself at the end of stdin");
        assert!(f.pool.shared.idle().procs.is_empty());

        let later = f.work("0").await;
        assert!(!pids.contains(&later), "a new process took the later call");
        assert_eq!(f.pids("started").len(), 5);
        assert_eq!(f.alive(), 1);
    }

    /// The idle list is last in, first out: the process used last takes the next call.
    #[tokio::test]
    async fn the_most_recently_used_process_is_reused() {
        let f = Fake::new(limits(8, LONG), "");
        // Three calls at once on three processes, which come back in the order a, c, b.
        let order = async {
            f.until("three calls are in flight", |f| {
                f.pids("started").len() == 3
            })
            .await;
            for (back, gate) in ["a", "c", "b"].into_iter().enumerate() {
                f.open(gate);
                f.until("the call is back", |f| f.idle() == back + 1).await;
            }
        };
        let (a, b, c, ()) = tokio::join!(f.gated("a"), f.gated("b"), f.gated("c"), order);
        assert!(a != b && b != c && a != c, "three processes: {a} {b} {c}");
        for _ in 0..3 {
            assert_eq!(f.work("0").await, b, "the one that came back last");
        }
        // Two at once take the two used last: `b`, then `c`.
        let (x, y) = tokio::join!(f.work("0.05"), f.work("0.05"));
        assert_eq!((x, y), (b, c), "not {a}, which came back first");
        assert_eq!(f.pids("started").len(), 3);
    }

    /// Steady work keeps reusing one process, and the others age out meanwhile.
    #[tokio::test]
    async fn the_rest_age_out_while_one_process_works() {
        let f = Fake::new(limits(8, Duration::from_millis(400)), "");
        let three = futures_util::future::join_all((0..3).map(|_| f.work("0.05"))).await;
        assert_eq!(f.pids("started").len(), 3);
        // Whichever came back last takes the next call, and every call after it. Between calls it waits in the idle
        // list with the two that age, and is not the one ended.
        let busy = f.work("0").await;
        let t0 = Instant::now();
        while f.alive() > 1 {
            assert!(t0.elapsed() < Duration::from_secs(5), "the others stay");
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert_eq!(f.work("0").await, busy, "the same process, call after call");
        }
        for pid in three {
            assert_eq!(running(pid), pid == busy, "only the busy one is left");
        }
        assert_eq!(f.work("0").await, busy);
        assert_eq!(f.pids("started").len(), 3, "no new process was needed");
    }

    /// A process that breaks, and a call given up half-way, both free their place: with a limit of one the next
    /// call still gets a process.
    #[tokio::test]
    async fn a_broken_process_frees_its_place() {
        let f = Fake::new(limits(1, LONG), "");
        let first = f.work("0").await;
        let broke = f.pool.call("die", json!({})).await;
        assert!(matches!(broke, Err(PluginError::Io(_))), "{broke:?}");
        assert_eq!(f.alive(), 0);
        let second = f.work("0").await;
        assert_ne!(first, second);

        // The caller stops waiting (a dropped request): the process is killed with the call.
        let gave_up = tokio::time::timeout(Duration::from_millis(50), f.work("2")).await;
        assert!(gave_up.is_err());
        assert_eq!(f.alive(), 0);
        let third = tokio::time::timeout(Duration::from_secs(5), f.work("0"))
            .await
            .expect("the place is free");
        assert_ne!(second, third);
        assert_eq!(f.alive(), 1);
    }

    /// `parallel_starts`: ooz.toml first, then the plugin's own hint in `caps`, then 8.
    #[tokio::test]
    async fn parallel_starts_from_config_then_caps_then_default() {
        let with = |starts: Option<usize>, caps: &str| {
            Fake::new(
                PoolLimits {
                    parallel_starts: starts,
                    ..limits(16, LONG)
                },
                caps,
            )
        };
        let f = with(Some(3), r#""parallel_starts":5"#);
        assert_eq!(f.pool.parallel_starts().await.unwrap(), (3, "ooz.toml"));
        assert!(
            f.pids("started").is_empty(),
            "ooz.toml says: caps is not asked"
        );

        let f = with(None, r#""parallel_starts":5"#);
        assert_eq!(
            f.pool.parallel_starts().await.unwrap(),
            (5, "the plugin's caps")
        );

        let f = with(None, r#""host":"localhost""#);
        assert_eq!(
            f.pool.parallel_starts().await.unwrap(),
            (PARALLEL_STARTS, "the default")
        );
        assert_eq!(PARALLEL_STARTS, 8);

        // A hint that is not a whole number of 1 or more does not count.
        for odd in ["0", "-2", "2.5", "\"many\"", "null"] {
            let f = with(None, &format!(r#""parallel_starts":{odd}"#));
            assert_eq!(
                f.pool.parallel_starts().await.unwrap(),
                (8, "the default"),
                "caps parallel_starts = {odd}"
            );
        }
    }

    /// The number is the one machine starts obey: `create` and `restore` take turns, other calls do not.
    #[tokio::test]
    async fn machine_starts_take_turns() {
        let gate = json!({"gate": "go"});
        let recipe = json!({});
        // Twelve starts at once; `turns` of them are in flight (each on a process of its own) and the rest wait.
        let starts = async |f: &Fake, turns: usize| {
            let calls = async {
                tokio::join!(
                    futures_util::future::join_all(
                        (0..6).map(|_| f.pool.create(&recipe, &gate, None))
                    ),
                    futures_util::future::join_all(
                        (0..6).map(|_| f.pool.restore("snap", 1, &gate, None, true))
                    ),
                )
            };
            let watch = async {
                f.until("the starts are in flight", |f| {
                    f.pids("started").len() == turns
                })
                .await;
                tokio::time::sleep(SETTLE).await;
                assert_eq!(f.pids("started").len(), turns, "the other starts wait");
                f.open("go");
            };
            let ((created, restored), ()) = tokio::join!(calls, watch);
            assert!(created.iter().all(|l| l.is_ok()), "{created:?}");
            assert!(restored.iter().all(|l| l.is_ok()), "{restored:?}");
            assert_eq!(f.pids("started").len(), turns, "never more in flight");
        };
        let with = |parallel_starts: Option<usize>, caps: &str| {
            Fake::new(
                PoolLimits {
                    parallel_starts,
                    ..limits(16, LONG)
                },
                caps,
            )
        };
        // ooz.toml's 2 over the plugin's 5; the plugin's 5 when ooz.toml does not say; else 8.
        starts(&with(Some(2), r#""parallel_starts":5"#), 2).await;
        starts(&with(None, r#""parallel_starts":5"#), 5).await;
        starts(&with(None, ""), 8).await;

        // Calls that start no machine are not held back by the turns.
        let f = with(Some(1), "");
        let four = futures_util::future::join_all((0..4).map(|_| f.gated("go")));
        let watch = async {
            f.until("four calls are in flight", |f| f.pids("started").len() == 4)
                .await;
            f.open("go");
        };
        tokio::join!(four, watch);
    }
}
