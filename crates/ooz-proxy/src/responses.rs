//! OpenAI's Responses API on the proxy (`/v1/responses`, the only API Codex CLI speaks since its 0.95.0): a request
//! becomes OpenAI Chat, which goes to the route like any other call (and on to Anthropic's Messages API for Claude);
//! the answer and its stream become Responses again.
//!
//! Stateless: the harness sends the whole conversation every time (`store: false`), as Codex does over HTTP; a request
//! that points at a stored one (`previous_response_id`) is refused. Reasoning items from earlier turns are left out
//! (their encrypted content is for OpenAI's servers only), and so are tools the proxy cannot run anywhere (hosted web
//! search, tool search). Freeform (`custom`) tools become function tools with one string argument, `input`. A
//! `namespace` tool (Codex wraps each MCP server's tools in one) becomes its function tools named `NS__name`, and a
//! call to one goes back as a `function_call` with `namespace` set, as Codex routes it.

use crate::anthropic::{Sse, event};
use serde_json::{Value, json};

/// What the answer needs from the request: the model name the harness asked for and its freeform tools, whose calls
/// go back as `custom_tool_call` items.
#[derive(Clone, Default)]
pub struct Ctx {
    pub model: String,
    /// Freeform tools, by their name in the Chat request.
    pub custom: Vec<String>,
    /// Tools inside a namespace: (name in the Chat request, namespace, name).
    pub namespaced: Vec<(String, String, String)>,
}

/// A namespaced tool's name in the Chat request: `mcp__ooz__` + `whoami` → `mcp__ooz__whoami`, `ns` + `x` → `ns__x`.
fn flat(ns: &str, name: &str) -> String {
    if ns.ends_with('_') {
        format!("{ns}{name}")
    } else {
        format!("{ns}__{name}")
    }
}

/// Every tool as (its name in the Chat request, the tool, its namespace if it is in one).
fn flat_tools(req: &Value) -> Vec<(String, Value, Option<String>)> {
    let mut out = Vec::new();
    for t in tools_of(req) {
        if t["type"] == "namespace" {
            let ns = t["name"].as_str().unwrap_or("").to_string();
            for inner in t["tools"].as_array().into_iter().flatten() {
                let name = inner["name"].as_str().unwrap_or("");
                let mut tool = inner.clone();
                let about = t["description"].as_str().unwrap_or("").trim();
                if !about.is_empty() {
                    let own = inner["description"].as_str().unwrap_or("");
                    tool["description"] = json!(format!("{about} {own}").trim().to_string());
                }
                out.push((flat(&ns, name), tool, Some(ns.clone())));
            }
        } else {
            out.push((t["name"].as_str().unwrap_or("").to_string(), t, None));
        }
    }
    out
}

pub fn ctx_of(req: &Value) -> Ctx {
    let tools = flat_tools(req);
    Ctx {
        model: req["model"].as_str().unwrap_or("").to_string(),
        custom: tools
            .iter()
            .filter(|(_, t, _)| t["type"] == "custom")
            .map(|(n, _, _)| n.clone())
            .collect(),
        namespaced: tools
            .iter()
            .filter_map(|(n, t, ns)| {
                Some((n.clone(), ns.clone()?, t["name"].as_str()?.to_string()))
            })
            .collect(),
    }
}

/// The request's tools, with those an `additional_tools` input item carries.
fn tools_of(req: &Value) -> Vec<Value> {
    let mut tools: Vec<Value> = req["tools"].as_array().cloned().unwrap_or_default();
    for it in req["input"].as_array().into_iter().flatten() {
        if it["type"] == "additional_tools" {
            tools.extend(it["tools"].as_array().cloned().unwrap_or_default());
        }
    }
    tools
}

/// The text of a Responses content value: a string, or parts with `text`.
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

/// A user message's content for Chat: a string when it is only text, else parts with images.
fn user_content(content: &Value) -> Value {
    let Value::Array(parts) = content else {
        return json!(text_of(content));
    };
    if parts.iter().all(|p| p["type"] != "input_image") {
        return json!(text_of(content));
    }
    Value::Array(
        parts
            .iter()
            .filter_map(|p| match p["type"].as_str() {
                Some("input_image") => p["image_url"]
                    .as_str()
                    .map(|u| json!({"type": "image_url", "image_url": {"url": u}})),
                _ => p["text"]
                    .as_str()
                    .map(|t| json!({"type": "text", "text": t})),
            })
            .collect(),
    )
}

fn push_tool_call(msgs: &mut Vec<Value>, id: &Value, name: &Value, arguments: String) {
    let call =
        json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments}});
    if let Some(last) = msgs.last_mut().filter(|m| m["role"] == "assistant") {
        match last["tool_calls"].as_array_mut() {
            Some(calls) => calls.push(call),
            None => last["tool_calls"] = json!([call]),
        }
        return;
    }
    msgs.push(json!({"role": "assistant", "content": null, "tool_calls": [call]}));
}

fn push_system(msgs: &mut Vec<Value>, text: String) {
    if text.is_empty() {
        return;
    }
    // Neighbouring instructions (Codex's base prompt, then the developer's) become one system message: some
    // providers take only one.
    if let Some(last) = msgs.last_mut().filter(|m| m["role"] == "system") {
        let joined = format!("{}\n\n{text}", last["content"].as_str().unwrap_or(""));
        last["content"] = json!(joined);
        return;
    }
    msgs.push(json!({"role": "system", "content": text}));
}

fn tool_to_chat(name: &str, t: &Value) -> Option<Value> {
    match t["type"].as_str() {
        Some("function") => Some(json!({"type": "function", "function": {
            "name": name, "description": t["description"].as_str().unwrap_or(""),
            "parameters": t.get("parameters").filter(|p| !p.is_null()).cloned()
                .unwrap_or(json!({"type": "object", "properties": {}})),
        }})),
        Some("custom") => {
            let mut desc = t["description"].as_str().unwrap_or("").to_string();
            let f = &t["format"];
            if f["type"] == "grammar" {
                desc += &format!(
                    "\n\nThe input is freeform text in this {} grammar:\n{}",
                    f["syntax"].as_str().unwrap_or(""),
                    f["definition"].as_str().unwrap_or("")
                );
            }
            Some(json!({"type": "function", "function": {
                "name": name, "description": desc,
                "parameters": {"type": "object", "properties": {"input": {"type": "string", "description": "the freeform input"}},
                               "required": ["input"]},
            }}))
        }
        _ => None,
    }
}

/// A Responses request as an OpenAI Chat request.
pub fn responses_to_chat(req: &Value) -> Value {
    let mut msgs: Vec<Value> = Vec::new();
    if let Some(s) = req["instructions"].as_str() {
        push_system(&mut msgs, s.to_string());
    }
    let items = match &req["input"] {
        Value::String(s) => vec![json!({"type": "message", "role": "user", "content": s})],
        Value::Array(a) => a.clone(),
        _ => Vec::new(),
    };
    for it in &items {
        let kind = it["type"].as_str().unwrap_or(if it.get("role").is_some() {
            "message"
        } else {
            ""
        });
        match kind {
            "message" => match it["role"].as_str().unwrap_or("user") {
                "system" | "developer" => push_system(&mut msgs, text_of(&it["content"])),
                "assistant" => {
                    let text = text_of(&it["content"]);
                    if !text.is_empty() {
                        msgs.push(json!({"role": "assistant", "content": text}));
                    }
                }
                _ => msgs.push(json!({"role": "user", "content": user_content(&it["content"])})),
            },
            "function_call" => push_tool_call(
                &mut msgs,
                &it["call_id"],
                &match it["namespace"].as_str() {
                    Some(ns) => json!(flat(ns, it["name"].as_str().unwrap_or(""))),
                    None => it["name"].clone(),
                },
                it["arguments"].as_str().unwrap_or("{}").to_string(),
            ),
            "custom_tool_call" => push_tool_call(
                &mut msgs,
                &it["call_id"],
                &it["name"],
                json!({"input": it["input"]}).to_string(),
            ),
            "local_shell_call" => push_tool_call(
                &mut msgs,
                it.get("call_id").filter(|c| !c.is_null()).unwrap_or(&it["id"]),
                &json!("local_shell"),
                it["action"].to_string(),
            ),
            "function_call_output" | "custom_tool_call_output" | "local_shell_call_output" => {
                msgs.push(json!({"role": "tool", "tool_call_id": it["call_id"], "content": text_of(&it["output"])}))
            }
            // Reasoning (encrypted for OpenAI's servers), hosted tools' calls, compaction markers, extra tools.
            _ => {}
        }
    }
    let mut out = json!({"model": req["model"], "messages": msgs});
    let tools: Vec<Value> = flat_tools(req)
        .iter()
        .filter_map(|(n, t, _)| tool_to_chat(n, t))
        .collect();
    if !tools.is_empty() {
        out["tools"] = json!(tools);
        if let Some(p) = req.get("parallel_tool_calls").filter(|p| p.is_boolean()) {
            out["parallel_tool_calls"] = p.clone();
        }
        out["tool_choice"] = match &req["tool_choice"] {
            Value::String(s) if ["auto", "none", "required"].contains(&s.as_str()) => json!(s),
            Value::Object(o) if o.get("name").is_some() => {
                json!({"type": "function", "function": {"name": o["name"]}})
            }
            _ => json!("auto"),
        };
    }
    for (from, to) in [
        ("stream", "stream"),
        ("temperature", "temperature"),
        ("top_p", "top_p"),
        ("max_output_tokens", "max_tokens"),
    ] {
        if let Some(v) = req.get(from).filter(|v| !v.is_null()) {
            out[to] = v.clone();
        }
    }
    if let Some(e) = req.pointer("/reasoning/effort").and_then(Value::as_str) {
        out["reasoning_effort"] = json!(e);
    }
    let f = &req["text"]["format"];
    match f["type"].as_str() {
        Some("json_schema") => {
            out["response_format"] = json!({"type": "json_schema", "json_schema": {
                "name": f["name"].as_str().unwrap_or("output"), "schema": f["schema"], "strict": f["strict"],
            }})
        }
        Some("json_object") => out["response_format"] = json!({"type": "json_object"}),
        _ => {}
    }
    out
}

/// Chat's token counts as Responses counts them.
pub fn usage_to_responses(u: &Value) -> Value {
    let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let mut details = json!({"cached_tokens": n("/prompt_tokens_details/cached_tokens")});
    if let Some(w) = u["cache_creation_input_tokens"].as_u64() {
        details["cache_write_tokens"] = json!(w);
    }
    json!({
        "input_tokens": n("/prompt_tokens"), "input_tokens_details": details,
        "output_tokens": n("/completion_tokens"),
        "output_tokens_details": {"reasoning_tokens": n("/completion_tokens_details/reasoning_tokens")},
        "total_tokens": n("/prompt_tokens") + n("/completion_tokens"),
    })
}

fn resp_id(id: &Value) -> String {
    let id = id.as_str().unwrap_or("");
    let id: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("resp_{}", if id.is_empty() { "ooz" } else { &id })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tool_item(ctx: &Ctx, id: String, call_id: &Value, name: &Value, args: &str) -> Value {
    if name
        .as_str()
        .is_some_and(|n| ctx.custom.iter().any(|c| c == n))
    {
        let input = serde_json::from_str::<Value>(args)
            .ok()
            .and_then(|v| v["input"].as_str().map(String::from))
            .unwrap_or_else(|| args.to_string());
        return json!({"type": "custom_tool_call", "id": id, "call_id": call_id, "name": name, "input": input,
                      "status": "completed"});
    }
    let mut item = json!({"type": "function_call", "id": id, "call_id": call_id, "name": name,
           "arguments": if args.is_empty() { "{}" } else { args }, "status": "completed"});
    if let Some((_, ns, inner)) = ctx
        .namespaced
        .iter()
        .find(|(f, _, _)| Some(f.as_str()) == name.as_str())
    {
        item["name"] = json!(inner);
        item["namespace"] = json!(ns);
    }
    item
}

fn status_of(finish: &str) -> (&'static str, Value) {
    match finish {
        "length" => ("incomplete", json!({"reason": "max_output_tokens"})),
        "content_filter" => ("incomplete", json!({"reason": "content_filter"})),
        _ => ("completed", Value::Null),
    }
}

/// A whole Chat answer as a Responses answer.
pub fn chat_to_response(chat: &Value, ctx: &Ctx) -> Value {
    let id = resp_id(&chat["id"]);
    let m = &chat["choices"][0]["message"];
    let mut output = Vec::new();
    let reasoning = m["reasoning_content"]
        .as_str()
        .or(m["reasoning"].as_str())
        .unwrap_or("");
    if !reasoning.is_empty() {
        output.push(json!({"type": "reasoning", "id": format!("rs_{id}"),
                           "summary": [{"type": "summary_text", "text": reasoning}]}));
    }
    let text = text_of(&m["content"]);
    if !text.is_empty() {
        output.push(json!({"type": "message", "id": format!("msg_{id}"), "status": "completed", "role": "assistant",
                           "content": [{"type": "output_text", "text": text, "annotations": []}]}));
    }
    for (k, tc) in m["tool_calls"].as_array().into_iter().flatten().enumerate() {
        output.push(tool_item(
            ctx,
            format!("fc_{id}_{k}"),
            &tc["id"],
            &tc["function"]["name"],
            tc["function"]["arguments"].as_str().unwrap_or(""),
        ));
    }
    let (status, incomplete) =
        status_of(chat["choices"][0]["finish_reason"].as_str().unwrap_or(""));
    json!({
        "id": id, "object": "response", "created_at": now(), "status": status, "incomplete_details": incomplete,
        "model": ctx.model, "output": output, "usage": usage_to_responses(&chat["usage"]),
    })
}

enum Open {
    Reasoning(String),
    Message(String),
    /// A tool call: its Chat index, call ID, name and arguments so far.
    Tool(u64, Value, Value, String),
}

/// A Chat stream turned into a Responses stream, as it comes.
pub struct ChatToResponses {
    sse: Sse,
    ctx: Ctx,
    id: String,
    seq: u64,
    started: bool,
    done: bool,
    created: u64,
    /// The items finished so far, in output order.
    items: Vec<Value>,
    open: Option<Open>,
    finish: String,
    usage: Value,
}

impl ChatToResponses {
    pub fn new(ctx: Ctx) -> ChatToResponses {
        ChatToResponses {
            sse: Sse::default(),
            ctx,
            id: String::new(),
            seq: 0,
            started: false,
            done: false,
            created: now(),
            items: Vec::new(),
            open: None,
            finish: String::new(),
            usage: Value::Null,
        }
    }

    fn ev(&mut self, kind: &str, mut data: Value) -> String {
        data["type"] = json!(kind);
        data["sequence_number"] = json!(self.seq);
        self.seq += 1;
        event(kind, data)
    }

    fn item_id(&self, prefix: &str) -> String {
        format!("{prefix}_{}_{}", self.id, self.items.len())
    }

    fn response(&self, status: &str) -> Value {
        json!({"id": self.id, "object": "response", "created_at": self.created, "status": status,
               "model": self.ctx.model, "output": self.items})
    }

    /// Close the open item: its `.done` events and `response.output_item.done` with the whole item.
    fn close(&mut self) -> String {
        let idx = self.items.len();
        let mut out = String::new();
        let item = match self.open.take() {
            None => return out,
            Some(Open::Reasoning(text)) => {
                let id = self.item_id("rs");
                out += &self.ev(
                    "response.reasoning_summary_text.done",
                    json!({"item_id": id, "output_index": idx, "summary_index": 0, "text": text}),
                );
                out += &self.ev(
                    "response.reasoning_summary_part.done",
                    json!({"item_id": id, "output_index": idx, "summary_index": 0,
                           "part": {"type": "summary_text", "text": text}}),
                );
                json!({"type": "reasoning", "id": id, "summary": [{"type": "summary_text", "text": text}]})
            }
            Some(Open::Message(text)) => {
                let id = self.item_id("msg");
                let part = json!({"type": "output_text", "text": text, "annotations": []});
                out += &self.ev(
                    "response.output_text.done",
                    json!({"item_id": id, "output_index": idx, "content_index": 0, "text": text}),
                );
                out += &self.ev(
                    "response.content_part.done",
                    json!({"item_id": id, "output_index": idx, "content_index": 0, "part": part}),
                );
                json!({"type": "message", "id": id, "status": "completed", "role": "assistant", "content": [part]})
            }
            Some(Open::Tool(_, call_id, name, args)) => {
                let id = self.item_id("fc");
                let item = tool_item(&self.ctx, id.clone(), &call_id, &name, &args);
                if item["type"] == "function_call" {
                    out += &self.ev(
                        "response.function_call_arguments.done",
                        json!({"item_id": id, "output_index": idx, "arguments": item["arguments"]}),
                    );
                }
                item
            }
        };
        out += &self.ev(
            "response.output_item.done",
            json!({"output_index": idx, "item": item}),
        );
        self.items.push(item);
        out
    }

    fn open_item(&mut self, open: Open) -> String {
        let mut out = self.close();
        let idx = self.items.len();
        match &open {
            Open::Reasoning(_) => {
                let id = self.item_id("rs");
                out += &self.ev(
                    "response.output_item.added",
                    json!({"output_index": idx, "item": {"type": "reasoning", "id": id, "summary": []}}),
                );
                out += &self.ev(
                    "response.reasoning_summary_part.added",
                    json!({"item_id": id, "output_index": idx, "summary_index": 0,
                           "part": {"type": "summary_text", "text": ""}}),
                );
            }
            Open::Message(_) => {
                let id = self.item_id("msg");
                out += &self.ev(
                    "response.output_item.added",
                    json!({"output_index": idx, "item": {"type": "message", "id": id, "status": "in_progress",
                                                         "role": "assistant", "content": []}}),
                );
                out += &self.ev(
                    "response.content_part.added",
                    json!({"item_id": id, "output_index": idx, "content_index": 0,
                           "part": {"type": "output_text", "text": "", "annotations": []}}),
                );
            }
            Open::Tool(_, call_id, name, _) => {
                let id = self.item_id("fc");
                let mut item = tool_item(&self.ctx, id, call_id, name, "");
                item["status"] = json!("in_progress");
                if item["type"] == "function_call" {
                    item["arguments"] = json!("");
                }
                out += &self.ev(
                    "response.output_item.added",
                    json!({"output_index": idx, "item": item}),
                );
            }
        }
        self.open = Some(open);
        out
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
                self.id = resp_id(&v["id"]);
                let r = self.response("in_progress");
                out += &self.ev("response.created", json!({"response": r}));
                out += &self.ev("response.in_progress", json!({"response": r}));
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
            let reasoning = d["reasoning_content"]
                .as_str()
                .or(d["reasoning"].as_str())
                .filter(|t| !t.is_empty());
            if let Some(t) = reasoning {
                if !matches!(self.open, Some(Open::Reasoning(_))) {
                    out += &self.open_item(Open::Reasoning(String::new()));
                }
                if let Some(Open::Reasoning(s)) = &mut self.open {
                    s.push_str(t);
                }
                let (id, idx) = (self.item_id("rs"), self.items.len());
                out += &self.ev(
                    "response.reasoning_summary_text.delta",
                    json!({"item_id": id, "output_index": idx, "summary_index": 0, "delta": t}),
                );
            }
            if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
                if !matches!(self.open, Some(Open::Message(_))) {
                    out += &self.open_item(Open::Message(String::new()));
                }
                if let Some(Open::Message(s)) = &mut self.open {
                    s.push_str(t);
                }
                let (id, idx) = (self.item_id("msg"), self.items.len());
                out += &self.ev(
                    "response.output_text.delta",
                    json!({"item_id": id, "output_index": idx, "content_index": 0, "delta": t}),
                );
            }
            for tc in d["tool_calls"].as_array().into_iter().flatten() {
                let k = tc["index"].as_u64().unwrap_or(0);
                if !matches!(&self.open, Some(Open::Tool(i, ..)) if *i == k) {
                    let name = tc.pointer("/function/name").cloned().unwrap_or(Value::Null);
                    out += &self.open_item(Open::Tool(k, tc["id"].clone(), name, String::new()));
                }
                let a = tc
                    .pointer("/function/arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let custom = match &mut self.open {
                    Some(Open::Tool(_, call_id, name, args)) => {
                        if call_id.is_null() {
                            *call_id = tc["id"].clone();
                        }
                        args.push_str(a);
                        name.as_str()
                            .is_some_and(|n| self.ctx.custom.iter().any(|c| c == n))
                    }
                    _ => false,
                };
                if !a.is_empty() && !custom {
                    let (id, idx) = (self.item_id("fc"), self.items.len());
                    out += &self.ev(
                        "response.function_call_arguments.delta",
                        json!({"item_id": id, "output_index": idx, "delta": a}),
                    );
                }
            }
        }
        out.into_bytes()
    }

    /// The end of the stream (`[DONE]`, or the upstream closing without it): `response.completed`, or
    /// `response.incomplete` when the answer was cut.
    pub fn finish(&mut self) -> String {
        if self.done || !self.started {
            return String::new();
        }
        self.done = true;
        let mut out = self.close();
        let (status, incomplete) = status_of(&self.finish);
        let mut r = self.response(status);
        r["usage"] = usage_to_responses(&self.usage);
        r["incomplete_details"] = incomplete;
        let kind = if status == "completed" {
            "response.completed"
        } else {
            "response.incomplete"
        };
        out += &self.ev(kind, json!({"response": r}));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(s: &str) -> Vec<Value> {
        s.lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str(d).ok())
            .collect()
    }

    #[test]
    fn responses_request_to_chat() {
        let req = json!({
            "model": "ooz", "stream": true, "store": false, "include": ["reasoning.encrypted_content"],
            "parallel_tool_calls": false, "reasoning": {"summary": "auto"}, "prompt_cache_key": "x",
            "tools": [
                {"type": "function", "name": "exec_command", "description": "Run a command.", "strict": false,
                 "parameters": {"type": "object", "properties": {"cmd": {"type": "string"}}}},
                {"type": "custom", "name": "apply_patch", "description": "Patch files.",
                 "format": {"type": "grammar", "syntax": "lark", "definition": "start: x"}},
                {"type": "web_search"},
            ],
            "input": [
                {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "You are Codex."}]},
                {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Use ooz-bridge."}]},
                {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Fix it."}]},
                {"type": "reasoning", "summary": [], "encrypted_content": "gAAA"},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Looking."}]},
                {"type": "function_call", "call_id": "c1", "name": "exec_command", "arguments": "{\"cmd\":\"ls\"}"},
                {"type": "custom_tool_call", "call_id": "c2", "name": "apply_patch", "input": "*** Begin Patch"},
                {"type": "function_call_output", "call_id": "c1", "output": "a.py"},
                {"type": "custom_tool_call_output", "call_id": "c2", "output": [{"type": "input_text", "text": "Done"}]},
            ],
        });
        let c = responses_to_chat(&req);
        let m = c["messages"].as_array().unwrap();
        assert_eq!(m.len(), 5, "{c}");
        assert_eq!(
            m[0],
            json!({"role": "system", "content": "You are Codex.\n\nUse ooz-bridge."})
        );
        assert_eq!(m[1], json!({"role": "user", "content": "Fix it."}));
        assert_eq!(m[2]["content"], "Looking.");
        assert_eq!(
            m[2]["tool_calls"][0]["function"]["arguments"],
            "{\"cmd\":\"ls\"}"
        );
        assert_eq!(
            m[2]["tool_calls"][1]["function"]["arguments"],
            "{\"input\":\"*** Begin Patch\"}"
        );
        assert_eq!(
            m[3],
            json!({"role": "tool", "tool_call_id": "c1", "content": "a.py"})
        );
        assert_eq!(m[4]["content"], "Done");
        let tools = c["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2, "web search is left out");
        assert_eq!(
            tools[1]["function"]["parameters"]["required"],
            json!(["input"])
        );
        assert!(
            tools[1]["function"]["description"]
                .as_str()
                .unwrap()
                .contains("start: x")
        );
        assert_eq!(
            (
                c["tool_choice"].as_str(),
                c["parallel_tool_calls"].as_bool()
            ),
            (Some("auto"), Some(false))
        );
        for f in [
            "store",
            "include",
            "reasoning",
            "prompt_cache_key",
            "reasoning_effort",
        ] {
            assert!(c.get(f).is_none(), "{f}: {c}");
        }
        assert_eq!(ctx_of(&req).custom, vec!["apply_patch"]);
    }

    #[test]
    fn namespaced_tools() {
        let req = json!({"model": "ooz", "tools": [
            {"type": "function", "name": "exec_command", "parameters": {"type": "object"}},
            {"type": "namespace", "name": "mcp__ooz__", "description": "Tools of ooz.",
             "tools": [{"type": "function", "name": "whoami", "description": "Budget.", "parameters": {"type": "object"}}]},
        ], "input": [
            {"type": "function_call", "call_id": "c1", "name": "whoami", "namespace": "mcp__ooz__", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok"},
        ]});
        let c = responses_to_chat(&req);
        let names: Vec<&str> = c["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        assert_eq!(names, ["exec_command", "mcp__ooz__whoami"]);
        assert_eq!(
            c["tools"][1]["function"]["description"],
            "Tools of ooz. Budget."
        );
        assert_eq!(
            c["messages"][0]["tool_calls"][0]["function"]["name"],
            "mcp__ooz__whoami"
        );
        let ctx = ctx_of(&req);
        let chat = json!({"id": "g", "choices": [{"finish_reason": "tool_calls", "message": {"role": "assistant",
            "tool_calls": [{"id": "c2", "type": "function", "function": {"name": "mcp__ooz__whoami", "arguments": "{}"}}]}}]});
        let r = chat_to_response(&chat, &ctx);
        assert_eq!(
            (
                r["output"][0]["name"].as_str(),
                r["output"][0]["namespace"].as_str()
            ),
            (Some("whoami"), Some("mcp__ooz__"))
        );
    }

    #[test]
    fn chat_answer_to_response() {
        let ctx = Ctx {
            model: "ooz".into(),
            custom: vec!["apply_patch".into()],
            namespaced: vec![],
        };
        let chat = json!({"id": "gen-1", "choices": [{"finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": "Patching.", "reasoning_content": "think",
            "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "apply_patch", "arguments": "{\"input\":\"P\"}"}},
                           {"id": "c2", "type": "function", "function": {"name": "exec_command", "arguments": "{}"}}]}}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 20, "prompt_tokens_details": {"cached_tokens": 80}}});
        let r = chat_to_response(&chat, &ctx);
        let types: Vec<&str> = r["output"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            types,
            ["reasoning", "message", "custom_tool_call", "function_call"]
        );
        assert_eq!(r["output"][2]["input"], "P");
        assert_eq!(
            (r["status"].as_str(), r["model"].as_str()),
            (Some("completed"), Some("ooz"))
        );
        assert_eq!(r["usage"]["input_tokens_details"]["cached_tokens"], 80);
        assert_eq!(r["usage"]["total_tokens"], 120);
    }

    #[test]
    fn chat_stream_to_responses() {
        let ctx = Ctx {
            model: "ooz".into(),
            custom: vec![],
            namespaced: vec![],
        };
        let mut t = ChatToResponses::new(ctx);
        let chunks = [
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"role":"assistant","reasoning":"Hm"}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"content":"Run"}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"content":"ning."}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"exec_command","arguments":""}}]}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"cmd\":"}}]}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
            r#"data: {"id":"gen-9","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"data: {"id":"gen-9","choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
            "data: [DONE]",
        ];
        let mut out = String::new();
        for c in chunks {
            out += &String::from_utf8(t.feed(format!("{c}\n\n").as_bytes())).unwrap();
        }
        out += &t.finish();
        let ev = events(&out);
        let kinds: Vec<&str> = ev.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(kinds.first(), Some(&"response.created"));
        assert_eq!(kinds.last(), Some(&"response.completed"));
        assert_eq!(
            kinds.iter().filter(|k| **k == "response.completed").count(),
            1
        );
        let done: Vec<&Value> = ev
            .iter()
            .filter(|e| e["type"] == "response.output_item.done")
            .map(|e| &e["item"])
            .collect();
        assert_eq!(done.len(), 3);
        assert_eq!(done[1]["content"][0]["text"], "Running.");
        assert_eq!(
            (done[2]["call_id"].as_str(), done[2]["arguments"].as_str()),
            (Some("c1"), Some("{\"cmd\":\"ls\"}"))
        );
        let completed = ev.last().unwrap();
        assert_eq!(completed["response"]["id"], "resp_gen9");
        assert_eq!(completed["response"]["usage"]["total_tokens"], 15);
        assert_eq!(completed["response"]["output"].as_array().unwrap().len(), 3);
        let seqs: Vec<u64> = ev
            .iter()
            .map(|e| e["sequence_number"].as_u64().unwrap())
            .collect();
        assert!(seqs.windows(2).all(|w| w[1] == w[0] + 1), "{seqs:?}");
    }
}
