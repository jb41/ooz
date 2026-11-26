//! The daemon's MCP endpoint (BACKLOG "Remote MCP", agreed 2026-11-19; built 2026-11-26): `POST /mcp` with the session
//! token, MCP over Streamable HTTP, stateless, JSON answers. Its tools are the agent's reads and posts that
//! `ooz-bridge` has (whoami, channels, read, inbox, post, lineage, children, leaves, verdict, cat, webhooks), served by
//! the very handlers of `/v1/bridge/*`, so the two can never differ. `fork` and `sleep` stay in `ooz-bridge`: they
//! depend on the process inside the machine (a memory copy breaks an open HTTP call; a sleep freezes it). A harness
//! gets the address as `OOZ_MCP_URL` when its table says `mcp = true` (`ooz help mcp`).

use crate::api::{self, InboxQ, NodeQ, ReadQ, S};
use crate::app::{ApiError, ApiResult, App};
use crate::schema;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::sync::Arc;

/// Protocol versions this server speaks, newest first; a client asking for one of them gets it, any other the newest.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "You run in a copy of a machine; other agents of this ooz project work in other copies at \
the same time. These tools show what the others did and how it scored, and let you leave them short notes: `whoami` \
(your budget and time left), `leaves` (the best results so far), `children` (what your siblings try or tried), \
`lineage` and `verdict` (where you come from and how it was judged), `cat` (a file from another node's disk), `read` \
and `post` (#channels and @agents), `inbox` (messages to you). `ooz-bridge --skill` in the machine prints the full \
manual; `ooz-bridge fork` and `ooz-bridge sleep` copy you or put you to sleep.";

/// Read-only tools (MCP's readOnlyHint).
const READS: &[&str] = &[
    "whoami",
    "channels",
    "read",
    "inbox",
    "lineage",
    "children",
    "leaves",
    "verdict",
    "cat",
    "webhook_list",
];

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// `POST /mcp`.
pub async fn handle(State(app): S, h: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = app.session_of(&h) {
        let v = rpc_error(
            &Value::Null,
            -32001,
            &format!(
                "{}: send this session's token as Authorization: Bearer",
                e.message
            ),
        );
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            axum::Json(v),
        )
            .into_response();
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return axum::Json(rpc_error(
                &Value::Null,
                -32700,
                &format!("parse error: {e}"),
            ))
            .into_response();
        }
    };
    let answers: Vec<Value> = match &msg {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for m in batch {
                if let Some(a) = one(&app, &h, m).await {
                    out.push(a);
                }
            }
            out
        }
        m => one(&app, &h, m).await.into_iter().collect(),
    };
    match (msg.is_array(), answers.len()) {
        // Only notifications or answers from the client: nothing to say.
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => axum::Json(answers.into_iter().next().unwrap_or(Value::Null)).into_response(),
        (true, _) => axum::Json(Value::Array(answers)).into_response(),
    }
}

/// One JSON-RPC message; None for a notification.
async fn one(app: &Arc<App>, h: &HeaderMap, m: &Value) -> Option<Value> {
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    let method = m["method"].as_str()?;
    if id.is_null() {
        return None;
    }
    let params = m.get("params").cloned().unwrap_or(json!({}));
    Some(match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            ok(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "ooz", "title": "ooz", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => ok(&id, json!({})),
        "tools/list" => ok(&id, json!({"tools": tools()})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .filter(Value::is_object)
                .unwrap_or(json!({}));
            if !tools().iter().any(|t| t["name"] == name) {
                return Some(rpc_error(
                    &id,
                    -32602,
                    &format!("no tool {name:?}; tools/list shows them"),
                ));
            }
            match call(app, h, name, args).await {
                Ok(v) => ok(
                    &id,
                    json!({
                        "content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}],
                        "isError": false,
                    }),
                ),
                // A refused or failed call is a tool error the model can read, not a protocol error.
                Err(e) => ok(
                    &id,
                    json!({
                        "content": [{"type": "text", "text": format!("{} ({})", e.message, e.code)}],
                        "isError": true,
                    }),
                ),
            }
        }
        m => rpc_error(&id, -32601, &format!("method not found: {m}")),
    })
}

/// The tools: the schema's operations marked with an MCP tool.
fn tools() -> Vec<Value> {
    schema::ops()
        .into_iter()
        .filter_map(|o| {
            let name = o.tool?;
            Some(json!({
                "name": name,
                "description": format!("{}. Returns {}.", o.summary, o.returns),
                "inputSchema": schema::tool_input(&o),
                "annotations": {"readOnlyHint": READS.contains(&name), "openWorldHint": false},
            }))
        })
        .collect()
}

fn arg<T: serde::de::DeserializeOwned>(args: Value) -> ApiResult<T> {
    serde_json::from_value(args).map_err(|e| ApiError::invalid(format!("bad arguments: {e}")))
}

/// Run a tool: the `/v1/bridge/*` handler of its operation, with the caller's own token.
async fn call(app: &Arc<App>, h: &HeaderMap, name: &str, mut args: Value) -> ApiResult<Value> {
    let st = || State(app.clone());
    let h = h.clone();
    // Without a cursor, a reader wants the newest messages, not the oldest.
    if matches!(name, "read" | "inbox") && args.get("after").is_none() && args.get("last").is_none()
    {
        args["last"] = args.get("limit").cloned().unwrap_or(json!(20));
    }
    let v = match name {
        "whoami" => api::bridge_whoami(st(), h).await?,
        "channels" => api::bridge_channels(st(), h).await?,
        "read" => api::bridge_read(st(), h, Query(arg::<ReadQ>(args)?)).await?,
        "inbox" => api::bridge_inbox(st(), h, Query(arg::<InboxQ>(args)?)).await?,
        "post" => {
            args["via"] = json!("mcp");
            api::bridge_post(st(), h, Bytes::from(args.to_string())).await?
        }
        "lineage" => api::bridge_lineage(st(), h, Query(arg::<NodeQ>(args)?)).await?,
        "children" => api::bridge_children(st(), h, Query(arg::<NodeQ>(args)?)).await?,
        "leaves" => api::bridge_leaves(st(), h, Query(arg::<NodeQ>(args)?)).await?,
        "verdict" => api::bridge_verdict(st(), h, Query(arg::<NodeQ>(args)?)).await?,
        "cat" => api::bridge_cat(st(), h, Query(arg::<NodeQ>(args)?)).await?,
        "webhook_create" => {
            api::bridge_webhook_create(st(), h, Bytes::from(args.to_string())).await?
        }
        "webhook_list" => api::bridge_webhook_list(st(), h).await?,
        "webhook_rm" => {
            let n = args["name"].as_str().unwrap_or("").to_string();
            api::bridge_webhook_rm(st(), h, Path(n)).await?
        }
        other => return Err(ApiError::not_found(format!("no tool {other}"))),
    };
    Ok(v.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_match_the_schema() {
        let t = tools();
        let names: Vec<&str> = t.iter().filter_map(|x| x["name"].as_str()).collect();
        assert_eq!(
            names,
            [
                "whoami",
                "channels",
                "read",
                "inbox",
                "post",
                "lineage",
                "children",
                "leaves",
                "verdict",
                "cat",
                "webhook_create",
                "webhook_list",
                "webhook_rm"
            ]
        );
        let read = t.iter().find(|x| x["name"] == "read").unwrap();
        assert_eq!(read["inputSchema"]["required"], json!(["to"]));
        assert_eq!(read["annotations"]["readOnlyHint"], true);
        let post = t.iter().find(|x| x["name"] == "post").unwrap();
        assert_eq!(post["annotations"]["readOnlyHint"], false);
    }
}
