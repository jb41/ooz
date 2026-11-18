//! ooz-proxy: the only place real model keys live.
//!
//! A machine calls it with its session token as the API key. The proxy asks oozd what the token may do
//! (`GET /v1/tokens/{token}`: route, budget), forwards the call upstream with the real key, streams the answer back,
//! and reports the full request and the assembled response to oozd (`POST /v1/calls`), which turns them into entries.
//!
//!     ooz-proxy --store .ooz --listen 127.0.0.1:7778

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use clap::Parser;
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(about = "ooz model proxy")]
struct Args {
    /// Project store (to find oozd's address and the proxy key).
    #[arg(long, default_value = ".ooz")]
    store: PathBuf,
    /// Listen on all interfaces only when machines must reach it without a tunnel.
    #[arg(long, default_value = "127.0.0.1:7778")]
    listen: String,
    /// .env with upstream keys (OPENROUTER_API_KEY, …).
    #[arg(long, default_value = ".env")]
    env_file: PathBuf,
}

struct Proxy {
    http: reqwest::Client,
    oozd: String,
    key: String,
    dotenv: HashMap<String, String>,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
}

fn err(status: StatusCode, kind: &str, msg: &str) -> Response {
    (
        status,
        axum::Json(json!({"error": {"message": msg, "type": kind, "code": status.as_u16()}})),
    )
        .into_response()
}

fn token_of(h: &HeaderMap) -> Option<String> {
    h.get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| h.get("x-api-key").and_then(|v| v.to_str().ok()))
        .map(|s| s.trim().to_string())
}

impl Proxy {
    /// What a token may do, cached for 2 s (budget checks are allowed to be slightly stale).
    async fn info(&self, token: &str) -> Result<Value, Response> {
        if let Some((t, v)) = self
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(token)
            && t.elapsed() < Duration::from_secs(2)
        {
            return Ok(v.clone());
        }
        let resp = self
            .http
            .get(format!("{}/v1/tokens/{token}", self.oozd))
            .bearer_auth(&self.key)
            .send()
            .await
            .map_err(|e| err(StatusCode::BAD_GATEWAY, "ooz_unreachable", &e.to_string()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(err(
                StatusCode::UNAUTHORIZED,
                "invalid_api_key",
                "unknown or expired session token",
            ));
        }
        if !resp.status().is_success() {
            return Err(err(
                StatusCode::BAD_GATEWAY,
                "ooz_error",
                &format!("oozd answered {}", resp.status()),
            ));
        }
        let v: Value = resp
            .json()
            .await
            .map_err(|e| err(StatusCode::BAD_GATEWAY, "ooz_error", &e.to_string()))?;
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token.to_string(), (Instant::now(), v.clone()));
        Ok(v)
    }

    async fn report(
        &self,
        session: String,
        token: String,
        request: Value,
        response: Value,
        meta: Value,
    ) {
        let u = &response["usage"];
        let tools = response
            .pointer("/message/tool_calls")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        tracing::info!(
            "session {}: {} via {} | {} msgs in, {} tok in ({} cached), {} tok out, {} tool call(s), finish {} | ${} | ttft {} ms, total {} ms",
            session
                .chars()
                .skip(session.len().saturating_sub(6))
                .collect::<String>(),
            response["model"].as_str().unwrap_or("?"),
            response["provider"].as_str().unwrap_or("?"),
            request["messages"].as_array().map(Vec::len).unwrap_or(0),
            u["prompt_tokens"],
            u.pointer("/prompt_tokens_details/cached_tokens")
                .cloned()
                .unwrap_or(json!(0)),
            u["completion_tokens"],
            tools,
            response["finish_reason"].as_str().unwrap_or("?"),
            u.get("cost")
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".into()),
            meta["ttft_ms"],
            meta["latency_ms"],
        );
        let body = json!({"token": token, "request": request, "response": response, "meta": meta});
        match self
            .http
            .post(format!("{}/v1/calls", self.oozd))
            .bearer_auth(&self.key)
            .json(&body)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => {
                // The next budget check should see this call's cost.
                self.cache
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&token);
            }
            Ok(r) => tracing::warn!("oozd rejected a call record: {}", r.status()),
            Err(e) => tracing::warn!("cannot report call: {e}"),
        }
    }
}

type S = State<Arc<Proxy>>;

async fn models(State(p): S, h: HeaderMap) -> Response {
    let Some(tok) = token_of(&h) else {
        return err(StatusCode::UNAUTHORIZED, "invalid_api_key", "missing token");
    };
    match p.info(&tok).await {
        Ok(info) => axum::Json(json!({"object": "list", "data": [{"id": info["model"]["name"], "object": "model", "owned_by": "ooz"}]})).into_response(),
        Err(r) => r,
    }
}

async fn chat(State(p): S, h: HeaderMap, body: Bytes) -> Response {
    let Some(tok) = token_of(&h) else {
        return err(StatusCode::UNAUTHORIZED, "invalid_api_key", "missing token");
    };
    let info = match p.info(&tok).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    if info["active"] != json!(true) {
        return err(
            StatusCode::PAYMENT_REQUIRED,
            "budget_exceeded",
            "session budget or call limit reached",
        );
    }
    let mut req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &e.to_string(),
            );
        }
    };
    let route = &info["model"];
    let upstream = route["url"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    req["model"] = route["name"].clone();
    if let (Some(o), Some(s)) = (
        req.as_object_mut(),
        route.get("sampling").and_then(Value::as_object),
    ) {
        for (k, v) in s {
            o.entry(k.clone()).or_insert(v.clone());
        }
    }
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    if stream {
        req["stream_options"]["include_usage"] = json!(true);
    }
    if upstream.contains("openrouter.ai") {
        req["usage"] = json!({"include": true});
    }
    let key_env = route["key_env"].as_str().unwrap_or("");
    let key = ooz_types::local::var(&p.dotenv, key_env).unwrap_or_default();
    if key.is_empty()
        && !upstream.starts_with("http://127.0.0.1")
        && !upstream.starts_with("http://localhost")
    {
        // 401, not 5xx: harnesses retry server errors for minutes, but stop at once on an auth error.
        return err(
            StatusCode::UNAUTHORIZED,
            "upstream_key_missing",
            &format!("{key_env} is not set on the proxy"),
        );
    }
    let t0 = Instant::now();
    let resp = match p
        .http
        .post(format!("{upstream}/chat/completions"))
        .bearer_auth(if key.is_empty() { "none" } else { &key })
        .json(&req)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return err(
                StatusCode::BAD_GATEWAY,
                "upstream_unreachable",
                &e.to_string(),
            );
        }
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        tracing::warn!(session = %info["session"], "upstream {status}: {}", text.chars().take(300).collect::<String>());
        return (status, [(header::CONTENT_TYPE, "application/json")], text).into_response();
    }
    let session = info["session"].as_str().unwrap_or("").to_string();
    if !stream {
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => return err(StatusCode::BAD_GATEWAY, "upstream_error", &e.to_string()),
        };
        if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
            let response = json!({
                "message": v.pointer("/choices/0/message").cloned().unwrap_or(json!({"role": "assistant", "content": ""})),
                "finish_reason": v.pointer("/choices/0/finish_reason"),
                "usage": v.get("usage"), "model": v.get("model"), "provider": v.get("provider"), "id": v.get("id"),
            });
            let meta = json!({"latency_ms": t0.elapsed().as_millis() as u64, "stream": false});
            let p2 = p.clone();
            tokio::spawn(async move { p2.report(session, tok, req, response, meta).await });
        }
        return (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
    }
    // Streaming: pass bytes through as they come, assemble the message on the side, report at the end.
    let state = StreamState {
        up: Box::pin(resp.bytes_stream()),
        acc: Acc::default(),
        t0,
        ttft: None,
        fin: Some((p.clone(), session, tok, req)),
    };
    let out = futures_util::stream::unfold(state, |mut st| async move {
        match st.up.next().await {
            Some(Ok(chunk)) => {
                if st.ttft.is_none() {
                    st.ttft = Some(st.t0.elapsed().as_millis() as u64);
                }
                st.acc.feed(&chunk);
                Some((Ok::<Bytes, std::io::Error>(chunk), st))
            }
            Some(Err(e)) => {
                tracing::warn!("upstream stream broke: {e}");
                st.finish(Some(e.to_string()));
                None
            }
            None => {
                st.finish(None);
                None
            }
        }
    });
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(out))
        .unwrap_or_else(|_| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "response build",
            )
        })
}

type ByteStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Bytes>> + Send>>;

struct StreamState {
    up: ByteStream,
    acc: Acc,
    t0: Instant,
    ttft: Option<u64>,
    fin: Option<(Arc<Proxy>, String, String, Value)>,
}

impl StreamState {
    fn finish(&mut self, broken: Option<String>) {
        if let Some((p, session, tok, req)) = self.fin.take() {
            let response = self.acc.response();
            let meta = json!({"latency_ms": self.t0.elapsed().as_millis() as u64, "ttft_ms": self.ttft, "stream": true, "broken": broken});
            tokio::spawn(async move { p.report(session, tok, req, response, meta).await });
        }
    }
}

/// Assembles one assistant message from Chat Completions stream chunks.
#[derive(Default)]
struct Acc {
    buf: String,
    content: String,
    reasoning: String,
    tools: BTreeMap<u64, (String, String, String)>,
    usage: Value,
    model: Value,
    provider: Value,
    id: Value,
    finish: Value,
}

impl Acc {
    fn feed(&mut self, chunk: &[u8]) {
        self.buf.push_str(&String::from_utf8_lossy(chunk));
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            let Some(d) = line.trim().strip_prefix("data:") else {
                continue;
            };
            let d = d.trim();
            if d == "[DONE]" || d.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(d) {
                self.apply(&v);
            }
        }
    }

    fn apply(&mut self, v: &Value) {
        for (k, slot) in [
            ("id", &mut self.id),
            ("model", &mut self.model),
            ("provider", &mut self.provider),
        ] {
            if let Some(x) = v.get(k).filter(|x| !x.is_null()) {
                *slot = x.clone();
            }
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            self.usage = u.clone();
        }
        let Some(choice) = v.pointer("/choices/0") else {
            return;
        };
        if let Some(f) = choice.get("finish_reason").filter(|f| !f.is_null()) {
            self.finish = f.clone();
        }
        let Some(d) = choice.get("delta") else { return };
        if let Some(c) = d.get("content").and_then(Value::as_str) {
            self.content.push_str(c);
        }
        for k in ["reasoning", "reasoning_content"] {
            if let Some(r) = d.get(k).and_then(Value::as_str) {
                self.reasoning.push_str(r);
            }
        }
        for tc in d
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0);
            let e = self.tools.entry(idx).or_default();
            if let Some(id) = tc.get("id").and_then(Value::as_str) {
                e.0 = id.to_string();
            }
            if let Some(n) = tc.pointer("/function/name").and_then(Value::as_str) {
                e.1.push_str(n);
            }
            if let Some(a) = tc.pointer("/function/arguments").and_then(Value::as_str) {
                e.2.push_str(a);
            }
        }
    }

    fn response(&self) -> Value {
        let mut m = Map::new();
        m.insert("role".into(), json!("assistant"));
        m.insert(
            "content".into(),
            if self.content.is_empty() && !self.tools.is_empty() {
                Value::Null
            } else {
                json!(self.content)
            },
        );
        if !self.reasoning.is_empty() {
            m.insert("reasoning".into(), json!(self.reasoning));
        }
        if !self.tools.is_empty() {
            let calls: Vec<Value> = self.tools.values().map(|(id, n, a)| json!({"id": id, "type": "function", "function": {"name": n, "arguments": a}})).collect();
            m.insert("tool_calls".into(), Value::Array(calls));
        }
        json!({"message": m, "finish_reason": self.finish, "usage": self.usage, "model": self.model, "provider": self.provider, "id": self.id})
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "ooz_proxy=info".into()),
        )
        .init();
    let args = Args::parse();
    let dotenv = ooz_types::local::read_dotenv(&args.env_file);
    let oozd = ooz_types::local::var(&dotenv, "OOZ_URL")
        .or_else(|| ooz_types::local::read_addr(&args.store))
        .ok_or_else(|| anyhow::anyhow!("no oozd address: start oozd first or set OOZ_URL"))?;
    let key = ooz_types::local::var(&dotenv, "OOZ_PROXY_KEY")
        .or_else(|| ooz_types::local::read_key(&args.store, "proxy"))
        .ok_or_else(|| anyhow::anyhow!("no proxy key: start oozd first (it writes .ooz/keys/proxy.key) or set OOZ_PROXY_KEY"))?;
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let p = Arc::new(Proxy {
        http,
        oozd: oozd.trim_end_matches('/').to_string(),
        key,
        dotenv,
        cache: Mutex::new(HashMap::new()),
    });
    let app = Router::new()
        .route("/v1/chat/completions", post(chat))
        .route("/chat/completions", post(chat))
        .route("/v1/models", get(models))
        .route("/health", get(|| async { "ok" }))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(p);
    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    tracing::info!(
        "ooz-proxy on http://{}, oozd {oozd}",
        listener.local_addr()?
    );
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_streamed_text_reasoning_tools_and_usage() {
        let mut a = Acc::default();
        let chunks = [
            r#"data: {"id":"g1","model":"m","provider":"P","choices":[{"delta":{"role":"assistant","reasoning":"think "}}]}"#,
            "\n\n",
            r#"data: {"choices":[{"delta":{"reasoning":"more","content":"Hel"}}]}"#,
            "\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","function":{"name":"ba","arguments":"{\"c"}}]}}]}"#,
            "\n",
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"sh","arguments":"\":1}"}}]},"finish_reason":"tool_calls"}]}"#,
            "\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2,\"cost\":0.0001}}\n\ndata: [DONE]\n\n",
        ];
        // Split one chunk mid-line to test buffering.
        let joined: String = chunks.concat();
        let (x, y) = joined.split_at(37);
        a.feed(x.as_bytes());
        a.feed(y.as_bytes());
        let r = a.response();
        assert_eq!(r["message"]["content"], "Hello");
        assert_eq!(r["message"]["reasoning"], "think more");
        assert_eq!(r["message"]["tool_calls"][0]["function"]["name"], "bash");
        assert_eq!(
            r["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"c\":1}"
        );
        assert_eq!(r["usage"]["cost"], 0.0001);
        assert_eq!(r["finish_reason"], "tool_calls");
        assert_eq!(r["provider"], "P");
    }
}
