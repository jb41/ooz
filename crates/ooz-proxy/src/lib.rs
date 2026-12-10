//! The ooz model proxy: the only place real model keys are used. Started by `ooz up` (or `ooz up proxy`).
//!
//! A machine calls it with its session token as the API key. The proxy asks the daemon what the token may do
//! (`GET /v1/tokens/{token}`: route, budget), forwards the call upstream with the real key, streams the answer back,
//! and reports the full request and the assembled response to the daemon (`POST /v1/calls`), which turns them into
//! entries.

pub mod anthropic;
pub mod no_internet;
pub mod responses;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// USD per 1M tokens for one model (`[prices]` in ooz.toml), used when a response does not report its cost.
#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// Input tokens the provider served from its cache [default: input].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<f64>,
    /// Input tokens written to the provider's cache (Anthropic reports them) [default: 1.25 x input, Anthropic's price
    /// for its 5-minute cache].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

/// What the proxy reads from the project at start and again when something is missing: upstream keys (the env file;
/// the process environment wins) and prices by `provider/model`.
#[derive(Default, Clone)]
pub struct Runtime {
    pub env: HashMap<String, String>,
    pub prices: HashMap<String, Price>,
}

/// Re-reads the project's runtime values (None when the files cannot be read; the old values stay).
pub type Reload = Arc<dyn Fn() -> Option<Runtime> + Send + Sync>;

/// Everything the proxy needs, resolved by `ooz up`.
pub struct ProxyConfig {
    /// Where the proxy listens, e.g. `127.0.0.1:7778`.
    pub listen: String,
    /// The daemon's address, e.g. `http://127.0.0.1:7777`.
    pub daemon_url: String,
    /// The proxy key (`.ooz/keys/proxy.key`).
    pub key: String,
    /// Upstream keys and prices.
    pub runtime: Runtime,
    /// Called when a key or a price is missing, so a key added to .env or a price added to ooz.toml works without a
    /// restart.
    pub reload: Option<Reload>,
}

struct Proxy {
    http: reqwest::Client,
    oozd: String,
    key: String,
    rt: Mutex<Runtime>,
    reload: Option<Reload>,
    cache: Mutex<HashMap<String, (Instant, Value)>>,
    /// Sessions already warned that a call was served outside their route's pin (one log line per session).
    warned: Mutex<std::collections::HashSet<String>>,
    /// Message fields each upstream URL rejected; dropped from every later request to it.
    rejected: Mutex<HashMap<String, std::collections::BTreeSet<String>>>,
}

/// The cost of one call: what the response reports (OpenRouter's `usage.cost`, DeepInfra's `usage.estimated_cost`,
/// xAI's `usage.cost_in_usd_ticks`, 10^10 ticks = $1), else tokens × price. Returns the cost and where it came from.
pub fn call_cost(usage: &Value, price: Option<&Price>) -> Option<(f64, &'static str)> {
    for k in ["cost", "estimated_cost"] {
        if let Some(c) = usage.get(k).and_then(Value::as_f64) {
            return Some((c, "provider"));
        }
    }
    if let Some(t) = usage.get("cost_in_usd_ticks").and_then(Value::as_f64) {
        return Some((t / 1e10, "provider"));
    }
    let p = price?;
    let n = |k: &str| usage.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let prompt = n("prompt_tokens");
    let cached = usage
        .pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_f64)
        .or_else(|| usage.get("prompt_cache_hit_tokens").and_then(Value::as_f64))
        .unwrap_or(0.0)
        .min(prompt);
    let written = n("cache_creation_input_tokens").min(prompt - cached);
    let cost = ((prompt - cached - written) * p.input
        + cached * p.cached_input.unwrap_or(p.input)
        + written * p.cache_write.unwrap_or(p.input * 1.25)
        + n("completion_tokens") * p.output)
        / 1e6;
    Some((cost, "prices"))
}

/// Message fields one client library adds that strict providers reject (HTTP 400/422). Dropped for every route: one
/// rule, no per-provider cases. LiteLLM (inside mini-swe-agent) sends `provider_specific_fields` back with earlier
/// assistant messages; Groq refused it 118 times in race 2. `reasoning*` stays: providers use it to continue the
/// model's reasoning.
const DROPPED_MESSAGE_FIELDS: &[&str] = &["provider_specific_fields"];

/// The request the proxy sends upstream for a route: the route's model name, the route's `params` where the request
/// does not set them, usage in streamed answers, no fields from `DROPPED_MESSAGE_FIELDS`. Also used by
/// `ooz provider test`, so the test sends what a session would send.
pub fn upstream_request(route: &Value, mut req: Value) -> Value {
    let upstream = route["url"].as_str().unwrap_or("");
    req["model"] = route["name"].clone();
    if let (Some(o), Some(s)) = (
        req.as_object_mut(),
        route.get("params").and_then(Value::as_object),
    ) {
        for (k, v) in s {
            o.entry(k.clone()).or_insert(v.clone());
        }
    }
    if req.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        req["stream_options"]["include_usage"] = json!(true);
    }
    if upstream.contains("openrouter.ai") {
        req["usage"] = json!({"include": true});
    }
    for m in req
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(o) = m.as_object_mut() {
            for f in DROPPED_MESSAGE_FIELDS {
                o.remove(*f);
            }
        }
    }
    req
}

/// Fields of the OpenAI Chat message and tool-call shapes. Anything else in a request's messages was added by a
/// provider (Gemini's `extra_content`) or a client library (`reasoning_content` from LiteLLM).
const STANDARD_MESSAGE_FIELDS: &[&str] = &[
    "role",
    "content",
    "name",
    "tool_calls",
    "tool_call_id",
    "function_call",
    "refusal",
    "audio",
];
const STANDARD_TOOL_CALL_FIELDS: &[&str] = &["id", "type", "function", "index"];

/// The extra fields of a request's messages and tool calls that an upstream error names. One rule for every route:
/// such a field is dropped and the call sent again (Groq and Cerebras reject `reasoning_content`, which LiteLLM
/// sends back with gpt-oss's earlier answers; other providers use it to continue the reasoning, so it stays where
/// it is accepted).
pub fn rejected_fields(req: &Value, error: &str) -> Vec<String> {
    let mut extra = std::collections::BTreeSet::new();
    for m in req["messages"].as_array().into_iter().flatten() {
        for k in m.as_object().into_iter().flatten().map(|(k, _)| k) {
            if !STANDARD_MESSAGE_FIELDS.contains(&k.as_str()) {
                extra.insert(k.clone());
            }
        }
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            for k in tc.as_object().into_iter().flatten().map(|(k, _)| k) {
                if !STANDARD_TOOL_CALL_FIELDS.contains(&k.as_str()) {
                    extra.insert(k.clone());
                }
            }
        }
    }
    extra.into_iter().filter(|f| mentions(error, f)).collect()
}

/// Whether `text` names `word` as a whole identifier (`reasoning` is not named by `reasoning_content`).
fn mentions(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(word).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(ident)
            && !text[i + word.len()..].chars().next().is_some_and(ident)
    })
}

/// Remove fields from every message and tool call of a request.
pub fn drop_message_fields<'a>(
    req: &mut Value,
    fields: impl IntoIterator<Item = &'a String> + Clone,
) {
    for m in req
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(o) = m.as_object_mut() {
            for f in fields.clone() {
                o.remove(f);
            }
        }
        for tc in m
            .get_mut("tool_calls")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(o) = tc.as_object_mut() {
                for f in fields.clone() {
                    o.remove(f);
                }
            }
        }
    }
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
    fn refresh(&self) {
        if let Some(rt) = self.reload.as_ref().and_then(|r| r()) {
            *self.rt.lock().unwrap_or_else(|e| e.into_inner()) = rt;
        }
    }

    /// The upstream key in `key_env`; on a miss the env file is read again (a key added without a restart).
    fn upstream_key(&self, key_env: &str) -> String {
        if key_env.is_empty() {
            return String::new();
        }
        let get = || {
            ooz_types::local::var(
                &self.rt.lock().unwrap_or_else(|e| e.into_inner()).env,
                key_env,
            )
        };
        get()
            .or_else(|| {
                self.refresh();
                get()
            })
            .unwrap_or_default()
    }

    /// The price of `provider/model`; on a miss ooz.toml is read again.
    fn price(&self, spec: &str) -> Option<Price> {
        let get = || {
            self.rt
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .prices
                .get(spec)
                .copied()
        };
        get().or_else(|| {
            self.refresh();
            get()
        })
    }

    /// What a token may do, cached for 2 s (budget checks are allowed to be slightly stale).
    async fn info(&self, token: &str) -> Result<Value, Box<Response>> {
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
            .map_err(|e| {
                Box::new(err(
                    StatusCode::BAD_GATEWAY,
                    "ooz_unreachable",
                    &e.to_string(),
                ))
            })?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Err(Box::new(err(
                StatusCode::UNAUTHORIZED,
                "invalid_api_key",
                "unknown or expired session token",
            )));
        }
        if !resp.status().is_success() {
            return Err(Box::new(err(
                StatusCode::BAD_GATEWAY,
                "ooz_error",
                &format!("oozd answered {}", resp.status()),
            )));
        }
        let v: Value = resp
            .json()
            .await
            .map_err(|e| Box::new(err(StatusCode::BAD_GATEWAY, "ooz_error", &e.to_string())))?;
        self.cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token.to_string(), (Instant::now(), v.clone()));
        Ok(v)
    }

    /// Say in the log what was left out of a call because its session's world has no internet (`no_internet`), once
    /// for each thing in a session.
    fn cut(&self, session: &str, taken: Vec<String>) {
        for what in taken {
            if self
                .warned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(format!("no internet:{session}:{what}"))
            {
                tracing::warn!(
                    "session {}: its world has no internet, so {what} was left out of its calls (the provider \
                     would have used the internet for it; → ooz help recipes)",
                    session
                        .chars()
                        .skip(session.len().saturating_sub(6))
                        .collect::<String>()
                );
            }
        }
    }

    /// Tell the daemon a call started or ended, so it never puts a session to sleep in the middle of one.
    async fn mark(&self, session: &str, event: &str) {
        let _ = self
            .http
            .post(format!("{}/v1/calls/mark", self.oozd))
            .bearer_auth(&self.key)
            .json(&json!({"session": session, "event": event}))
            .timeout(Duration::from_secs(5))
            .send()
            .await;
    }

    async fn report(
        &self,
        session: String,
        token: String,
        spec: String,
        request: Value,
        mut response: Value,
        mut meta: Value,
    ) {
        // The daemon counts `usage.cost` against the budget: fill it in when the provider did not.
        let has_cost = response["usage"].get("cost").is_some_and(Value::is_number);
        let price = if has_cost { None } else { self.price(&spec) };
        match call_cost(&response["usage"], price.as_ref()) {
            Some((cost, from)) => {
                if response["usage"].is_object() {
                    response["usage"]["cost"] = json!(cost);
                } else {
                    response["usage"] = json!({"cost": cost});
                }
                meta["cost_from"] = json!(from);
            }
            None => meta["cost_from"] = json!("none"),
        }
        let pin = ooz_types::pinned_hosts(&request);
        let served = response["provider"].as_str().unwrap_or("");
        if ooz_types::outside_pin(served, &pin)
            && self
                .warned
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(session.clone())
        {
            tracing::warn!(
                "session {}: served by {served}, outside the pin [{}] (the route's params allow other hosts, or the \
                 account's settings exclude the pinned ones; → ooz help providers)",
                session
                    .chars()
                    .skip(session.len().saturating_sub(6))
                    .collect::<String>(),
                pin.join(", ")
            );
        }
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
        Err(r) => *r,
    }
}

async fn chat(State(p): S, h: HeaderMap, body: Bytes) -> Response {
    let (tok, info, inflight) = match begin(&p, &h).await {
        Ok(x) => x,
        Err(r) => return *r,
    };
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &e.to_string(),
            );
        }
    };
    call(p, info, tok, req, inflight, Front::Chat).await
}

/// The format a harness speaks; the answer and its stream go back to it in that format.
enum Front {
    Chat,
    /// Anthropic's Messages API, with the model name the harness asked for.
    Messages(String),
    /// OpenAI's Responses API.
    Responses(responses::Ctx),
}

/// A whole OpenAI Chat answer in the harness's format.
fn answer(status: StatusCode, chat: &Value, front: &Front) -> Response {
    let body = match front {
        Front::Chat => chat.clone(),
        Front::Messages(m) => anthropic::chat_to_messages_response(chat, m),
        Front::Responses(c) => responses::chat_to_response(chat, c),
    };
    (status, axum::Json(body)).into_response()
}

/// One model call in OpenAI Chat form, whichever format the harness sent it in: to the route's upstream (OpenAI Chat,
/// or Anthropic's Messages API with prompt caching), recorded as Chat, answered in the harness's format.
async fn call(
    p: Arc<Proxy>,
    info: Value,
    tok: String,
    req: Value,
    inflight: Inflight,
    front: Front,
) -> Response {
    let route = &info["model"];
    let (upstream, spec, session) = route_parts(&info);
    let key = match route_key(&p, route, &upstream) {
        Ok(k) => k,
        Err(r) => return *r,
    };
    let stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    // A session of a world without internet: nothing in its calls makes the provider use the internet for it.
    let cut = info["internet"] == false;
    if route["api"] == "anthropic-messages" {
        let mut req = req;
        let mut taken = if cut {
            no_internet::chat(&mut req)
        } else {
            Vec::new()
        };
        let mut areq = anthropic::chat_to_messages(&req, route["name"].as_str().unwrap_or(""));
        merge_params(&mut areq, route);
        if cut {
            taken.extend(no_internet::messages(&mut areq));
            p.cut(&session, taken);
        }
        let t0 = Instant::now();
        let (resp, status) =
            match post_messages(&p, format!("{upstream}/messages"), &key, &areq, None).await {
                Ok(r) => r,
                Err(r) => return *r,
            };
        let mut record = req;
        record["model"] = route["name"].clone();
        if !stream {
            let v: Value = match resp.json().await {
                Ok(v) => v,
                Err(e) => return err(StatusCode::BAD_GATEWAY, "upstream_error", &e.to_string()),
            };
            let meta = json!({"latency_ms": t0.elapsed().as_millis() as u64, "stream": false});
            let (p2, response) = (p.clone(), record_of_messages(&v));
            tokio::spawn(
                async move { p2.report(session, tok, spec, record, response, meta).await },
            );
            return answer(status, &anthropic::messages_to_chat_response(&v), &front);
        }
        let conv = Conv::new(Some(Default::default()), front);
        return stream_out(
            resp,
            status,
            t0,
            (p.clone(), session, tok, spec, record),
            inflight,
            conv,
        );
    }
    let mut req = upstream_request(route, req);
    if cut {
        p.cut(&session, no_internet::chat(&mut req));
    }
    let known: Vec<String> = p
        .rejected
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&upstream)
        .map(|s| s.iter().cloned().collect())
        .unwrap_or_default();
    drop_message_fields(&mut req, &known);
    let mut t0 = Instant::now();
    // Fields the upstream named in a 400 or 422, left out of the one retry: learned for good only if it succeeds,
    // since an error may name a field it lacks rather than rejects (DeepSeek's "Missing `reasoning_content` field").
    // With the first error, answered if the retry fails too.
    let mut trial: Option<(Vec<String>, StatusCode, String)> = None;
    let (resp, status) = loop {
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
        let status =
            StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        if status.is_success() {
            if let Some((fields, ..)) = trial.take() {
                // The call went through without them: drop them from every later request to this upstream.
                tracing::warn!(
                    "{upstream} rejects the message field(s) {}; dropped from its requests from now on",
                    fields.join(", ")
                );
                p.rejected
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(upstream.clone())
                    .or_default()
                    .extend(fields);
            }
            break (resp, status);
        }
        let mut text = resp.text().await.unwrap_or_default();
        let mut status = status;
        if let Some((_, first_status, first_text)) = trial.take() {
            // Leaving the fields out did not help: the harness gets the answer to what it sent.
            (status, text) = (first_status, first_text);
        } else if matches!(status.as_u16(), 400 | 422) {
            let fields = rejected_fields(&req, &text);
            if !fields.is_empty() {
                drop_message_fields(&mut req, &fields);
                trial = Some((fields, status, text));
                t0 = Instant::now();
                continue;
            }
        }
        tracing::warn!(session = %info["session"], "upstream {status}: {}", text.chars().take(300).collect::<String>());
        return (status, [(header::CONTENT_TYPE, "application/json")], text).into_response();
    };
    if !stream {
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => return err(StatusCode::BAD_GATEWAY, "upstream_error", &e.to_string()),
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            return (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
        };
        let response = json!({
            "message": v.pointer("/choices/0/message").cloned().unwrap_or(json!({"role": "assistant", "content": ""})),
            "finish_reason": v.pointer("/choices/0/finish_reason"),
            "usage": v.get("usage"), "model": v.get("model"), "provider": v.get("provider"), "id": v.get("id"),
        });
        let meta = json!({"latency_ms": t0.elapsed().as_millis() as u64, "stream": false});
        let p2 = p.clone();
        let record = req.clone();
        tokio::spawn(async move { p2.report(session, tok, spec, record, response, meta).await });
        if matches!(front, Front::Chat) {
            // The provider's answer as it came, with its own fields.
            return (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
        }
        return answer(status, &v, &front);
    }
    // Streaming: pass bytes on as they come (translated if the harness speaks another format), assemble the message
    // on the side, report at the end.
    stream_out(
        resp,
        status,
        t0,
        (p.clone(), session, tok, spec, req),
        inflight,
        Conv::new(None, front),
    )
}

/// How a stream changes on its way from the upstream to the harness. The call record always reads it as OpenAI Chat.
struct Conv {
    /// Anthropic's Messages API upstream: its stream as OpenAI Chat.
    up: Option<anthropic::MessagesToChat>,
    /// The harness gets the upstream's bytes as they are (Messages both ways).
    raw: bool,
    down: Down,
}

/// The format the harness gets the OpenAI Chat stream in.
enum Down {
    Chat,
    Msgs(Box<anthropic::ChatToMessages>),
    Resp(Box<responses::ChatToResponses>),
}

impl Conv {
    fn new(up: Option<anthropic::MessagesToChat>, front: Front) -> Conv {
        let down = match front {
            Front::Chat => Down::Chat,
            Front::Messages(m) => Down::Msgs(Box::new(anthropic::ChatToMessages::new(&m))),
            Front::Responses(c) => Down::Resp(Box::new(responses::ChatToResponses::new(c))),
        };
        Conv {
            up,
            raw: false,
            down,
        }
    }

    /// Messages both ways: the harness gets Anthropic's stream untouched.
    fn messages() -> Conv {
        Conv {
            up: Some(Default::default()),
            raw: true,
            down: Down::Chat,
        }
    }

    fn step(&mut self, chunk: &[u8], acc: &mut Acc) -> Vec<u8> {
        let chat = match &mut self.up {
            Some(t) => t.feed(chunk),
            None => chunk.to_vec(),
        };
        acc.feed(&chat);
        if self.raw {
            return chunk.to_vec();
        }
        match &mut self.down {
            Down::Chat => chat,
            Down::Msgs(t) => t.feed(&chat),
            Down::Resp(t) => t.feed(&chat),
        }
    }

    /// What is left to send when the upstream closes.
    fn end(&mut self) -> Vec<u8> {
        if self.raw {
            return Vec::new();
        }
        match &mut self.down {
            Down::Chat => Vec::new(),
            Down::Msgs(t) => t.finish().into_bytes(),
            Down::Resp(t) => t.finish().into_bytes(),
        }
    }
}

type Fin = (Arc<Proxy>, String, String, String, Value);

/// Stream an upstream answer to the harness through `conv`, assemble the OpenAI Chat message on the side, report the
/// call at the end.
fn stream_out(
    resp: reqwest::Response,
    status: StatusCode,
    t0: Instant,
    fin: Fin,
    inflight: Inflight,
    conv: Conv,
) -> Response {
    let state = StreamState {
        up: Box::pin(resp.bytes_stream()),
        acc: Acc::default(),
        conv,
        t0,
        ttft: None,
        fin: Some(fin),
        ended: false,
        _inflight: inflight,
    };
    let out = futures_util::stream::unfold(state, |mut st| async move {
        if st.ended {
            return None;
        }
        match st.up.next().await {
            Some(Ok(chunk)) => {
                if st.ttft.is_none() {
                    st.ttft = Some(st.t0.elapsed().as_millis() as u64);
                }
                let out = st.conv.step(&chunk, &mut st.acc);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(out)), st))
            }
            Some(Err(e)) => {
                tracing::warn!("upstream stream broke: {e}");
                st.finish(Some(e.to_string()));
                None
            }
            None => {
                let tail = st.conv.end();
                st.finish(None);
                st.ended = true;
                Some((Ok(Bytes::from(tail)), st))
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

/// The route's `params` into a request where it does not set them.
fn merge_params(req: &mut Value, route: &Value) {
    if let (Some(o), Some(s)) = (
        req.as_object_mut(),
        route.get("params").and_then(Value::as_object),
    ) {
        for (k, v) in s {
            o.entry(k.clone()).or_insert(v.clone());
        }
    }
}

/// The checks every model call starts with: a live session token with budget left. From the returned guard on, the
/// call is in flight.
async fn begin(p: &Arc<Proxy>, h: &HeaderMap) -> Result<(String, Value, Inflight), Box<Response>> {
    let Some(tok) = token_of(h) else {
        return Err(Box::new(err(
            StatusCode::UNAUTHORIZED,
            "invalid_api_key",
            "missing token",
        )));
    };
    let info = p.info(&tok).await.map_err(|r| *r)?;
    if info["active"] != json!(true) {
        return Err(Box::new(err(
            StatusCode::PAYMENT_REQUIRED,
            "budget_exceeded",
            "session budget or call limit reached",
        )));
    }
    let inflight = Inflight::start(p.clone(), info["session"].as_str().unwrap_or(""));
    Ok((tok, info, inflight))
}

/// The upstream key of a route, or the 401 that says it is missing (harnesses retry 5xx for minutes, not 401).
fn route_key(p: &Proxy, route: &Value, upstream: &str) -> Result<String, Box<Response>> {
    let key_env = route["key_env"].as_str().unwrap_or("");
    let key = p.upstream_key(key_env);
    if key.is_empty()
        && !upstream.starts_with("http://127.0.0.1")
        && !upstream.starts_with("http://localhost")
    {
        return Err(Box::new(err(
            StatusCode::UNAUTHORIZED,
            "upstream_key_missing",
            &format!("{key_env} is not set on the proxy (add it to .env; → ooz help providers)"),
        )));
    }
    Ok(key)
}

fn route_parts(info: &Value) -> (String, String, String) {
    let route = &info["model"];
    let upstream = route["url"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let spec = format!(
        "{}/{}",
        route["provider"].as_str().unwrap_or(""),
        route["name"].as_str().unwrap_or("")
    );
    (
        upstream,
        spec,
        info["session"].as_str().unwrap_or("").to_string(),
    )
}

/// POST a Messages request upstream (the harness's version and beta headers, or ours).
async fn post_messages(
    p: &Proxy,
    url: String,
    key: &str,
    body: &Value,
    h: Option<&HeaderMap>,
) -> Result<(reqwest::Response, StatusCode), Box<Response>> {
    let header_of = |name: &str| {
        h.and_then(|h| h.get(name))
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    let mut r = p
        .http
        .post(url)
        .header("x-api-key", key)
        .header(
            "anthropic-version",
            header_of("anthropic-version").unwrap_or_else(|| anthropic::VERSION.into()),
        )
        .json(body);
    if let Some(b) = header_of("anthropic-beta") {
        r = r.header("anthropic-beta", b);
    }
    let resp = r.send().await.map_err(|e| {
        err(
            StatusCode::BAD_GATEWAY,
            "upstream_unreachable",
            &e.to_string(),
        )
    })?;
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        tracing::warn!(
            "upstream {status}: {}",
            text.chars().take(300).collect::<String>()
        );
        return Err(Box::new(
            (status, [(header::CONTENT_TYPE, "application/json")], text).into_response(),
        ));
    }
    Ok((resp, status))
}

/// One assistant message for the call record from a whole Messages answer. The host that served it is the one the
/// answer names (a router such as OpenRouter); Anthropic's own API names none.
fn record_of_messages(v: &Value) -> Value {
    let chat = anthropic::messages_to_chat_response(v);
    let provider = chat
        .get("provider")
        .cloned()
        .unwrap_or_else(|| json!("Anthropic"));
    json!({
        "message": chat.pointer("/choices/0/message"), "finish_reason": chat.pointer("/choices/0/finish_reason"),
        "usage": chat["usage"], "model": v["model"], "provider": provider, "id": v["id"],
    })
}

/// `/v1/messages`: a harness that speaks Anthropic's Messages API (Claude Code). On a Messages route the call goes
/// through as it is (the route's model and key put in); on an OpenAI Chat route it is turned into Chat and back, so
/// such a harness runs on any model.
async fn messages(State(p): S, h: HeaderMap, body: Bytes) -> Response {
    let (tok, info, inflight) = match begin(&p, &h).await {
        Ok(x) => x,
        Err(r) => return *r,
    };
    let req: Value = match serde_json::from_slice(&body) {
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
    if route["api"] != "anthropic-messages" {
        // The harness's model name goes back to it in the answers.
        let asked = req["model"].as_str().unwrap_or("").to_string();
        let creq = anthropic::messages_to_chat(&req);
        return call(p, info, tok, creq, inflight, Front::Messages(asked)).await;
    }
    let (upstream, spec, session) = route_parts(&info);
    let key = match route_key(&p, route, &upstream) {
        Ok(k) => k,
        Err(r) => return *r,
    };
    let stream = req["stream"] == true;
    let t0 = Instant::now();
    let mut areq = req;
    areq["model"] = route["name"].clone();
    merge_params(&mut areq, route);
    if info["internet"] == false {
        p.cut(&session, no_internet::messages(&mut areq));
    }
    let (resp, status) =
        match post_messages(&p, format!("{upstream}/messages"), &key, &areq, Some(&h)).await {
            Ok(r) => r,
            Err(r) => return *r,
        };
    let mut record = anthropic::messages_to_chat(&areq);
    record["model"] = route["name"].clone();
    if !stream {
        let bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(e) => return err(StatusCode::BAD_GATEWAY, "upstream_error", &e.to_string()),
        };
        if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
            let meta = json!({"latency_ms": t0.elapsed().as_millis() as u64, "stream": false});
            let (p2, response) = (p.clone(), record_of_messages(&v));
            tokio::spawn(
                async move { p2.report(session, tok, spec, record, response, meta).await },
            );
        }
        return (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response();
    }
    stream_out(
        resp,
        status,
        t0,
        (p.clone(), session, tok, spec, record),
        inflight,
        Conv::messages(),
    )
}

/// `/v1/responses`: a harness that speaks OpenAI's Responses API (Codex CLI). The request becomes OpenAI Chat and goes
/// to the route like any other call; the answer and its stream become Responses again. Stateless: the whole
/// conversation comes with every request.
async fn responses(State(p): S, h: HeaderMap, body: Bytes) -> Response {
    let (tok, info, inflight) = match begin(&p, &h).await {
        Ok(x) => x,
        Err(r) => return *r,
    };
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                &e.to_string(),
            );
        }
    };
    if req
        .get("previous_response_id")
        .is_some_and(|v| !v.is_null())
    {
        return err(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "previous_response_id is not supported: the ooz proxy keeps no responses; send the whole input with store: false (→ ooz help providers)",
        );
    }
    let ctx = responses::ctx_of(&req);
    call(
        p,
        info,
        tok,
        responses::responses_to_chat(&req),
        inflight,
        Front::Responses(ctx),
    )
    .await
}

/// `/v1/messages/count_tokens`: Anthropic's own count on a Messages route; elsewhere an estimate (4 characters a token).
async fn count_tokens(State(p): S, h: HeaderMap, body: Bytes) -> Response {
    let Some(tok) = token_of(&h) else {
        return err(StatusCode::UNAUTHORIZED, "invalid_api_key", "missing token");
    };
    let info = match p.info(&tok).await {
        Ok(i) => i,
        Err(r) => return *r,
    };
    let mut req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let route = &info["model"];
    if route["api"] == "anthropic-messages" {
        let (upstream, _, _) = route_parts(&info);
        let key = match route_key(&p, route, &upstream) {
            Ok(k) => k,
            Err(r) => return *r,
        };
        req["model"] = route["name"].clone();
        return match post_messages(
            &p,
            format!("{upstream}/messages/count_tokens"),
            &key,
            &req,
            Some(&h),
        )
        .await
        {
            Ok((resp, status)) => {
                let bytes = resp.bytes().await.unwrap_or_default();
                (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response()
            }
            Err(r) => *r,
        };
    }
    let chars = req
        .get("messages")
        .map(|m| m.to_string().len())
        .unwrap_or(0)
        + req.get("system").map(|m| m.to_string().len()).unwrap_or(0)
        + req.get("tools").map(|m| m.to_string().len()).unwrap_or(0);
    axum::Json(json!({"input_tokens": chars / 4})).into_response()
}

type ByteStream =
    std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Bytes>> + Send>>;

struct StreamState {
    up: ByteStream,
    acc: Acc,
    conv: Conv,
    t0: Instant,
    ttft: Option<u64>,
    fin: Option<Fin>,
    ended: bool,
    /// Dropped with the stream (its end, or the client going away): the call is over.
    _inflight: Inflight,
}

/// A model call in flight: the daemon hears `start` now and `end` when this drops.
struct Inflight {
    p: Arc<Proxy>,
    session: String,
}

impl Inflight {
    fn start(p: Arc<Proxy>, session: &str) -> Inflight {
        let (p2, s2) = (p.clone(), session.to_string());
        tokio::spawn(async move { p2.mark(&s2, "start").await });
        Inflight {
            p,
            session: session.to_string(),
        }
    }
}

impl Drop for Inflight {
    fn drop(&mut self) {
        let (p, s) = (self.p.clone(), std::mem::take(&mut self.session));
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { p.mark(&s, "end").await });
        }
    }
}

impl StreamState {
    /// Report the call, once: at the end of the stream, when it breaks, or when the harness goes away.
    fn finish(&mut self, broken: Option<String>) {
        if let Some((p, session, tok, spec, req)) = self.fin.take() {
            let mut response = self.acc.response();
            // Anthropic's stream does not name who served it; OpenRouter's and others' do.
            if response["provider"].is_null() && self.conv.up.is_some() {
                response["provider"] = json!("Anthropic");
            }
            let mut meta = json!({"latency_ms": self.t0.elapsed().as_millis() as u64, "ttft_ms": self.ttft, "stream": true, "broken": broken});
            if broken.is_some() && estimate_usage(&mut response, &req) {
                meta["usage_estimated"] = json!(true);
            }
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move { p.report(session, tok, spec, req, response, meta).await });
            }
        }
    }
}

impl Drop for StreamState {
    fn drop(&mut self) {
        // The harness went away before the end (an interrupt, its own timeout, a frozen machine): the provider bills
        // what it read and wrote until then, so the call is reported like a broken stream. One that leaves after the
        // usage (the last thing a stream carries) but before the upstream closed got the whole answer.
        let broken = self
            .acc
            .usage
            .is_null()
            .then(|| "the client went away before the end".to_string());
        self.finish(broken);
    }
}

/// A stream cut before its end usually lacks the usage that providers send last, yet the provider bills what it read
/// and wrote so far. Fill in the missing token counts at 4 characters a token (like `count_tokens`), so the call still
/// counts against the budget; whether anything was filled in.
fn estimate_usage(response: &mut Value, request: &Value) -> bool {
    let u = &response["usage"];
    let number = |k: &str| u.get(k).is_some_and(Value::is_number);
    if ["cost", "estimated_cost", "cost_in_usd_ticks"]
        .iter()
        .any(|k| number(k))
    {
        return false;
    }
    let (need_in, need_out) = (!number("prompt_tokens"), !number("completion_tokens"));
    if !need_in && !need_out {
        return false;
    }
    let chars = |v: Option<&Value>| v.map_or(0, |v| v.to_string().len());
    let input = ["messages", "system", "tools"]
        .iter()
        .map(|k| chars(request.get(*k)))
        .sum::<usize>();
    let m = &response["message"];
    let text = |k: &str| m[k].as_str().map_or(0, str::len);
    let args: usize = m["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| c.to_string().len())
        .sum();
    let output = text("content") + text("reasoning") + args;
    if !response["usage"].is_object() {
        response["usage"] = json!({});
    }
    if need_in {
        response["usage"]["prompt_tokens"] = json!(input / 4);
    }
    if need_out {
        response["usage"]["completion_tokens"] = json!(output / 4);
    }
    true
}

/// Assembles one assistant message from Chat Completions stream chunks.
#[derive(Default)]
struct Acc {
    sse: anthropic::Sse,
    content: String,
    reasoning: String,
    tools: BTreeMap<u64, (String, String, String)>,
    /// Other fields of each tool call, kept as the provider sent them (Gemini's `extra_content` holds a
    /// `thought_signature` the next request must send back).
    tool_extra: BTreeMap<u64, Map<String, Value>>,
    usage: Value,
    model: Value,
    provider: Value,
    id: Value,
    finish: Value,
}

impl Acc {
    fn feed(&mut self, chunk: &[u8]) {
        for v in self.sse.feed(chunk) {
            self.apply(&v);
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
            // `Sse` numbers the calls of an upstream that leaves `index` out.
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
            for (k, v) in tc.as_object().into_iter().flatten() {
                if !["index", "id", "type", "function"].contains(&k.as_str()) {
                    self.tool_extra
                        .entry(idx)
                        .or_default()
                        .insert(k.clone(), v.clone());
                }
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
            let calls: Vec<Value> = self
                .tools
                .iter()
                .map(|(idx, (id, n, a))| {
                    let mut c = json!({"id": id, "type": "function", "function": {"name": n, "arguments": a}});
                    for (k, v) in self.tool_extra.get(idx).into_iter().flatten() {
                        c[k] = v.clone();
                    }
                    c
                })
                .collect();
            m.insert("tool_calls".into(), Value::Array(calls));
        }
        json!({"message": m, "finish_reason": self.finish, "usage": self.usage, "model": self.model, "provider": self.provider, "id": self.id})
    }
}

/// One assistant message (`{message, finish_reason, usage, model, provider, id}`) from a whole streamed answer.
pub fn assemble_stream(body: &[u8]) -> Value {
    let mut a = Acc::default();
    a.feed(body);
    a.feed(b"\n");
    a.response()
}

/// Run the proxy until `shutdown` resolves.
pub async fn serve(
    cfg: ProxyConfig,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let daemon = cfg.daemon_url.trim_end_matches('/').to_string();
    let p = Arc::new(Proxy {
        http,
        oozd: daemon.clone(),
        key: cfg.key,
        rt: Mutex::new(cfg.runtime),
        reload: cfg.reload,
        cache: Mutex::new(HashMap::new()),
        warned: Mutex::new(std::collections::HashSet::new()),
        rejected: Mutex::new(HashMap::new()),
    });
    let app = Router::new()
        .route("/v1/chat/completions", post(chat))
        .route("/chat/completions", post(chat))
        .route("/v1/models", get(models))
        .route("/v1/messages", post(messages))
        .route("/v1/messages/count_tokens", post(count_tokens))
        .route("/v1/responses", post(responses))
        .route("/health", get(|| async { "ok" }))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(p);
    let listener = tokio::net::TcpListener::bind(&cfg.listen).await.map_err(|e| {
        anyhow::anyhow!("proxy cannot listen on {}: {e} (another `ooz up`? change [proxy] listen in ooz.toml)", cfg.listen)
    })?;
    tracing::info!(
        "proxy on http://{}, daemon {daemon}",
        listener.local_addr()?
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_from_the_response_or_from_prices() {
        let price = Price {
            input: 0.30,
            output: 1.20,
            cached_input: Some(0.03),
            cache_write: None,
        };
        let u = json!({"prompt_tokens": 1000, "completion_tokens": 500, "cost": 0.5});
        assert_eq!(call_cost(&u, Some(&price)), Some((0.5, "provider")));
        let u = json!({"prompt_tokens": 1, "cost_in_usd_ticks": 25_000_000.0});
        assert_eq!(call_cost(&u, None), Some((0.0025, "provider")), "xAI ticks");
        let u = json!({"prompt_tokens": 1_000_000, "completion_tokens": 100_000,
                       "prompt_tokens_details": {"cached_tokens": 400_000}});
        let (c, from) = call_cost(&u, Some(&price)).unwrap();
        assert!((c - (0.6 * 0.30 + 0.4 * 0.03 + 0.1 * 1.20)).abs() < 1e-9 && from == "prices");
        assert_eq!(call_cost(&json!({"prompt_tokens": 5}), None), None);
        let u = json!({"prompt_tokens": 282, "estimated_cost": 4.3218e-05});
        assert_eq!(
            call_cost(&u, None),
            Some((4.3218e-05, "provider")),
            "DeepInfra"
        );
    }

    #[test]
    fn fields_an_upstream_rejects_by_name() {
        let mut req = json!({"messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "x", "reasoning_content": "r",
             "tool_calls": [{"id": "1", "type": "function", "function": {}, "extra_content": {}}]},
        ]});
        let groq = "'messages.2' : for 'role:assistant' the following must be satisfied[('messages.2' : property 'reasoning_content' is unsupported)]";
        assert_eq!(rejected_fields(&req, groq), ["reasoning_content"]);
        req["messages"][1]["reasoning"] = json!("r");
        assert_eq!(
            rejected_fields(&req, groq),
            ["reasoning_content"],
            "a whole name only"
        );
        req["messages"][1]
            .as_object_mut()
            .unwrap()
            .remove("reasoning");
        assert!(
            rejected_fields(&req, "the content is too long").is_empty(),
            "standard fields are never dropped"
        );
        let fields = rejected_fields(&req, "unknown field extra_content");
        drop_message_fields(&mut req, &fields);
        assert!(
            req["messages"][1]["tool_calls"][0]
                .get("extra_content")
                .is_none()
        );
        assert_eq!(req["messages"][1]["reasoning_content"], "r");
    }

    #[test]
    fn keeps_unknown_tool_call_fields() {
        let mut a = Acc::default();
        a.feed(br#"data: {"choices":[{"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"c1","type":"function","extra_content":{"google":{"thought_signature":"sig"}},"function":{"name":"add","arguments":"{}"}}]}}]}"#);
        a.feed(b"\n");
        let r = a.response();
        assert_eq!(
            r["message"]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "sig"
        );
        assert_eq!(r["message"]["tool_calls"][0]["function"]["name"], "add");
    }

    #[test]
    fn upstream_request_shapes_every_route_the_same_way() {
        let route = json!({"url": "https://api.groq.com/openai/v1", "name": "openai/gpt-oss-120b",
                           "params": {"temperature": 0.2, "provider": {"only": ["groq"]}}});
        let req = json!({"model": "x", "stream": true, "temperature": 1.0, "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "ok", "reasoning": "r", "provider_specific_fields": {"refusal": null}},
        ]});
        let out = upstream_request(&route, req);
        assert_eq!(out["model"], "openai/gpt-oss-120b");
        assert_eq!(out["temperature"], 1.0, "the request wins over params");
        assert_eq!(out["provider"]["only"][0], "groq");
        assert_eq!(out["stream_options"]["include_usage"], true);
        assert!(out["messages"][1].get("provider_specific_fields").is_none());
        assert_eq!(out["messages"][1]["reasoning"], "r", "reasoning stays");
        assert!(
            out.get("usage").is_none(),
            "usage.include only for OpenRouter"
        );
    }

    #[test]
    fn a_character_split_between_chunks_stays_whole() {
        let mut a = Acc::default();
        let line = "data: {\"choices\":[{\"delta\":{\"content\":\"zażółć 🦀\"}}]}\n\n".as_bytes();
        // Cut inside "ż" (2 bytes) and inside the crab (4 bytes).
        let (i, j) = (line.len() - 14, line.len() - 9);
        a.feed(&line[..i]);
        a.feed(&line[i..j]);
        a.feed(&line[j..]);
        assert_eq!(a.response()["message"]["content"], "zażółć 🦀");
        let ż = line.iter().position(|&b| b == 0xC5).unwrap() + 1;
        let mut a = Acc::default();
        a.feed(&line[..ż]);
        a.feed(&line[ż..]);
        assert_eq!(a.response()["message"]["content"], "zażółć 🦀");
    }

    #[test]
    fn tool_calls_without_an_index_stay_apart() {
        // Two parallel calls, as an upstream that leaves `index` out streams them.
        let mut a = Acc::default();
        for d in [
            r#"{"id":"c1","type":"function","function":{"name":"read","arguments":"{\"p\":"}}"#,
            r#"{"function":{"arguments":"\"a\"}"}}"#,
            r#"{"id":"c2","type":"function","function":{"name":"read","arguments":"{\"p\":\"b\"}"}}"#,
            r#"{"id":"c2","function":{"arguments":""}}"#,
        ] {
            a.feed(
                format!("data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{d}]}}}}]}}\n\n")
                    .as_bytes(),
            );
        }
        let calls = a.response()["message"]["tool_calls"].clone();
        assert_eq!(calls.as_array().map(Vec::len), Some(2), "{calls}");
        assert_eq!(
            (
                &calls[0]["id"],
                &calls[0]["function"]["name"],
                &calls[0]["function"]["arguments"]
            ),
            (&json!("c1"), &json!("read"), &json!("{\"p\":\"a\"}"))
        );
        assert_eq!(
            (&calls[1]["id"], &calls[1]["function"]["arguments"]),
            (&json!("c2"), &json!("{\"p\":\"b\"}"))
        );
        // A Claude Code harness gets two tool_use blocks.
        let mut t = anthropic::ChatToMessages::new("m");
        let mut out = String::new();
        for d in [
            r#"{"id":"c1","function":{"name":"read","arguments":"{}"}}"#,
            r#"{"id":"c2","function":{"name":"grep","arguments":"{}"}}"#,
        ] {
            out += &String::from_utf8(
                t.feed(
                    format!("data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{d}]}}}}]}}\n\n")
                        .as_bytes(),
                ),
            )
            .unwrap();
        }
        assert_eq!(out.matches("\"type\":\"tool_use\"").count(), 2, "{out}");
    }

    #[test]
    fn a_cut_stream_gets_estimated_usage() {
        let req = json!({"messages": [{"role": "user", "content": "x".repeat(4000)}]});
        let mut r = json!({"message": {"content": "y".repeat(400)}, "usage": null});
        assert!(estimate_usage(&mut r, &req));
        let u = &r["usage"];
        assert!(u["prompt_tokens"].as_u64().unwrap() >= 1000, "{u}");
        assert_eq!(u["completion_tokens"], 100);
        let mut r = json!({"message": {}, "usage": {"prompt_tokens": 7}});
        assert!(estimate_usage(&mut r, &req));
        assert_eq!(
            (
                &r["usage"]["prompt_tokens"],
                &r["usage"]["completion_tokens"]
            ),
            (&json!(7), &json!(0)),
            "a count the provider sent stays"
        );
        let mut r = json!({"message": {}, "usage": {"cost": 0.01}});
        assert!(
            !estimate_usage(&mut r, &req),
            "a cost the provider sent stays"
        );
    }

    /// A harness that drops a stream midway still gets its call recorded and counted against the budget.
    #[tokio::test]
    async fn a_stream_the_client_drops_is_still_reported() {
        let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen = calls.clone();
        let daemon = Router::new()
            .route(
                "/v1/calls",
                post(move |axum::Json(v): axum::Json<Value>| async move {
                    seen.lock().unwrap().push(v);
                    "{}"
                }),
            )
            .route("/v1/calls/mark", post(|| async { "{}" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, daemon).await });
        let mut prices = HashMap::new();
        prices.insert(
            "up/m".to_string(),
            Price {
                input: 1.0,
                output: 2.0,
                cached_input: None,
                cache_write: None,
            },
        );
        let p = Arc::new(Proxy {
            http: reqwest::Client::new(),
            oozd: format!("http://{addr}"),
            key: "k".into(),
            rt: Mutex::new(Runtime {
                env: HashMap::new(),
                prices,
            }),
            reload: None,
            cache: Mutex::new(HashMap::new()),
            warned: Mutex::new(Default::default()),
            rejected: Mutex::new(HashMap::new()),
        });
        let req = json!({"messages": [{"role": "user", "content": "x".repeat(4000)}]});
        let chunk =
            Bytes::from_static(b"data: {\"choices\":[{\"delta\":{\"content\":\"Hello th\"}}]}\n\n");
        let mut st = StreamState {
            up: Box::pin(futures_util::stream::iter(vec![Ok(chunk.clone())])),
            acc: Acc::default(),
            conv: Conv::new(None, Front::Chat),
            t0: Instant::now(),
            ttft: None,
            fin: Some((p.clone(), "s1".into(), "tok".into(), "up/m".into(), req)),
            ended: false,
            _inflight: Inflight::start(p.clone(), "s1"),
        };
        st.conv.step(&chunk, &mut st.acc);
        drop(st);
        let t0 = Instant::now();
        while calls.lock().unwrap().is_empty() && t0.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "one record");
        let c = &calls[0];
        assert_eq!(c["response"]["message"]["content"], "Hello th");
        assert_eq!(c["meta"]["broken"], "the client went away before the end");
        assert_eq!(c["meta"]["usage_estimated"], true);
        assert!(
            c["response"]["usage"]["cost"].as_f64().unwrap() > 0.0,
            "{c}"
        );
    }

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
