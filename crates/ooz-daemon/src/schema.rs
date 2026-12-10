//! The daemon's HTTP API described once (Michał 2026-11-24): every operation with its
//! parameters, its body, the key it needs and what it returns. From this table come the OpenAPI 3.1 document
//! (`ooz schema`, like herdr-core's `hc schema`) and the MCP tools (`/mcp`), so the two never drift apart;
//! a test checks that every route in api.rs is here and nothing else.

use serde_json::{Map, Value, json};

/// The key an operation needs in `Authorization: Bearer …`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Auth {
    /// None (health).
    None,
    /// The project key (`.ooz/keys/project.key`): people, scripts, the CLI.
    Project,
    /// A session token (`OOZ_SESSION_TOKEN`): the agent in its machine, through `ooz-bridge` or MCP.
    Session,
    /// The proxy key (`.ooz/keys/proxy.key`): the model proxy only.
    Proxy,
    /// The webhook's own token, in the path.
    Hook,
}

impl Auth {
    fn scheme(self) -> Option<&'static str> {
        match self {
            Auth::Project => Some("project"),
            Auth::Session => Some("session"),
            Auth::Proxy => Some("proxy"),
            Auth::None | Auth::Hook => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Auth::None => "none",
            Auth::Project => "project key",
            Auth::Session => "session token",
            Auth::Proxy => "proxy key",
            Auth::Hook => "token in the path",
        }
    }
}

pub enum In {
    Path,
    Query,
}

pub struct Param {
    pub name: &'static str,
    pub at: In,
    pub required: bool,
    pub schema: Value,
    pub about: &'static str,
}

pub struct Op {
    pub method: &'static str,
    pub path: &'static str,
    pub id: &'static str,
    pub auth: Auth,
    pub summary: &'static str,
    pub params: Vec<Param>,
    /// The JSON body, a JSON Schema.
    pub body: Option<Value>,
    /// What a 200 answer holds.
    pub returns: &'static str,
    /// The MCP tool that runs this operation for an agent.
    pub tool: Option<&'static str>,
}

fn path(name: &'static str, about: &'static str) -> Param {
    Param {
        name,
        at: In::Path,
        required: true,
        schema: json!({"type": "string"}),
        about,
    }
}

fn query(name: &'static str, ty: &str, about: &'static str) -> Param {
    Param {
        name,
        at: In::Query,
        required: false,
        schema: json!({"type": ty}),
        about,
    }
}

fn query_req(name: &'static str, ty: &str, about: &'static str) -> Param {
    Param {
        required: true,
        ..query(name, ty, about)
    }
}

/// A JSON object schema: (name, schema, required).
fn object(props: &[(&str, Value, bool)]) -> Value {
    let mut p = Map::new();
    let mut req = Vec::new();
    for (name, schema, required) in props {
        p.insert(name.to_string(), schema.clone());
        if *required {
            req.push(json!(name));
        }
    }
    let mut v = json!({"type": "object", "properties": p});
    if !req.is_empty() {
        v["required"] = Value::Array(req);
    }
    v
}

fn s(about: &str) -> Value {
    json!({"type": "string", "description": about})
}

fn int(about: &str) -> Value {
    json!({"type": "integer", "description": about})
}

fn free(about: &str) -> Value {
    json!({"type": "object", "description": about})
}

fn files(about: &str) -> Value {
    json!({"type": "object", "description": about,
           "additionalProperties": {"type": "object", "properties": {"blob": {"type": "string"}, "mode": {"type": "string"}}}})
}

fn op(
    method: &'static str,
    path_: &'static str,
    id: &'static str,
    auth: Auth,
    summary: &'static str,
) -> Op {
    Op {
        method,
        path: path_,
        id,
        auth,
        summary,
        params: Vec::new(),
        body: None,
        returns: "JSON",
        tool: None,
    }
}

impl Op {
    fn params(mut self, p: Vec<Param>) -> Op {
        self.params = p;
        self
    }
    fn body(mut self, b: Value) -> Op {
        self.body = Some(b);
        self
    }
    fn returns(mut self, r: &'static str) -> Op {
        self.returns = r;
        self
    }
    fn tool(mut self, t: &'static str) -> Op {
        self.tool = Some(t);
        self
    }
}

/// Every operation of the daemon's API, in the order of api.rs.
pub fn ops() -> Vec<Op> {
    use Auth::*;
    let limits = object(&[
        (
            "budget",
            json!({"type": "number", "description": "model budget in USD"}),
            false,
        ),
        ("timeout_s", int("wall time in seconds"), false),
        (
            "calls",
            int("model calls allowed (300 when left out; the CLI sends [limits] calls or --calls)"),
            false,
        ),
        (
            "no_budget",
            json!({"type": "boolean", "description": "start without a known cost (only the call limit and the time stop it)"}),
            false,
        ),
    ]);
    let harness = free(
        "the harness, as `ooz create` sends it: name, source, version, api, install, command, workdir, env, files, sleep_after_s, deliver, wake_at",
    );
    let model = object(&[
        ("provider", s("provider name, as in --model"), true),
        ("api", s("openai-chat or anthropic-messages"), false),
        ("url", s("the provider's base URL"), true),
        ("name", s("the model name the provider knows"), true),
        (
            "key_env",
            s("the variable in .env with the provider's key"),
            false,
        ),
    ]);
    vec![
        op("GET", "/v1/health", "health", None, "Is the daemon up; its store and build")
            .returns("{ok, store, build}"),
        op("POST", "/v1/nodes", "create", Project, "Build a machine, install the harness, freeze it into a node (`ooz create`)")
            .body(object(&[
                ("world", object(&[("backend", s("backend name"), true), ("recipe", free("image, workdir, setup, env, files, config; internet: false for machines without internet in its sessions and judges"), true)]), true),
                ("harness", harness.clone(), true),
                ("model", model.clone(), true),
                ("files", files("path in the machine → stored file, copied before the freeze"), false),
                ("label", s("label to point at the new node"), false),
                ("why", s("why this node was made"), false),
            ]))
            .returns("the node record"),
        op("POST", "/v1/nodes/{id}/fork", "fork", Project, "Start sessions from a node (`ooz run`, `ooz fork`)")
            .params(vec![path("id", "node ID")])
            .body(object(&[
                ("n", int("how many sessions (1)"), false),
                ("overrides", object(&[("model", model), ("harness", harness)].map(|(k, v)| (k, v, false))), false),
                ("task", s("instructions for the harness ($OOZ_TASK)"), false),
                ("env", free("extra variables for the harness; OOZ_* are reserved"), false),
                ("files", files("files copied into the machine before the harness starts"), false),
                ("stdin", s("text on the harness's stdin"), false),
                ("limits", limits, false),
                ("why", s("why these sessions run"), false),
                ("advance", s("agent label that moves to each new node (n = 1)"), false),
                ("label", s("make each copy an agent: NAME (n = 1) or NAME-1 … NAME-n"), false),
            ]))
            .returns("{sessions: [session ID], fork_node?, errors?: [why a session did not start; the others run]}"),
        op("POST", "/v1/nodes/{id}/judge", "judge", Project, "Score a node with a test command in a fresh copy (`ooz judge`)")
            .params(vec![path("id", "node ID")])
            .body(object(&[(
                "judge",
                object(&[
                    ("name", s("judge name"), true),
                    ("command", s("prints JSON with score 0..1 on stdout"), true),
                    ("files", files("files uploaded under /judge"), false),
                    ("timeout_s", int("seconds"), false),
                    ("source", s("informational"), false),
                    ("version", s("informational"), false),
                ]),
                true,
            )]))
            .returns("the verdict note"),
        op("DELETE", "/v1/nodes/{id}/disk", "rm", Project, "Delete a node's snapshot at the backend; its record stays (`ooz rm`)")
            .params(vec![
                path("id", "node ID"),
                query("force", "boolean", "also a node a label points at"),
            ])
            .returns("{node, backend, snapshot, deleted (false while other nodes still use it), kept_for: [node IDs]}"),
        op("POST", "/v1/prune", "prune", Project, "Delete the disks of the nodes nobody needs (`ooz prune`)")
            .body(object(&[
                ("until_s", int("only nodes older than this many seconds"), false),
                ("dry_run", json!({"type": "boolean", "description": "only list what would go"}), false),
            ]))
            .returns("{dry_run, nodes: [{node, backend, snapshot, age_s}], snapshots, kept_shared: [{node, shares_with}], failed: [{backend, snapshot, error, nodes}]}"),
        op("POST", "/v1/diff", "diff", Project, "What changed on disk between two nodes (`ooz diff`)")
            .body(object(&[
                ("a", s("node ID"), true),
                ("b", s("node ID"), true),
                ("path", s("a file or directory in the machine (default: the whole disk)"), false),
                ("content", json!({"type": "boolean", "description": "also each changed file's unified diff"}), false),
                ("ignore", json!({"type": "array", "items": {"type": "string"}, "description": "patterns to leave out"}), false),
            ]))
            .returns("{changes: [...], diff?}"),
        op("GET", "/v1/nodes/{id}/lineage", "lineage", Project, "The nodes from the first one to this one (`ooz lineage`)")
            .params(vec![path("id", "node ID")])
            .returns("[node records]"),
        op("GET", "/v1/nodes/{id}/children", "children", Project, "Nodes made from this one")
            .params(vec![path("id", "node ID")])
            .returns("[node records]"),
        op("GET", "/v1/nodes/{id}/history", "history", Project, "The conversation recorded for a node (`ooz history`)")
            .params(vec![
                path("id", "node ID"),
                query("conv", "integer", "which conversation (0)"),
                query("format", "string", "`openai` for a ready messages list"),
            ])
            .returns("[entries] or {messages}"),
        op("GET", "/v1/leaves", "leaves", Project, "The tips of the tree (`ooz ls`)")
            .params(vec![query("under", "string", "only under this node")])
            .returns("[node records with their state]"),
        op("GET", "/v1/show/{id}", "show", Project, "A node, session, entry or note and what is linked to it (`ooz show`)")
            .params(vec![path("id", "an ID or a label")])
            .returns("{record, ...linked records}"),
        op("GET", "/v1/records", "records", Project, "Records in the order they were written (`ooz log`)")
            .params(vec![
                query("kind", "string", "node, entry, session, note, label"),
                query("after", "string", "only records after this ID"),
                query("by", "string", "author: user:NAME, session:ID, judge:NAME, daemon"),
                query("limit", "integer", "the last N"),
            ])
            .returns("[records]"),
        op("GET", "/v1/stream", "stream", Project, "New records as they are written (Server-Sent Events; `ooz log -f`)")
            .params(vec![query("after", "string", "start after this ID")])
            .returns("text/event-stream of records"),
        op("GET", "/v1/sessions", "sessions", Project, "Sessions (`ooz ps`)")
            .params(vec![query("live", "integer", "1 = only running ones")])
            .returns("[sessions with their use so far]"),
        op("GET", "/v1/sessions/{id}", "session", Project, "One session")
            .params(vec![path("id", "session ID")])
            .returns("the session with its use so far"),
        op("POST", "/v1/sessions/{id}/stop", "stop", Project, "Stop a session; it freezes into a node (`ooz stop`)")
            .params(vec![path("id", "session ID")])
            .returns("{session, status}"),
        op("POST", "/v1/sessions/{id}/sleep", "sleep", Project, "Put a session to sleep with its memory (`ooz sleep`)")
            .params(vec![path("id", "session ID")])
            .returns("{session, status, relay}"),
        op("GET", "/v1/labels", "labels", Project, "Labels and the nodes they point at (`ooz label`)")
            .returns("[{label, node}]"),
        op("PUT", "/v1/labels/{name}", "label", Project, "Point a label at a node, or delete it (node null)")
            .params(vec![path("name", "label name")])
            .body(object(&[("node", s("node ID; null deletes the label"), false)]))
            .returns("the label record"),
        op("POST", "/v1/notes", "note", Project, "Pin a note to a node, or post a message (kind msg, data.to) (`ooz note`, `ooz post`)")
            .body(object(&[
                ("node", s("node ID"), false),
                ("kind", s("verdict, lesson, status, msg, ..."), true),
                ("data", free("for msg: to (#channel, @agent, session:ID), text, re"), false),
            ]))
            .returns("the note, with delivery for a message to an agent"),
        op("GET", "/v1/notes", "notes", Project, "Notes, filtered")
            .params(vec![
                query("kind", "string", "note kind"),
                query("to", "string", "message address"),
                query("node", "string", "pinned to this node"),
                query("after", "string", "only notes after this ID"),
            ])
            .returns("[notes]"),
        op("PUT", "/v1/blobs", "blob_put", Project, "Store bytes (the body) as a blob")
            .returns("{sha256}"),
        op("GET", "/v1/blobs/{sha}", "blob_get", Project, "A stored blob's bytes (`ooz cat`)")
            .params(vec![path("sha", "sha256 hex")])
            .returns("the bytes"),
        op("GET", "/v1/tokens/{token}", "token", Proxy, "What a session token may do: its session, model route, budget (for the proxy)")
            .params(vec![path("token", "session token")])
            .returns("{session, model, active, ...; internet: false for a session of a world without internet}"),
        op("POST", "/v1/calls", "record_call", Proxy, "Record one model call (the proxy, after each call)")
            .body(object(&[
                ("token", s("session token"), true),
                ("request", free("the OpenAI Chat request"), true),
                ("response", free("{message, finish_reason, usage, model, provider, id}"), true),
                ("meta", free("latency_ms, ttft_ms, stream, broken"), false),
            ]))
            .returns("{entries, spent_usd, active}"),
        op("POST", "/v1/calls/mark", "mark_call", Proxy, "A call started or finished (the proxy)")
            .body(object(&[("session", s("session ID"), true), ("event", s("started or finished"), true)]))
            .returns("{ok}"),
        op("GET", "/v1/bridge/whoami", "bridge_whoami", Session, "This session, its node, agent and model, and the budget: dollars, calls and time, spent and left")
            .returns("{session, node, agent, model, budget_usd, spent_usd, left_usd, calls, calls_limit, elapsed_s, timeout_s, left_s}")
            .tool("whoami"),
        op("GET", "/v1/bridge/channels", "bridge_channels", Session, "The #channels of this project with their message counts")
            .returns("[{channel, messages, last}]")
            .tool("channels"),
        op("GET", "/v1/bridge/read", "bridge_read", Session, "Messages to an address (#channel, @agent), oldest first")
            .params(vec![
                query_req("to", "string", "#channel or @agent"),
                query("after", "string", "only messages after this ID (the last one you saw)"),
                query("limit", "integer", "at most this many (50, at most 200)"),
                query("last", "integer", "only the newest N, for a reader without a cursor"),
            ])
            .returns("[{id, by, to, text, re}]")
            .tool("read"),
        op("GET", "/v1/bridge/inbox", "bridge_inbox", Session, "Messages to you (your session or your @agent) and replies to your messages")
            .params(vec![
                query("after", "string", "only messages after this ID (the last one you saw)"),
                query("last", "integer", "only the newest N, for a reader without a cursor"),
            ])
            .returns("[{id, by, to, text, re}]")
            .tool("inbox"),
        op("POST", "/v1/bridge/post", "bridge_post", Session, "Post a short message to #channel, @agent or session:ID (2 KB, 10 a minute)")
            .body(object(&[
                ("to", s("#channel, @agent or session:ID"), true),
                ("text", s("at most 2 KB"), true),
                ("re", s("the ID of the message this answers"), false),
                ("via", s("cli or mcp (how it was sent)"), false),
            ]))
            .returns("the message {id, by, to, text, re}, with delivery for a message to an agent")
            .tool("post"),
        op("POST", "/v1/bridge/sleep", "bridge_sleep", Session, "Sleep with your memory until a time or your next scheduled job (`ooz-bridge sleep`)")
            .body(object(&[("until", s("RFC 3339 time or a duration (90m, 2h)"), false)]))
            .returns("{sleeping, wakes}"),
        op("POST", "/v1/bridge/exited", "bridge_exited", Session, "The harness ended: the daemon asks the machine now instead of at its next poll (`ooz-bridge exited`, run by the harness's command, not by agents)")
            .body(object(&[("exit_code", int("the harness's exit code"), true)]))
            .returns("{session, exit_code}"),
        op("GET", "/v1/bridge/deliver", "bridge_deliver", Session, "The messages to hand to the harness's channel, and its deliver command (`ooz-bridge deliver`)")
            .params(vec![query_req("ids", "string", "message IDs, comma-separated")])
            .returns("{deliver, messages: [...]}"),
        op("POST", "/v1/bridge/fork", "bridge_fork", Session, "Copy this running machine, memory and all, while it goes on (`ooz-bridge fork`)")
            .body(object(&[("n", int("how many copies (1)"), false), ("label", s("each copy becomes an agent: NAME or NAME-1 … NAME-n"), false)]))
            .returns("{fork, copies}"),
        op("GET", "/v1/bridge/lineage", "bridge_lineage", Session, "The path to a node (default: where you started): who made each step, why, cost, score, last words")
            .params(vec![query("node", "string", "node ID or label")])
            .returns("[{node, op, at, parent, labels, model, harness, by, why, task, calls, usd, reason, verdict, last_words}]")
            .tool("lineage"),
        op("GET", "/v1/bridge/children", "bridge_children", Session, "What was made from a node (default: where you started), running sessions too: did someone try X already")
            .params(vec![query("node", "string", "node ID or label")])
            .returns("[nodes as in lineage, and {session, status: running, ...}]")
            .tool("children"),
        op("GET", "/v1/bridge/leaves", "bridge_leaves", Session, "The tips of the whole tree, best score first: where to work next")
            .params(vec![query("limit", "integer", "at most this many (20, at most 200)")])
            .returns("[nodes as in lineage]")
            .tool("leaves"),
        op("GET", "/v1/bridge/verdict", "bridge_verdict", Session, "The judge's verdicts on a node (default: where you started), latest first: its score and all the judge reported")
            .params(vec![query("node", "string", "node ID or label")])
            .returns("[{node, at, judge, score, result, error}]")
            .tool("verdict"),
        op("GET", "/v1/bridge/cat", "bridge_cat", Session, "A text file from another node's disk, e.g. a sibling's bot.py (256 KB, 10 a minute)")
            .params(vec![
                query("node", "string", "node ID or label (required)"),
                query("path", "string", "absolute, or relative to the node's workdir (required)"),
            ])
            .returns("{node, path, bytes, text}")
            .tool("cat"),
        op("GET", "/v1/bridge/fork/{id}", "bridge_fork_state", Session, "Where a fork from inside stands: the original or which copy (`ooz-bridge fork`)")
            .params(vec![path("id", "fork ID")])
            .returns("{session, status: freezing|done|failed, node?, copies?: [{session, label}], errors?, error?}"),
        op("POST", "/v1/bridge/webhooks", "bridge_webhook_create", Session, "Make a URL that rings your agent from anywhere (at most 5)")
            .body(object(&[
                ("name", s("a name for it"), true),
                ("expires", s("a duration (7d) or an RFC 3339 time"), false),
                ("why", s("what it is for"), false),
            ]))
            .returns("{name, url, agent, expires} (the URL is shown once)")
            .tool("webhook_create"),
        op("GET", "/v1/bridge/webhooks", "bridge_webhook_list", Session, "Your agent's webhooks")
            .returns("[{name, agent, expires, rings}]")
            .tool("webhook_list"),
        op("DELETE", "/v1/bridge/webhooks/{name}", "bridge_webhook_rm", Session, "Remove one of your agent's webhooks; its URL stops working")
            .params(vec![path("name", "webhook name")])
            .returns("{removed}")
            .tool("webhook_rm"),
        op("POST", "/v1/webhooks", "webhook_create", Project, "Make a URL that rings an agent from anywhere (`ooz webhook create`)")
            .body(object(&[
                ("agent", s("the agent's label"), true),
                ("name", s("a name for it"), true),
                ("expires", s("a duration (7d) or an RFC 3339 time"), false),
                ("why", s("what it is for"), false),
            ]))
            .returns("{name, url, agent, expires} (the URL is shown once)"),
        op("GET", "/v1/webhooks", "webhook_list", Project, "The live webhooks (`ooz webhook ls`)")
            .returns("[{name, agent, expires, rings}]"),
        op("DELETE", "/v1/webhooks/{which}", "webhook_rm", Project, "Remove a webhook by name or ID (`ooz webhook rm`)")
            .params(vec![path("which", "name or ID")])
            .returns("{removed}"),
        op("POST", "/v1/hooks/{token}", "hook_ring", Hook, "Ring an agent: the body (text, or JSON with text, 16 KB) becomes a message to it (202)")
            .params(vec![path("token", "the webhook's token, from its URL")])
            .returns("{id} of the message (HTTP 202)"),
        op("POST", "/v1/bridge/deliver/{id}", "bridge_answer", Session, "The harness's answer to a delivered message (`ooz-bridge deliver`)")
            .params(vec![path("id", "message ID")])
            .body(object(&[("reply", s("the answer"), false), ("error", s("what went wrong"), false)]))
            .returns("the reply note"),
        op("POST", "/mcp", "mcp", Session, "The agent's MCP endpoint (Streamable HTTP, JSON-RPC 2.0, stateless): initialize, tools/list, tools/call with the operations marked x-mcp-tool (`ooz help mcp`)")
            .body(free("a JSON-RPC 2.0 request or notification, or an array of them"))
            .returns("the JSON-RPC answer (202 with no body for notifications only)"),
    ]
}

/// The OpenAPI 3.1 document (`ooz schema`).
pub fn openapi(version: &str) -> Value {
    let mut paths = Map::new();
    for o in ops() {
        let mut params: Vec<Value> = o
            .params
            .iter()
            .map(|p| {
                json!({
                    "name": p.name, "in": match p.at { In::Path => "path", In::Query => "query" },
                    "required": p.required, "schema": p.schema, "description": p.about,
                })
            })
            .collect();
        if o.auth == Auth::Hook {
            params.retain(|p| p["name"] == "token");
        }
        let mut v = json!({
            "operationId": o.id,
            "summary": o.summary,
            "parameters": params,
            "responses": {
                "200": {"description": o.returns, "content": {"application/json": {"schema": {}}}},
                "default": {"description": "an error", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Error"}}}},
            },
        });
        if let Some(b) = &o.body {
            v["requestBody"] =
                json!({"required": true, "content": {"application/json": {"schema": b}}});
        }
        if o.id == "blob_put" {
            v["requestBody"] = json!({"required": true, "content": {"application/octet-stream": {"schema": {"type": "string", "format": "binary"}}}});
        }
        v["security"] = match o.auth.scheme() {
            Some(sc) => json!([{ sc: [] }]),
            None => json!([]),
        };
        if let Some(t) = o.tool {
            v["x-mcp-tool"] = json!(t);
        }
        let entry = paths.entry(o.path.to_string()).or_insert_with(|| json!({}));
        entry[o.method.to_lowercase()] = v;
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "ooz daemon",
            "version": version,
            "description": "The daemon of one ooz project (`ooz up`). People, scripts and the CLI use the project key; an agent in its machine uses its session token (ooz-bridge, or the MCP endpoint POST /mcp with the tools marked x-mcp-tool); the model proxy uses the proxy key. Errors are {\"error\": {\"code\", \"message\"}} with the HTTP status of their kind (`ooz help errors`).",
        },
        "servers": [{"url": "http://127.0.0.1:7777", "description": "the default [daemon] listen; the project's address is in ooz.toml"}],
        "paths": paths,
        "components": {
            "securitySchemes": {
                "project": {"type": "http", "scheme": "bearer", "description": "the project key, .ooz/keys/project.key"},
                "session": {"type": "http", "scheme": "bearer", "description": "a session token, OOZ_SESSION_TOKEN in the machine"},
                "proxy": {"type": "http", "scheme": "bearer", "description": "the proxy key, .ooz/keys/proxy.key"},
            },
            "schemas": {
                "Error": {"type": "object", "required": ["error"], "properties": {"error": {"type": "object", "properties": {
                    "code": {"type": "string", "description": "invalid, unauthorized, not_found, conflict, unsupported, rate_limited, ..."},
                    "message": {"type": "string"},
                }}}},
            },
        },
    })
}

/// The input schema of an MCP tool: its operation's query and path parameters and body fields, as one object.
pub fn tool_input(o: &Op) -> Value {
    let mut props = Map::new();
    let mut req: Vec<Value> = Vec::new();
    for p in &o.params {
        let mut sc = p.schema.clone();
        sc["description"] = json!(p.about);
        props.insert(p.name.to_string(), sc);
        if p.required {
            req.push(json!(p.name));
        }
    }
    if let Some(b) = &o.body {
        for (k, v) in b["properties"].as_object().into_iter().flatten() {
            if k != "via" {
                props.insert(k.clone(), v.clone());
            }
        }
        req.extend(b["required"].as_array().cloned().unwrap_or_default());
    }
    let mut v = json!({"type": "object", "properties": props});
    if !req.is_empty() {
        v["required"] = Value::Array(req);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every route in api.rs is described here, and nothing else.
    #[test]
    fn every_route_is_described() {
        let src = include_str!("api.rs");
        let mut routes = Vec::new();
        let mut rest = src;
        while let Some(i) = rest.find(".route(") {
            rest = &rest[i + 7..];
            let end = rest.find("\n        .").unwrap_or(rest.len());
            let call: String = rest[..end].split_whitespace().collect();
            let path = call.split('"').nth(1).unwrap_or("").to_string();
            for m in ["get", "post", "put", "delete"] {
                if call.contains(&format!("{m}(")) {
                    routes.push(format!("{} {path}", m.to_uppercase()));
                }
            }
        }
        routes.sort();
        let mut described: Vec<String> = ops()
            .iter()
            .map(|o| format!("{} {}", o.method, o.path))
            .collect();
        described.sort();
        assert_eq!(routes, described, "api.rs routes vs schema.rs ops");
        let mut ids: Vec<&str> = ops().iter().map(|o| o.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ops().len(), "operation IDs are unique");
    }

    #[test]
    fn openapi_document() {
        let v = openapi("0.0.0");
        assert_eq!(v["openapi"], "3.1.0");
        let whoami = &v["paths"]["/v1/bridge/whoami"]["get"];
        assert_eq!(whoami["security"], json!([{"session": []}]));
        assert_eq!(whoami["x-mcp-tool"], "whoami");
        let post = ops().into_iter().find(|o| o.tool == Some("post")).unwrap();
        let input = tool_input(&post);
        assert_eq!(input["required"], json!(["to", "text"]));
        assert!(
            input["properties"].get("via").is_none(),
            "the MCP endpoint sets via itself"
        );
    }
}
