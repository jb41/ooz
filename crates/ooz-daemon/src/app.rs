//! Shared state of the daemon: the store, plugin pools, live sessions and their tokens.

use crate::conv::ConvIndex;
use crate::plugin::{PluginError, Pool, PoolLimits};
use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ooz_store::{Store, StoreError};
use ooz_types::{ModelRoute, Record};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::broadcast;

pub struct App {
    pub store: Mutex<Store>,
    pub events: broadcast::Sender<Record>,
    pub pools: Mutex<HashMap<String, Arc<Pool>>>,
    /// Live sessions by session ID.
    pub live: Mutex<HashMap<String, Live>>,
    /// Session tokens: token → session ID. Only live sessions are here; a stopped session's token is gone.
    pub tokens: Mutex<HashMap<String, String>>,
    /// Tokens a live session gave up (a fork of the live agent hands it a new one, because the old one is in the
    /// snapshot): token → (session ID, when). They open nothing; a model call that started before still counts.
    pub retired: Mutex<HashMap<String, (String, Instant)>>,
    /// Pending alarms of sleeping agents: node ID → its `wake` note.
    pub alarms: Mutex<HashMap<String, crate::alarm::Alarm>>,
    /// Messages waiting for agents with a channel: label → its inbox (the doorbell).
    pub inboxes: Mutex<HashMap<String, crate::doorbell::Inbox>>,
    /// Live webhooks by the sha256 of their token.
    pub hooks: Mutex<HashMap<String, crate::webhooks::Hook>>,
    /// Forks of live agents (`ooz-bridge fork`) by ID: their state, for the bridge that waits on one.
    pub forks: Mutex<HashMap<String, Value>>,
    /// Sleeping nodes being woken right now (by an alarm, a message or `ooz run`): one live session per agent.
    pub waking: Mutex<std::collections::HashSet<String>>,
    /// Agents (labels) whose session is being started: claimed before the machine is restored, released once the
    /// session is in `live` (or did not start), so two starts of one agent never overlap.
    pub starting: Mutex<std::collections::HashSet<String>>,
    /// Sessions being started by `run`, `fork` and an agent's fork, not yet in `live` (`ops::reserve`).
    pub reserved: Mutex<usize>,
    pub project_key: String,
    pub proxy_key: String,
    pub http: reqwest::Client,
    pub cfg: DaemonConfig,
}

/// Everything the daemon needs, resolved by `ooz up` from ooz.toml and .env.
pub struct DaemonConfig {
    /// The project store (`.ooz/`).
    pub store: PathBuf,
    /// The binary's build (version, commit, build time) and this process's pid and start time, for `ooz version`.
    pub build: serde_json::Value,
    /// Where the daemon listens, e.g. `127.0.0.1:7777`.
    pub listen: String,
    /// Port the proxy listens on, on this host (Docker machines reach it as host.docker.internal:<port>).
    pub proxy_port: u16,
    /// Proxy health URL, checked before every session.
    pub proxy_health_url: String,
    /// How remote machines reach the daemon and the proxy; else the tunnel URLs in `<store>/tunnel.json`.
    pub public_url: Option<String>,
    pub proxy_public_url: Option<String>,
    /// World plugin command per backend (`docker` → `uv run --script …/ooz-world-docker.py`).
    pub plugins: HashMap<String, Vec<String>>,
    /// Environment for plugin processes (the project's .env).
    pub plugin_env: HashMap<String, String>,
    /// `[backends.NAME]` tables from ooz.toml, sent as `config` with every `restore` (`create` gets the same table in
    /// its recipe), so copies and wakes get the backend's settings too (`timeout_s`, sizes).
    pub backend_config: HashMap<String, Value>,
    /// The limits of each backend's plugin pool, from the daemon's own keys in `[backends.NAME]` (`plugin_processes`,
    /// `plugin_idle`, `parallel_starts`); a backend without an entry gets the defaults.
    pub plugin_limits: HashMap<String, PoolLimits>,
    /// Where `<arch>/ooz-bridge` (static binaries) for machines is; None: machines get none (`OOZ_BRIDGE_DIR=none`,
    /// for tests and plugins under development).
    pub bridge_dir: Option<PathBuf>,
    /// Who the CLI acts as in records (`user:<name>`).
    pub user: String,
    /// `[limits] sessions`: how many sessions may run at once in the project, the live ones and the ones being
    /// started (`ops::reserve`).
    pub max_sessions: usize,
    /// Reads ooz.toml and .env again (plugin commands, environment, backend tables) when a backend is unknown, so a
    /// `[backends.NAME]` added while the daemon runs works without a restart.
    pub reload_plugins: Option<PluginsReload>,
}

/// What the world plugins need from the project, read again: `Config::plugins`, `plugin_env`, `backend_config`,
/// `plugin_limits`.
pub struct PluginsCfg {
    pub plugins: HashMap<String, Vec<String>>,
    pub env: HashMap<String, String>,
    pub configs: HashMap<String, Value>,
    pub limits: HashMap<String, PoolLimits>,
}

pub type PluginsReload = Arc<dyn Fn() -> Option<PluginsCfg> + Send + Sync>;

/// `host:port` of a URL, with the scheme's own port when the URL names none.
pub fn host_port(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let at = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    if at.is_empty() {
        return None;
    }
    let has_port = at
        .rsplit_once(':')
        .is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    Some(if has_port {
        at.to_string()
    } else {
        format!("{at}:{}", if scheme == "https" { 443 } else { 80 })
    })
}

/// Limits of one session.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Limits {
    /// Model spend in USD.
    #[serde(default = "default_budget")]
    pub budget: f64,
    /// Wall time in seconds.
    #[serde(default = "default_timeout")]
    pub timeout_s: u64,
    /// Model calls.
    #[serde(default = "default_calls")]
    pub calls: u64,
    /// Started with `--no-budget`: spend does not stop the session (the call limit and the wall time still do).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_budget: bool,
}

impl Limits {
    /// Whether the session has used up what it may spend or call.
    pub fn spent(&self, usd: f64, calls: u64) -> bool {
        (!self.no_budget && usd >= self.budget) || calls >= self.calls
    }
}

fn default_budget() -> f64 {
    0.50
}
fn default_timeout() -> u64 {
    1800
}
fn default_calls() -> u64 {
    300
}
impl Default for Limits {
    fn default() -> Limits {
        Limits {
            budget: default_budget(),
            timeout_s: default_timeout(),
            calls: default_calls(),
            no_budget: false,
        }
    }
}

pub struct Live {
    pub node: String,
    pub backend: String,
    pub sandbox: String,
    pub token: String,
    pub model: ModelRoute,
    pub limits: Limits,
    pub started: Instant,
    pub conv: ConvIndex,
    pub spent_usd: f64,
    pub calls: u64,
    pub status: String,
    pub stop_requested: bool,
    /// `ooz sleep`: end with the machine's memory frozen too (stop reason `sleep`).
    pub sleep_requested: bool,
    /// Whether the harness reaches the model through the relay (a woken process needs it for the new token).
    pub relay: bool,
    /// Model calls in flight, as the proxy reports them (an end may arrive before its start, hence signed).
    pub inflight: i64,
    /// The last sign of work: the session's start or wake, or a model call starting or ending.
    pub last_activity: Instant,
    /// The time the agent asked to wake at (`ooz-bridge sleep --until`), for the alarm when it sleeps.
    pub wake_at: Option<chrono::DateTime<chrono::Utc>>,
    /// `ooz-bridge deliver` runs in the machine: a message is being handed to the harness (not quiet).
    pub delivering: u32,
    /// The harness process the daemon watches (set when watching starts).
    pub proc: Option<String>,
    /// The harness's command ends with `ooz-bridge exited`: the machine reports the harness's end, so the watch loop
    /// asks the plugin about the process only now and then (`ops::POLL_FALLBACK`) instead of at every tick.
    pub reports_exit: bool,
    /// The exit code such a report named, until the watch loop takes it and confirms it with `proc_status`.
    pub exit_reported: Option<i64>,
    /// Ends the watch loop's wait between two ticks: a report came.
    pub nudge: Arc<tokio::sync::Notify>,
    /// `ooz-bridge cat` calls in the last minute, and whether one runs now.
    pub reads: Vec<Instant>,
    pub reading: bool,
    pub agent: Option<String>,
    pub posts: Vec<Instant>,
    /// `ooz run --rm`: the end destroys the machine without a freeze, and the session never sleeps.
    pub rm: bool,
    /// The session's world has no internet (`internet = false` in its recipe). The proxy hears it with the token
    /// and leaves out of the session's calls what would make the provider use the internet for it.
    pub no_internet: bool,
    /// Set when the session's end could not freeze the machine: the machine is kept and the end waits here until
    /// `ooz stop` (or the next daemon start) freezes it.
    pub pending: Option<crate::ops::PendingStop>,
}

impl App {
    /// Append one record and announce it on the stream.
    pub fn append(&self, rec: Record) -> Result<Record, ApiError> {
        let mut st = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let r = st.append(rec)?.clone();
        drop(st);
        let _ = self.events.send(r.clone());
        Ok(r)
    }

    pub fn blob_put(&self, bytes: &[u8]) -> Result<String, ApiError> {
        Ok(self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .blob_put(bytes)?)
    }

    /// The plugin pool of a backend, from the commands `ooz up` resolved.
    pub fn pool(&self, backend: &str) -> Result<Arc<Pool>, ApiError> {
        let mut pools = self.pools.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pools.get(backend) {
            return Ok(p.clone());
        }
        let mut env = self.cfg.plugin_env.clone();
        let mut config = self.cfg.backend_config.get(backend).cloned();
        let mut limits = self.cfg.plugin_limits.get(backend).cloned();
        let mut known: Vec<String> = self.cfg.plugins.keys().cloned().collect();
        let cmd = match self.cfg.plugins.get(backend).cloned() {
            Some(c) => Some(c),
            // Not known at start: maybe added to ooz.toml since.
            None => self
                .cfg
                .reload_plugins
                .as_ref()
                .and_then(|r| r())
                .and_then(|again| {
                    known = again.plugins.keys().cloned().collect();
                    env = again.env;
                    config = again.configs.get(backend).cloned();
                    limits = again.limits.get(backend).cloned();
                    again.plugins.get(backend).cloned()
                }),
        };
        let cmd = cmd.ok_or_else(|| {
            known.sort();
            ApiError::invalid(format!(
                "no world plugin for backend {backend:?} (known: {}); add [backends.{backend}] command to ooz.toml\n\
                 → ooz help backends",
                known.join(", ")
            ))
        })?;
        // Plugin commands from ooz.toml run in the project directory, so relative paths mean the same as in ooz.toml.
        let p = Arc::new(Pool::new(
            backend,
            cmd,
            env,
            config.unwrap_or_else(|| json!({})),
            self.cfg.store.parent().map(PathBuf::from),
            limits.unwrap_or_default(),
        ));
        pools.insert(backend.to_string(), p.clone());
        Ok(p)
    }

    /// Addresses a machine of this backend uses to reach the daemon and the proxy. Machines that run on this computer
    /// reach it at the name their plugin gives in `caps.host` (Docker: host.docker.internal); remote worlds use the
    /// public addresses.
    pub async fn machine_urls(&self, backend: &str) -> Result<(String, String), ApiError> {
        Ok(match self.local_host(backend).await? {
            Some(host) => (
                format!("http://{host}:{}", self.daemon_port()),
                format!("http://{host}:{}/v1", self.cfg.proxy_port),
            ),
            None => self.public_urls(),
        })
    }

    /// The name machines of this backend use for this computer when they run on it (`caps.host`, from its plugin);
    /// None for a remote world.
    async fn local_host(&self, backend: &str) -> Result<Option<String>, ApiError> {
        let caps = self.pool(backend)?.caps().await?;
        Ok(caps["host"]
            .as_str()
            .filter(|h| !h.is_empty())
            .map(String::from))
    }

    fn daemon_port(&self) -> &str {
        self.cfg.listen.rsplit(':').next().unwrap_or("7777")
    }

    /// The daemon's and the proxy's addresses as machines of this backend use them, as `host:port`: what a plugin
    /// gets as `reach` with `create` and `restore`.
    async fn ooz_addresses(&self, backend: &str) -> Result<Vec<String>, ApiError> {
        let (daemon, proxy) = self.machine_urls(backend).await?;
        let mut reach = Vec::new();
        for url in [daemon, proxy] {
            let at = host_port(&url).ok_or_else(|| {
                ApiError::internal(format!("no host in the address machines get: {url}"))
            })?;
            if !reach.contains(&at) {
                reach.push(at);
            }
        }
        Ok(reach)
    }

    /// `reach` for a machine with internet. A backend whose machines run on this computer (`caps.host`) gets the
    /// two addresses, because its plugin may have to make them reachable: on Linux a container does not reach the
    /// `127.0.0.1` the daemon and the proxy listen on, and the Docker plugin passes the two ports on. A remote
    /// backend gets none: its machines use the public addresses, which they reach by themselves.
    pub async fn reach(&self, backend: &str) -> Result<Option<Vec<String>>, ApiError> {
        Ok(match self.local_host(backend).await? {
            Some(_) => Some(self.ooz_addresses(backend).await?),
            None => None,
        })
    }

    /// `reach` for a machine of a world without internet (`internet = false` in its recipe): the only addresses it
    /// may reach, on any backend. A backend whose plugin cannot start such machines (no `no_internet` in its
    /// `caps`) is refused here, so a world that says "no internet" never runs with it.
    pub async fn no_internet(&self, backend: &str) -> Result<Vec<String>, ApiError> {
        let caps = self.pool(backend)?.caps().await?;
        if caps["no_internet"] != true {
            return Err(ApiError::new(
                StatusCode::NOT_IMPLEMENTED,
                "unsupported",
                format!(
                    "the backend {backend} cannot start machines without internet (its plugin's caps have no \
                     `no_internet`), and the recipe says internet = false: use a backend that can (docker), or \
                     leave the key out\n→ ooz help backends"
                ),
            ));
        }
        self.ooz_addresses(backend).await
    }

    /// The quick tunnels `ooz up` opened (`<store>/tunnel.json`), read at every call so a new tunnel needs no restart.
    fn tunnel(&self) -> Value {
        std::fs::read_to_string(self.cfg.store.join("tunnel.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
    }

    /// The daemon's and the proxy's public addresses: the configured public URLs, else the tunnel URLs, else this
    /// computer's loopback.
    pub fn public_urls(&self) -> (String, String) {
        let port = self.daemon_port();
        let tunnel = self.tunnel();
        let daemon = self
            .cfg
            .public_url
            .clone()
            .or_else(|| tunnel["daemon"].as_str().map(String::from))
            .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
        let proxy = self
            .cfg
            .proxy_public_url
            .clone()
            .or_else(|| tunnel["proxy"].as_str().map(String::from))
            .unwrap_or_else(|| format!("http://127.0.0.1:{}/v1", self.cfg.proxy_port));
        (
            daemon.trim_end_matches('/').to_string(),
            proxy.trim_end_matches('/').to_string(),
        )
    }

    /// Fails fast when the proxy is down: a session without it would only collect connection errors.
    pub async fn check_proxy_up(&self) -> Result<(), ApiError> {
        let url = &self.cfg.proxy_health_url;
        match self.http.get(url).send().await {
            Ok(r) if r.status().is_success() => Ok(()),
            Ok(r) => Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "proxy_unreachable",
                format!("the ooz proxy at {url} answered {}", r.status()),
            )),
            Err(e) => Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "proxy_unreachable",
                format!(
                    "the ooz proxy is not reachable at {url} ({e}); start it with `ooz up` or `ooz up proxy`\n→ ooz help up"
                ),
            )),
        }
    }

    /// Machines on a remote backend reach the daemon and the proxy only at public addresses: see `reachable`.
    pub async fn check_reachable(&self, backend: &str) -> Result<(), ApiError> {
        if self.local_host(backend).await?.is_some() {
            return Ok(());
        }
        reachable(
            backend,
            self.cfg.public_url.is_some(),
            self.cfg.proxy_public_url.is_some(),
            &self.tunnel(),
        )
    }

    pub fn check_project(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        match bearer(headers) {
            Some(k) if k == self.project_key => Ok(()),
            _ => Err(ApiError::unauthorized()),
        }
    }

    pub fn check_proxy(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        match bearer(headers) {
            Some(k) if k == self.proxy_key => Ok(()),
            _ => Err(ApiError::unauthorized()),
        }
    }

    /// The session a token belongs to now, or belonged to until it was retired (for what was under way then: a model
    /// call the proxy reports at its end, a bridge waiting on its fork).
    pub fn session_of_token(&self, tok: &str, retired_too: bool) -> Option<String> {
        if let Some(s) = self
            .tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(tok)
        {
            return Some(s.clone());
        }
        if !retired_too {
            return None;
        }
        self.retired
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(tok)
            .map(|(s, _)| s.clone())
    }

    /// A live session's old token stops opening anything; kept an hour for calls under way.
    pub fn retire_token(&self, tok: String, sid: &str) {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&tok);
        let mut r = self.retired.lock().unwrap_or_else(|e| e.into_inner());
        r.retain(|_, (_, at)| at.elapsed() < std::time::Duration::from_secs(3600));
        r.insert(tok, (sid.to_string(), Instant::now()));
    }

    /// The live session behind a session token.
    pub fn session_of(&self, headers: &HeaderMap) -> Result<String, ApiError> {
        let tok = bearer(headers).ok_or_else(ApiError::unauthorized)?;
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(tok)
            .cloned()
            .ok_or_else(ApiError::unauthorized)
    }
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
}

pub fn new_secret(prefix: &str) -> String {
    let bytes: [u8; 24] = rand::random();
    format!("{prefix}{}", hex::encode(bytes))
}

/// Short public fingerprint of a secret, safe to store and log.
pub fn fingerprint(secret: &str) -> String {
    hex::encode(&Sha256::digest(secret.as_bytes())[..6])
}

// ---------- errors ----------

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
        ApiError {
            status,
            code,
            message: message.into(),
        }
    }
    pub fn invalid(m: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, "invalid", m)
    }
    pub fn not_found(m: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, "not_found", m)
    }
    pub fn unauthorized() -> ApiError {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or wrong key",
        )
    }
    pub fn internal(m: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", m)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({"error": {"code": self.code, "message": self.message}})),
        )
            .into_response()
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> ApiError {
        match e {
            StoreError::Missing { .. } => ApiError::not_found(e.to_string()),
            StoreError::Duplicate(_) => {
                ApiError::new(StatusCode::CONFLICT, "conflict", e.to_string())
            }
            StoreError::BadSha(_) => ApiError::invalid(e.to_string()),
            _ => ApiError::internal(e.to_string()),
        }
    }
}

/// Whether remote machines can reach the daemon and the proxy, from the public URLs ooz.toml gives (`daemon_url`,
/// `proxy_url`) and the quick tunnels `ooz up` opened. Without an address a machine would get this computer's
/// loopback, its own; and a quick tunnel takes one to three minutes to appear in DNS (`ready: false` in tunnel.json).
/// Either way it would reach neither, so none is started.
fn reachable(
    backend: &str,
    daemon_url: bool,
    proxy_url: bool,
    tunnel: &Value,
) -> Result<(), ApiError> {
    if (!daemon_url && tunnel["daemon"].is_null()) || (!proxy_url && tunnel["proxy"].is_null()) {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "proxy_unreachable",
            format!(
                "{backend} machines run elsewhere (its plugin gives no `host` in caps), so they reach this daemon and \
                 its proxy only at public addresses, and there are none: run `ooz up --tunnel` (Cloudflare quick \
                 tunnels, needs cloudflared), or give [daemon] public_url and [proxy] public_url in ooz.toml\n\
                 → ooz help backends"
            ),
        ));
    }
    if !daemon_url && tunnel["ready"] == false {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "proxy_unreachable",
            format!(
                "{backend} machines cannot reach this daemon yet: its quick tunnel ({}) is not in DNS yet, which \
                 takes 1-3 minutes after `ooz up`; try again in a minute (`ooz up -d` waits for it), or give \
                 [daemon] public_url and [proxy] public_url in ooz.toml\n→ ooz help up",
                tunnel["daemon"].as_str().unwrap_or("?")
            ),
        ));
    }
    Ok(())
}

impl From<PluginError> for ApiError {
    fn from(e: PluginError) -> ApiError {
        match &e {
            PluginError::Rpc { code, .. } if *code == crate::plugin::NOT_FOUND => {
                ApiError::not_found(e.to_string())
            }
            PluginError::Rpc { code, .. } if *code == crate::plugin::UNSUPPORTED => {
                ApiError::new(StatusCode::NOT_IMPLEMENTED, "unsupported", e.to_string())
            }
            _ => ApiError::new(StatusCode::BAD_GATEWAY, "provider_error", e.to_string()),
        }
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> ApiError {
        ApiError::invalid(e.to_string())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Replace `${NAME}` with the value of NAME, only for names in `vars`; any other `${…}` stays as it is.
pub fn render(template: &str, vars: &serde_json::Map<String, Value>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        if let Some(v) = v.as_str() {
            out = out.replace(&format!("${{{k}}}"), v);
        }
    }
    out
}

pub fn obj(v: Value) -> ooz_types::Data {
    match v {
        Value::Object(m) => m,
        _ => ooz_types::Data::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses a machine without internet may reach are the `host:port` of the URLs it gets: a local
    /// backend's name with the daemon's and the proxy's ports, a public address with its scheme's port.
    #[test]
    fn host_and_port_of_the_addresses_machines_get() {
        for (url, at) in [
            (
                "http://host.docker.internal:7777",
                Some("host.docker.internal:7777"),
            ),
            (
                "http://host.docker.internal:7778/v1",
                Some("host.docker.internal:7778"),
            ),
            ("https://ooz.example.com", Some("ooz.example.com:443")),
            (
                "https://ab-cd.trycloudflare.com/v1",
                Some("ab-cd.trycloudflare.com:443"),
            ),
            ("http://10.0.0.5/v1", Some("10.0.0.5:80")),
            ("http://[::1]:7777/v1", Some("[::1]:7777")),
            ("http://[::1]/v1", Some("[::1]:80")),
            ("host.docker.internal:7777", None),
            ("http:///v1", None),
        ] {
            assert_eq!(host_port(url).as_deref(), at, "{url}");
        }
    }

    /// Remote machines start only with an address for both the daemon and the proxy, and not while a quick tunnel is
    /// on its way to DNS.
    #[test]
    fn remote_machines_need_public_addresses() {
        let none = Value::Null;
        let e = reachable("e2b", false, false, &none).unwrap_err();
        assert!(
            e.message.contains("ooz up --tunnel") && e.message.ends_with("→ ooz help backends"),
            "{}",
            e.message
        );
        assert!(
            reachable("e2b", true, false, &none).is_err(),
            "no proxy address"
        );
        assert!(reachable("e2b", true, true, &none).is_ok());
        let opening = json!({"daemon": "https://a.trycloudflare.com", "proxy": "https://b.trycloudflare.com/v1", "ready": false});
        assert!(
            reachable("e2b", false, false, &opening)
                .unwrap_err()
                .message
                .contains("not in DNS yet")
        );
        assert!(
            reachable("e2b", true, true, &opening).is_ok(),
            "the configured URLs win"
        );
        let ready = json!({"daemon": "https://a.trycloudflare.com", "proxy": "https://b.trycloudflare.com/v1", "ready": true});
        assert!(reachable("e2b", false, false, &ready).is_ok());
    }
}
