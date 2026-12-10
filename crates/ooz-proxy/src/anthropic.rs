//! Anthropic's Messages API, both ways.
//!
//! Upstream: a harness that speaks OpenAI Chat on a route whose provider speaks Messages (`api = "anthropic-messages"`,
//! the built-in `anthropic`): the request becomes a Messages request (with prompt caching), the answer and its stream
//! become OpenAI Chat again. Downstream: a harness that speaks Messages (Claude Code) on a route that speaks OpenAI
//! Chat: the other way round. Entries stay OpenAI Chat either way, so a record is the same whoever made the call.
//!
//! Thinking blocks are not carried over to OpenAI Chat: a Chat harness cannot send them back, and the API accepts a
//! history with all of them removed (the model then answers without its earlier reasoning).

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The `anthropic-version` header sent upstream when the harness gives none.
pub const VERSION: &str = "2023-06-01";
/// `max_tokens` for a Chat request that gives none (Messages requires one; thinking counts against it).
pub const DEFAULT_MAX_TOKENS: u64 = 32000;

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

// ---------- OpenAI Chat request → Messages request ----------

/// One Chat content part (or a whole string) as Messages content blocks.
fn chat_parts_to_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(s) if s.is_empty() => Vec::new(),
        Value::String(s) => vec![json!({"type": "text", "text": s})],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p["type"].as_str() {
                Some("text") => Some(json!({"type": "text", "text": p["text"].as_str().unwrap_or("")})),
                Some("image_url") => {
                    let url = p.pointer("/image_url/url").and_then(Value::as_str).unwrap_or("");
                    Some(match url.strip_prefix("data:").and_then(|r| r.split_once(";base64,")) {
                        Some((media, data)) => {
                            json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}})
                        }
                        None => json!({"type": "image", "source": {"type": "url", "url": url}}),
                    })
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A Chat Completions request as a Messages request for `model`.
pub fn chat_to_messages(req: &Value, model: &str) -> Value {
    let mut system: Vec<Value> = Vec::new();
    let mut msgs: Vec<(String, Vec<Value>)> = Vec::new();
    let push = |role: &str, blocks: Vec<Value>, msgs: &mut Vec<(String, Vec<Value>)>| {
        if blocks.is_empty() {
            return;
        }
        // Messages wants user and assistant turns in turn: merge neighbours of one role (tool results and the text
        // after them become one user turn).
        match msgs.last_mut() {
            Some((r, b)) if r == role => b.extend(blocks),
            _ => msgs.push((role.to_string(), blocks)),
        }
    };
    for m in req["messages"].as_array().into_iter().flatten() {
        match m["role"].as_str().unwrap_or("") {
            "system" | "developer" => {
                let t = text_of(&m["content"]);
                if !t.is_empty() {
                    system.push(json!({"type": "text", "text": t}));
                }
            }
            "assistant" => {
                let mut blocks = chat_parts_to_blocks(&m["content"]);
                for tc in m["tool_calls"].as_array().into_iter().flatten() {
                    let args = tc
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let input: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({}));
                    blocks.push(json!({
                        "type": "tool_use", "id": tc["id"],
                        "name": tc.pointer("/function/name").cloned().unwrap_or(json!("")),
                        "input": if input.is_object() { input } else { json!({}) },
                    }));
                }
                push("assistant", blocks, &mut msgs);
            }
            "tool" => {
                let block = json!({"type": "tool_result", "tool_use_id": m["tool_call_id"], "content": text_of(&m["content"])});
                push("user", vec![block], &mut msgs);
            }
            _ => {
                let blocks = chat_parts_to_blocks(&m["content"]);
                push("user", blocks, &mut msgs);
            }
        }
    }
    let mut out = json!({
        "model": model,
        "max_tokens": req.get("max_completion_tokens").or(req.get("max_tokens")).and_then(Value::as_u64).unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": msgs.into_iter().map(|(role, content)| json!({"role": role, "content": content})).collect::<Vec<_>>(),
        // Prompt caching: the growing conversation, and the system prompt below.
        "cache_control": {"type": "ephemeral"},
    });
    if let Some(last) = system.last_mut() {
        last["cache_control"] = json!({"type": "ephemeral"});
    }
    if !system.is_empty() {
        out["system"] = Value::Array(system);
    }
    let tools: Vec<Value> = req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let f = t.get("function")?;
            Some(json!({
                "name": f["name"], "description": f.get("description").cloned().unwrap_or(json!("")),
                "input_schema": f.get("parameters").cloned().unwrap_or(json!({"type": "object", "properties": {}})),
            }))
        })
        .collect();
    if !tools.is_empty() {
        out["tools"] = Value::Array(tools);
        // Forcing a tool is refused by the newest models (400): "auto", and "none" where asked.
        out["tool_choice"] = if req["tool_choice"] == "none" {
            json!({"type": "none"})
        } else {
            json!({"type": "auto"})
        };
    }
    if req["stream"] == true {
        out["stream"] = json!(true);
    }
    match &req["stop"] {
        Value::String(s) => out["stop_sequences"] = json!([s]),
        Value::Array(a) if !a.is_empty() => out["stop_sequences"] = json!(a),
        _ => {}
    }
    if let Some(e) = req["reasoning_effort"].as_str() {
        out["output_config"] = json!({"effort": e});
    }
    // temperature, top_p and top_k are left out: the newest models answer 400 to any value but the default.
    out
}

// ---------- Messages answer → OpenAI Chat ----------

fn finish_of(stop_reason: &str) -> &'static str {
    match stop_reason {
        "max_tokens" | "model_context_window_exceeded" => "length",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        _ => "stop",
    }
}

fn stop_of(finish: &str) -> &'static str {
    match finish {
        "length" => "max_tokens",
        "tool_calls" | "function_call" => "tool_use",
        "content_filter" => "refusal",
        _ => "end_turn",
    }
}

/// What a provider says a call cost, in the `usage` of its answer. A Messages answer carries these under the same
/// names as a Chat answer (OpenRouter's Messages endpoint sends `cost`, `cost_details` and `is_byok`), so they pass
/// through `usage_to_chat` as they are and `call_cost` reads them before `[prices]`.
const COST_FIELDS: &[&str] = &[
    "cost",
    "estimated_cost",
    "cost_in_usd_ticks",
    "cost_details",
    "is_byok",
];

/// Messages usage in OpenAI Chat's terms: `prompt_tokens` counts all input (Anthropic's `input_tokens` is only the
/// part not served from or written to its cache), `cached_tokens` the cache reads; cache writes keep their name, and
/// so does the cost the provider reported (`COST_FIELDS`).
pub fn usage_to_chat(u: &Value) -> Value {
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (input, written, read, out) = (
        n("input_tokens"),
        n("cache_creation_input_tokens"),
        n("cache_read_input_tokens"),
        n("output_tokens"),
    );
    let prompt = input + written + read;
    let mut chat = json!({
        "prompt_tokens": prompt, "completion_tokens": out, "total_tokens": prompt + out,
        "prompt_tokens_details": {"cached_tokens": read},
        "cache_creation_input_tokens": written,
    });
    for k in COST_FIELDS {
        if let Some(v) = u.get(*k).filter(|v| !v.is_null()) {
            chat[*k] = v.clone();
        }
    }
    chat
}

/// A whole Messages answer as a Chat Completions answer.
pub fn messages_to_chat_response(resp: &Value) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls = Vec::new();
    for b in resp["content"].as_array().into_iter().flatten() {
        match b["type"].as_str() {
            Some("text") => text.push_str(b["text"].as_str().unwrap_or("")),
            Some("thinking") => reasoning.push_str(b["thinking"].as_str().unwrap_or("")),
            Some("tool_use") => calls.push(json!({
                "id": b["id"], "type": "function",
                "function": {"name": b["name"], "arguments": b["input"].to_string()},
            })),
            _ => {}
        }
    }
    let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
    if !calls.is_empty() {
        msg["tool_calls"] = Value::Array(calls);
    }
    if !reasoning.is_empty() {
        msg["reasoning_content"] = json!(reasoning);
    }
    let mut chat = json!({
        "id": resp["id"], "object": "chat.completion", "model": resp["model"],
        "choices": [{"index": 0, "message": msg, "finish_reason": finish_of(resp["stop_reason"].as_str().unwrap_or(""))}],
        "usage": usage_to_chat(&resp["usage"]),
    });
    // A router names the host that served the call (OpenRouter: `provider`); Anthropic's own API does not.
    if let Some(p) = resp.get("provider").filter(|p| !p.is_null()) {
        chat["provider"] = p.clone();
    }
    chat
}

/// SSE lines → the JSON of each `data:` line, kept across chunks. A line is decoded only when it is whole, so a
/// character split between two network chunks stays whole. Every stream the proxy reads goes through it.
#[derive(Default)]
pub(crate) struct Sse {
    buf: Vec<u8>,
    /// Tool calls streamed without an `index` so far, and the `id` of the last one.
    calls: u64,
    last_id: String,
}

impl Sse {
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<Value> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&raw);
            if let Some(d) = line.trim().strip_prefix("data:") {
                let d = d.trim();
                if d == "[DONE]" {
                    out.push(json!({"type": "[DONE]"}));
                } else if let Ok(mut v) = serde_json::from_str::<Value>(d) {
                    self.number_tool_calls(&mut v);
                    out.push(v);
                }
            }
        }
        out
    }

    /// OpenAI's stream numbers the tool calls of a Chat chunk (`index`); some compatible upstreams (versions of
    /// Gemini's and Ollama's endpoints) leave it out, and parallel calls would run together. There a delta with a new
    /// `id` starts the next call and one without an `id` continues the last.
    fn number_tool_calls(&mut self, v: &mut Value) {
        let Some(calls) = v
            .pointer_mut("/choices/0/delta/tool_calls")
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        for tc in calls.iter_mut().filter_map(Value::as_object_mut) {
            if tc.get("index").is_some_and(Value::is_u64) {
                continue;
            }
            let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
            if self.calls == 0 || (!id.is_empty() && !self.last_id.is_empty() && id != self.last_id)
            {
                self.calls += 1;
                self.last_id = id.to_string();
            } else if self.last_id.is_empty() {
                self.last_id = id.to_string();
            }
            tc.insert("index".into(), json!(self.calls - 1));
        }
    }
}

fn chat_chunk(
    id: &Value,
    model: &Value,
    provider: &Value,
    delta: Value,
    finish: Value,
    usage: Option<Value>,
) -> String {
    let mut c = json!({"id": id, "object": "chat.completion.chunk", "model": model,
                       "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]});
    if !provider.is_null() {
        c["provider"] = provider.clone();
    }
    if let Some(u) = usage {
        c["usage"] = u;
    }
    format!("data: {c}\n\n")
}

/// A Messages stream turned into a Chat Completions stream, as it comes.
#[derive(Default)]
pub struct MessagesToChat {
    sse: Sse,
    id: Value,
    model: Value,
    /// The host that served the call, when the upstream names it (OpenRouter's `message.provider`).
    provider: Value,
    usage: Map<String, Value>,
    stop: String,
    /// Content block index → tool call index, for tool_use blocks.
    tools: BTreeMap<u64, u64>,
    done: bool,
}

impl MessagesToChat {
    /// Feed upstream bytes; returns the Chat stream bytes to send on.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = String::new();
        for ev in self.sse.feed(chunk) {
            match ev["type"].as_str().unwrap_or("") {
                "message_start" => {
                    self.id = ev.pointer("/message/id").cloned().unwrap_or(Value::Null);
                    self.model = ev.pointer("/message/model").cloned().unwrap_or(Value::Null);
                    self.provider = ev
                        .pointer("/message/provider")
                        .cloned()
                        .unwrap_or(Value::Null);
                    if let Some(u) = ev.pointer("/message/usage").and_then(Value::as_object) {
                        self.usage.extend(u.clone());
                    }
                    out += &chat_chunk(
                        &self.id,
                        &self.model,
                        &self.provider,
                        json!({"role": "assistant", "content": ""}),
                        Value::Null,
                        None,
                    );
                }
                "content_block_start" => {
                    let b = &ev["content_block"];
                    if b["type"] == "tool_use" {
                        let k = self.tools.len() as u64;
                        self.tools.insert(ev["index"].as_u64().unwrap_or(0), k);
                        out += &chat_chunk(
                            &self.id,
                            &self.model,
                            &self.provider,
                            json!({"tool_calls": [{
                                "index": k, "id": b["id"], "type": "function",
                                "function": {"name": b["name"], "arguments": ""},
                            }]}),
                            Value::Null,
                            None,
                        );
                    }
                }
                "content_block_delta" => {
                    let d = &ev["delta"];
                    let delta = match d["type"].as_str() {
                        Some("text_delta") => Some(json!({"content": d["text"]})),
                        Some("thinking_delta") => Some(json!({"reasoning_content": d["thinking"]})),
                        Some("input_json_delta") => self.tools.get(&ev["index"].as_u64().unwrap_or(0)).map(|k| {
                            json!({"tool_calls": [{"index": k, "function": {"arguments": d["partial_json"]}}]})
                        }),
                        _ => None,
                    };
                    if let Some(delta) = delta {
                        out += &chat_chunk(
                            &self.id,
                            &self.model,
                            &self.provider,
                            delta,
                            Value::Null,
                            None,
                        );
                    }
                }
                "message_delta" => {
                    if let Some(s) = ev.pointer("/delta/stop_reason").and_then(Value::as_str) {
                        self.stop = s.to_string();
                    }
                    if let Some(u) = ev["usage"].as_object() {
                        for (k, v) in u {
                            if !v.is_null() {
                                self.usage.insert(k.clone(), v.clone());
                            }
                        }
                    }
                }
                "message_stop" => out += &self.finish(),
                "error" => {
                    out += &format!("data: {}\n\n", json!({"error": ev["error"]}));
                    self.done = true;
                }
                _ => {}
            }
        }
        out.into_bytes()
    }

    fn finish(&mut self) -> String {
        if self.done {
            return String::new();
        }
        self.done = true;
        let usage = usage_to_chat(&Value::Object(self.usage.clone()));
        chat_chunk(
            &self.id,
            &self.model,
            &self.provider,
            json!({}),
            json!(finish_of(&self.stop)),
            Some(usage),
        ) + "data: [DONE]\n\n"
    }
}

// ---------- Messages request → OpenAI Chat request ----------

fn result_text(b: &Value) -> String {
    let t = text_of(&b["content"]);
    if b["is_error"] == true {
        format!("Error: {t}")
    } else {
        t
    }
}

/// A Messages request as a Chat Completions request (a Messages harness on an OpenAI Chat route).
pub fn messages_to_chat(req: &Value) -> Value {
    let mut msgs: Vec<Value> = Vec::new();
    let system = text_of(&req["system"]);
    if !system.is_empty() {
        msgs.push(json!({"role": "system", "content": system}));
    }
    for m in req["messages"].as_array().into_iter().flatten() {
        let role = m["role"].as_str().unwrap_or("user");
        let blocks: Vec<Value> = match &m["content"] {
            Value::String(s) => vec![json!({"type": "text", "text": s})],
            Value::Array(a) => a.clone(),
            _ => Vec::new(),
        };
        if role == "assistant" {
            let text: String = blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect();
            let calls: Vec<Value> = blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .map(|b| json!({"id": b["id"], "type": "function", "function": {"name": b["name"], "arguments": b["input"].to_string()}}))
                .collect();
            let mut msg = json!({"role": "assistant", "content": if text.is_empty() && !calls.is_empty() { Value::Null } else { json!(text) }});
            if !calls.is_empty() {
                msg["tool_calls"] = Value::Array(calls);
            }
            msgs.push(msg);
            continue;
        }
        // Tool results first, each its own message right after the assistant's calls; then the rest of the turn.
        for b in blocks.iter().filter(|b| b["type"] == "tool_result") {
            msgs.push(json!({"role": "tool", "tool_call_id": b["tool_use_id"], "content": result_text(b)}));
        }
        let parts: Vec<Value> = blocks
            .iter()
            .filter_map(|b| match b["type"].as_str() {
                Some("text") => Some(json!({"type": "text", "text": b["text"]})),
                Some("image") => {
                    let s = &b["source"];
                    let url = match s["type"].as_str() {
                        Some("base64") => format!(
                            "data:{};base64,{}",
                            s["media_type"].as_str().unwrap_or("image/png"),
                            s["data"].as_str().unwrap_or("")
                        ),
                        _ => s["url"].as_str().unwrap_or("").to_string(),
                    };
                    Some(json!({"type": "image_url", "image_url": {"url": url}}))
                }
                _ => None,
            })
            .collect();
        if !parts.is_empty() {
            // A plain string where the turn is only text: every OpenAI-compatible server takes that.
            let content = if parts.iter().all(|p| p["type"] == "text") {
                json!(
                    parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            } else {
                Value::Array(parts)
            };
            msgs.push(json!({"role": "user", "content": content}));
        }
    }
    let mut out = json!({"messages": msgs});
    for k in ["max_tokens", "temperature", "top_p"] {
        if let Some(v) = req.get(k) {
            out[k] = v.clone();
        }
    }
    if req["stream"] == true {
        out["stream"] = json!(true);
    }
    if let Some(s) = req["stop_sequences"].as_array().filter(|a| !a.is_empty()) {
        out["stop"] = json!(s);
    }
    let tools: Vec<Value> = req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        // Custom tools only: Anthropic's own (web search, code execution…) run on Anthropic's servers.
        .filter(|t| t.get("input_schema").is_some())
        .map(|t| json!({"type": "function", "function": {
            "name": t["name"], "description": t.get("description").cloned().unwrap_or(json!("")),
            "parameters": t["input_schema"],
        }}))
        .collect();
    if !tools.is_empty() {
        out["tools"] = Value::Array(tools);
        out["tool_choice"] = match req.pointer("/tool_choice/type").and_then(Value::as_str) {
            Some("any") => json!("required"),
            Some("none") => json!("none"),
            Some("tool") => {
                json!({"type": "function", "function": {"name": req.pointer("/tool_choice/name")}})
            }
            _ => json!("auto"),
        };
    }
    out
}

// ---------- OpenAI Chat answer → Messages ----------

/// Chat usage in Messages' terms (`input_tokens` without the cached part).
fn usage_to_messages(u: &Value) -> Value {
    let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let cached = n("/prompt_tokens_details/cached_tokens");
    json!({
        "input_tokens": n("/prompt_tokens").saturating_sub(cached),
        "cache_read_input_tokens": cached, "cache_creation_input_tokens": 0,
        "output_tokens": n("/completion_tokens"),
    })
}

fn msg_id(id: &Value) -> Value {
    json!(format!("msg_{}", id.as_str().unwrap_or("ooz")))
}

/// A whole Chat Completions answer as a Messages answer.
pub fn chat_to_messages_response(resp: &Value, model: &str) -> Value {
    let m = resp
        .pointer("/choices/0/message")
        .cloned()
        .unwrap_or(json!({}));
    let mut content = Vec::new();
    let text = text_of(&m["content"]);
    if !text.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    for tc in m["tool_calls"].as_array().into_iter().flatten() {
        let args = tc
            .pointer("/function/arguments")
            .and_then(Value::as_str)
            .unwrap_or("{}");
        content.push(json!({
            "type": "tool_use", "id": tc["id"], "name": tc.pointer("/function/name"),
            "input": serde_json::from_str::<Value>(args).unwrap_or_else(|_| json!({})),
        }));
    }
    let finish = resp
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .unwrap_or("stop");
    json!({
        "id": msg_id(&resp["id"]), "type": "message", "role": "assistant", "model": model, "content": content,
        "stop_reason": stop_of(finish), "stop_sequence": null, "usage": usage_to_messages(&resp["usage"]),
    })
}

pub(crate) fn event(kind: &str, data: Value) -> String {
    format!("event: {kind}\ndata: {data}\n\n")
}

/// A Chat Completions stream turned into a Messages stream, as it comes.
pub struct ChatToMessages {
    sse: Sse,
    model: String,
    started: bool,
    /// The open content block: its index and whether it is text (else a tool call, by its Chat index).
    open: Option<(u64, Option<u64>)>,
    next: u64,
    finish: String,
    usage: Value,
    done: bool,
}

impl ChatToMessages {
    pub fn new(model: &str) -> ChatToMessages {
        ChatToMessages {
            sse: Sse::default(),
            model: model.to_string(),
            started: false,
            open: None,
            next: 0,
            finish: String::new(),
            usage: Value::Null,
            done: false,
        }
    }

    fn close(&mut self) -> String {
        match self.open.take() {
            Some((i, _)) => event(
                "content_block_stop",
                json!({"type": "content_block_stop", "index": i}),
            ),
            None => String::new(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = String::new();
        for v in self.sse.feed(chunk) {
            if v["type"] == "[DONE]" {
                out += &self.finish();
                continue;
            }
            if !self.started {
                self.started = true;
                out += &event(
                    "message_start",
                    json!({"type": "message_start", "message": {
                        "id": msg_id(&v["id"]), "type": "message", "role": "assistant", "model": self.model, "content": [],
                        "stop_reason": null, "stop_sequence": null,
                        "usage": {"input_tokens": 0, "output_tokens": 0},
                    }}),
                );
            }
            if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                self.usage = u.clone();
            }
            let Some(choice) = v.pointer("/choices/0") else {
                continue;
            };
            if let Some(f) = choice["finish_reason"].as_str() {
                self.finish = f.to_string();
            }
            let d = &choice["delta"];
            if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
                if !matches!(self.open, Some((_, None))) {
                    out += &self.close();
                    let i = self.next;
                    self.next += 1;
                    self.open = Some((i, None));
                    out += &event(
                        "content_block_start",
                        json!({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}}),
                    );
                }
                let i = self.open.map(|o| o.0).unwrap_or(0);
                out += &event(
                    "content_block_delta",
                    json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": t}}),
                );
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let k = tc["index"].as_u64().unwrap_or(0);
                if self.open.map(|o| o.1) != Some(Some(k)) {
                    out += &self.close();
                    let i = self.next;
                    self.next += 1;
                    self.open = Some((i, Some(k)));
                    out += &event(
                        "content_block_start",
                        json!({"type": "content_block_start", "index": i, "content_block": {
                            "type": "tool_use", "id": tc["id"], "name": tc.pointer("/function/name"), "input": {},
                        }}),
                    );
                }
                if let Some(a) = tc
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .filter(|a| !a.is_empty())
                {
                    let i = self.open.map(|o| o.0).unwrap_or(0);
                    out += &event(
                        "content_block_delta",
                        json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": a}}),
                    );
                }
            }
        }
        out.into_bytes()
    }

    /// The end of the stream (`[DONE]`, or the upstream closing without it).
    pub fn finish(&mut self) -> String {
        if self.done || !self.started {
            return String::new();
        }
        self.done = true;
        let mut out = self.close();
        let usage = usage_to_messages(&self.usage);
        out += &event(
            "message_delta",
            json!({"type": "message_delta",
            "delta": {"stop_reason": stop_of(&self.finish), "stop_sequence": null}, "usage": usage}),
        );
        out += &event("message_stop", json!({"type": "message_stop"}));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_request_to_messages() {
        let req = json!({
            "model": "x", "stream": true, "temperature": 0.0, "max_tokens": 1000,
            "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "list files"},
                {"role": "assistant", "content": "", "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "bash", "arguments": "{\"cmd\": \"ls\"}"}},
                    {"id": "c2", "type": "function", "function": {"name": "bash", "arguments": "{\"cmd\": \"pwd\"}"}}]},
                {"role": "tool", "tool_call_id": "c1", "content": "a.txt"},
                {"role": "tool", "tool_call_id": "c2", "content": "/work"},
                {"role": "user", "content": "and now?"}
            ],
            "tools": [{"type": "function", "function": {"name": "bash", "description": "run", "parameters": {"type": "object"}}}],
            "tool_choice": "required"
        });
        let m = chat_to_messages(&req, "claude-haiku-5-5");
        assert_eq!(m["model"], "claude-haiku-5-5");
        assert_eq!(m["system"][0]["text"], "be brief");
        assert_eq!(m["system"][0]["cache_control"]["type"], "ephemeral");
        assert!(m.get("temperature").is_none());
        let msgs = m["messages"].as_array().unwrap();
        assert_eq!(
            msgs.len(),
            3,
            "user, assistant, then one user turn: both results and the text"
        );
        assert_eq!(msgs[1]["content"][1]["input"]["cmd"], "pwd");
        assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
        assert_eq!(msgs[2]["content"][1]["tool_use_id"], "c2");
        assert_eq!(msgs[2]["content"][2]["text"], "and now?");
        assert_eq!(m["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(
            m["tool_choice"]["type"], "auto",
            "forcing is refused by the newest models"
        );
    }

    #[test]
    fn messages_answer_to_chat() {
        let resp = json!({"id": "msg_1", "model": "claude", "stop_reason": "tool_use",
            "content": [{"type": "thinking", "thinking": "hmm", "signature": "s"}, {"type": "text", "text": "ok"},
                        {"type": "tool_use", "id": "t1", "name": "bash", "input": {"cmd": "ls"}}],
            "usage": {"input_tokens": 10, "cache_creation_input_tokens": 100, "cache_read_input_tokens": 1000, "output_tokens": 5}});
        let c = messages_to_chat_response(&resp);
        assert_eq!(c["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(c["choices"][0]["message"]["content"], "ok");
        assert_eq!(
            c["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"cmd\":\"ls\"}"
        );
        assert_eq!(c["usage"]["prompt_tokens"], 1110);
        assert_eq!(c["usage"]["prompt_tokens_details"]["cached_tokens"], 1000);
        assert_eq!(c["usage"]["cache_creation_input_tokens"], 100);
    }

    /// A provider that reports what a call cost on its Messages endpoint (OpenRouter's `usage.cost`, as its answers
    /// looked on 2026-12-10) is read like one that reports it on Chat: the cost and the host that served the call
    /// reach the record, from a whole answer and from a stream, where the numbers come in `message_delta`.
    #[test]
    fn messages_cost_and_provider_reach_the_chat_form() {
        let usage = json!({"input_tokens": 38, "output_tokens": 17, "cache_creation_input_tokens": null,
            "cache_read_input_tokens": 0, "cost": 8.65e-06, "is_byok": false,
            "cost_details": {"upstream_inference_cost": 8.65e-06}});
        let resp = json!({"id": "gen-1", "model": "deepseek/deepseek-v4.1-flash-1017", "provider": "Relace",
            "stop_reason": "end_turn", "content": [{"type": "text", "text": "pong"}], "usage": usage});
        let c = messages_to_chat_response(&resp);
        assert_eq!(c["usage"]["cost"], 8.65e-06);
        assert_eq!(
            c["usage"]["cost_details"]["upstream_inference_cost"],
            8.65e-06
        );
        assert_eq!(c["usage"]["is_byok"], false);
        assert_eq!(c["usage"]["prompt_tokens"], 38);
        assert_eq!(c["provider"], "Relace");
        assert_eq!(
            crate::call_cost(&c["usage"], None),
            Some((8.65e-06, "provider"))
        );
        // Anthropic's own answers have neither: nothing is made up, and `[prices]` stays the source.
        let plain = messages_to_chat_response(
            &json!({"id": "m", "model": "claude", "stop_reason": "end_turn",
            "content": [], "usage": {"input_tokens": 1000, "output_tokens": 500}}),
        );
        assert!(plain["usage"].get("cost").is_none() && plain.get("provider").is_none());
        let price = crate::Price {
            input: 1.0,
            output: 2.0,
            cached_input: None,
            cache_write: None,
        };
        assert_eq!(
            crate::call_cost(&plain["usage"], Some(&price)),
            Some((0.002, "prices"))
        );

        let up = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"gen-2\",\"model\":\"m\",\"provider\":\"Fireworks\",\"usage\":{\"input_tokens\":0,\"output_tokens\":0,\"cache_read_input_tokens\":null,\"speed\":\"standard\"}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"pong\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":38,\"output_tokens\":20,\"cache_read_input_tokens\":0,\"cost\":1.77e-05,\"is_byok\":false,\"cost_details\":{\"upstream_inference_cost\":1.77e-05}}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        );
        let out = MessagesToChat::default().feed(up.as_bytes());
        let chat = crate::assemble_stream(&out);
        assert_eq!(chat["message"]["content"], "pong");
        assert_eq!(chat["provider"], "Fireworks");
        assert_eq!(
            (
                &chat["usage"]["prompt_tokens"],
                &chat["usage"]["completion_tokens"]
            ),
            (&json!(38), &json!(20))
        );
        assert_eq!(
            crate::call_cost(&chat["usage"], None),
            Some((1.77e-05, "provider"))
        );
    }

    #[test]
    fn messages_stream_to_chat() {
        let up = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"claude\",\"usage\":{\"input_tokens\":3,\"cache_read_input_tokens\":7,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"bash\",\"input\":{}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"cmd\\\":\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"ls\\\"}\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        );
        let mut t = MessagesToChat::default();
        // Fed in two pieces, cut in the middle of a line.
        let (a, b) = up.split_at(200);
        let mut out = t.feed(a.as_bytes());
        out.extend(t.feed(b.as_bytes()));
        let out = String::from_utf8(out).unwrap();
        assert!(out.ends_with("data: [DONE]\n\n"));
        let chat = crate::assemble_stream(out.as_bytes());
        assert_eq!(chat["message"]["content"], "hi");
        assert_eq!(
            chat["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"cmd\":\"ls\"}"
        );
        assert_eq!(chat["finish_reason"], "tool_calls");
        assert_eq!(chat["usage"]["prompt_tokens"], 10);
        assert_eq!(chat["usage"]["completion_tokens"], 9);
    }

    #[test]
    fn messages_request_to_chat() {
        let req = json!({"model": "claude-x", "max_tokens": 500, "stream": true,
            "system": [{"type": "text", "text": "you are Claude Code", "cache_control": {"type": "ephemeral"}}],
            "messages": [
                {"role": "user", "content": "fix it"},
                {"role": "assistant", "content": [{"type": "thinking", "thinking": "x", "signature": "s"},
                    {"type": "text", "text": "looking"}, {"type": "tool_use", "id": "t1", "name": "Read", "input": {"path": "a"}}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "body"}]},
                    {"type": "text", "text": "go on"}]}
            ],
            "tools": [{"name": "Read", "description": "read", "input_schema": {"type": "object"}},
                      {"type": "web_search_20260209", "name": "web_search"}],
            "tool_choice": {"type": "auto"}});
        let c = messages_to_chat(&req);
        let m = c["messages"].as_array().unwrap();
        assert_eq!(
            m[0],
            json!({"role": "system", "content": "you are Claude Code"})
        );
        assert_eq!(
            m[2]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
        assert_eq!(m[2]["content"], "looking");
        assert_eq!(
            m[3],
            json!({"role": "tool", "tool_call_id": "t1", "content": "body"})
        );
        assert_eq!(m[4], json!({"role": "user", "content": "go on"}));
        assert_eq!(
            c["tools"].as_array().unwrap().len(),
            1,
            "server tools are left out"
        );
        assert_eq!(c["max_tokens"], 500);
    }

    #[test]
    fn chat_stream_to_messages() {
        let up = concat!(
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"t1\",\"function\":{\"name\":\"Read\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"c1\",\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":4,\"prompt_tokens_details\":{\"cached_tokens\":5}}}\n\n",
            "data: [DONE]\n\n",
        );
        let mut t = ChatToMessages::new("claude-x");
        let out = String::from_utf8(t.feed(up.as_bytes())).unwrap();
        let kinds: Vec<&str> = out
            .lines()
            .filter_map(|l| l.strip_prefix("event: "))
            .collect();
        assert_eq!(
            kinds,
            [
                "message_start",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop"
            ]
        );
        assert!(out.contains("\"stop_reason\":\"tool_use\""));
        assert!(
            out.contains("\"input_tokens\":15") && out.contains("\"cache_read_input_tokens\":5")
        );
        // Its own assembler (used for the call record) reads it back.
        let mut back = MessagesToChat::default();
        let chat = crate::assemble_stream(&back.feed(out.as_bytes()));
        assert_eq!(
            chat["message"]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
    }
}
