//! Shared state of oozd: the store, plugin pools, live sessions and their tokens.

use crate::conv::ConvIndex;
use crate::plugin::{PluginError, Pool};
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
    pub project_key: String,
    pub proxy_key: String,
    pub user: String,
    pub cfg: Config,
}

pub struct Config {
    pub dotenv: HashMap<String, String>,
    pub store: PathBuf,
    pub repo: PathBuf,
    pub listen_port: u16,
    pub proxy_port: u16,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Limits {
    /// Model spend in USD per session.
    #[serde(default = "default_usd")]
    pub usd: f64,
    /// Wall time of one session in seconds.
    #[serde(default = "default_wall")]
    pub wall_s: u64,
    /// Model calls per session.
    #[serde(default = "default_calls")]
    pub calls: u64,
}
fn default_usd() -> f64 {
    0.50
}
fn default_wall() -> u64 {
    1800
}
fn default_calls() -> u64 {
    300
}
impl Limits {
    pub fn standard() -> Limits {
        Limits {
            usd: default_usd(),
            wall_s: default_wall(),
            calls: default_calls(),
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
    pub agent: Option<String>,
    pub posts: Vec<Instant>,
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

    /// The plugin pool of a backend: `OOZ_WORLD_<BACKEND>` (a shell command line) or the plugin in this repo.
    pub fn pool(&self, backend: &str) -> Result<Arc<Pool>, ApiError> {
        let mut pools = self.pools.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = pools.get(backend) {
            return Ok(p.clone());
        }
        if !backend
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
            || backend.is_empty()
        {
            return Err(ApiError::invalid(format!("bad backend name: {backend}")));
        }
        let var = format!("OOZ_WORLD_{}", backend.to_uppercase().replace('-', "_"));
        let cmd: Vec<String> = match ooz_types::local::var(&self.cfg.dotenv, &var) {
            Some(line) => line.split_whitespace().map(String::from).collect(),
            None => {
                let script = self
                    .cfg
                    .repo
                    .join("plugins")
                    .join(format!("ooz-world-{backend}"))
                    .join(format!("ooz-world-{backend}.py"));
                if !script.exists() {
                    return Err(ApiError::invalid(format!(
                        "no plugin for backend {backend} (set {var})"
                    )));
                }
                vec![
                    "uv".into(),
                    "run".into(),
                    "-q".into(),
                    "--script".into(),
                    script.to_string_lossy().into_owned(),
                ]
            }
        };
        let p = Arc::new(Pool::new(backend, cmd, self.cfg.dotenv.clone()));
        pools.insert(backend.to_string(), p.clone());
        Ok(p)
    }

    /// Addresses a machine of this backend uses to reach oozd and ooz-proxy. Docker machines reach the Mac directly;
    /// remote worlds use OOZ_PUBLIC_URL / OOZ_PROXY_PUBLIC_URL, else the tunnel URLs in <store>/tunnel.json
    /// (scripts/tunnel.sh), read at every session start so a new tunnel needs no restart.
    pub fn public_urls(&self, backend: &str) -> (String, String) {
        if backend == "docker" {
            return (
                format!("http://host.docker.internal:{}", self.cfg.listen_port),
                format!("http://host.docker.internal:{}/v1", self.cfg.proxy_port),
            );
        }
        let tunnel: serde_json::Value = std::fs::read_to_string(self.cfg.store.join("tunnel.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let oozd = ooz_types::local::var(&self.cfg.dotenv, "OOZ_PUBLIC_URL")
            .or_else(|| tunnel["oozd"].as_str().map(String::from))
            .unwrap_or_else(|| format!("http://127.0.0.1:{}", self.cfg.listen_port));
        let proxy = ooz_types::local::var(&self.cfg.dotenv, "OOZ_PROXY_PUBLIC_URL")
            .or_else(|| tunnel["proxy"].as_str().map(String::from))
            .unwrap_or_else(|| format!("http://127.0.0.1:{}/v1", self.cfg.proxy_port));
        (
            oozd.trim_end_matches('/').to_string(),
            proxy.trim_end_matches('/').to_string(),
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

/// Fill `{a.b}` placeholders from a flat map; unknown placeholders stay as they are.
pub fn render(template: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

pub fn obj(v: Value) -> ooz_types::Data {
    match v {
        Value::Object(m) => m,
        _ => ooz_types::Data::new(),
    }
}
