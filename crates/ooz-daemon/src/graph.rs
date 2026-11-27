//! Graph reads for agents (docs/BACKLOG.md, Swarm, "Graph reads for agents in ooz-bridge"): what was tried, by whom,
//! how it scored and what the agent said last, read with the session token. "The agent forgets; the graph does not":
//! a swarm gets a shared memory of its own work without an orchestrator. Read only, over the whole project.

use crate::app::{ApiError, ApiResult, App};
use crate::ops;
use ooz_store::Store;
use ooz_types::{Node, Session};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest file `cat` reads.
pub const CAT_MAX: u64 = 256 * 1024;
/// `cat` calls a session may make per minute (each one starts a machine).
const CAT_PER_MINUTE: usize = 10;

fn rfc3339_of(id: &str) -> Option<String> {
    let ms = ooz_types::id_millis(id)? as i64;
    chrono::DateTime::from_timestamp_millis(ms).map(crate::alarm::rfc3339)
}

/// The last thing a session's agent said: its last assistant message with text, cut to 3 lines and 300 characters.
pub fn last_words(st: &Store, session: &str) -> Option<String> {
    let entries = st.entries_by(&format!("session:{session}"));
    let text = entries.iter().rev().find_map(|e| {
        if e.msg["role"] != "assistant" {
            return None;
        }
        let t = match &e.msg["content"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join(" "),
            _ => String::new(),
        };
        let t = t.trim().to_string();
        (!t.is_empty()).then_some(t)
    })?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out = lines[..lines.len().min(3)].join(" / ");
    if out.chars().count() > 300 || lines.len() > 3 {
        out = out.chars().take(300).collect::<String>() + " …";
    }
    Some(out)
}

/// The latest verdict pinned to a node.
fn verdict_of(st: &Store, node: &str) -> Option<Value> {
    st.notes_of(node)
        .into_iter()
        .rev()
        .find(|n| n.kind == "verdict")
        .map(|n| {
            json!({
                "score": n.data.get("score"),
                "judge": n.data.get("judge").and_then(|j| j.get("name")),
                "result": n.data.get("result"),
            })
        })
}

fn start_data(st: &Store, session: &str) -> Value {
    match st.session_start(session) {
        Some(Session::Start { data, .. }) => Value::Object(data.clone()),
        _ => Value::Null,
    }
}

/// One node as an agent reads it: who made it, why, what it cost, how it scored, what its agent said last.
fn step(st: &Store, n: &Node) -> Value {
    let session = n.by.strip_prefix("session:").map(String::from);
    let start = session
        .as_deref()
        .map(|s| start_data(st, s))
        .unwrap_or(Value::Null);
    let stop = session
        .as_deref()
        .and_then(|s| st.session_stop(s))
        .and_then(|s| match s {
            Session::Stop { reason, data, .. } => Some((*reason, data.clone())),
            _ => None,
        });
    let labels: Vec<&str> = st
        .labels()
        .into_iter()
        .filter(|(_, node)| *node == Some(n.id.as_str()))
        .map(|(l, _)| l)
        .collect();
    json!({
        "node": n.id,
        "op": n.op,
        "at": rfc3339_of(&n.id),
        "parent": n.parents.first(),
        "labels": labels,
        "model": if n.model.provider.is_empty() { n.model.name.clone() } else { format!("{}/{}", n.model.provider, n.model.name) },
        "harness": n.harness.name,
        "by": n.by,
        "session": session,
        "why": n.why.clone().or_else(|| start["why"].as_str().map(String::from)),
        "task": start.get("task"),
        "calls": stop.as_ref().and_then(|(_, d)| d.get("calls").cloned()),
        "usd": stop.as_ref().and_then(|(_, d)| d.get("usd").and_then(|u| u.get("model")).cloned()),
        "reason": stop.as_ref().map(|(r, _)| r),
        "verdict": verdict_of(st, &n.id),
        "last_words": session.as_deref().and_then(|s| last_words(st, s)),
        "holds": n.world.as_ref().map(|w| w.holds.clone()),
    })
}

/// The node a read is about: the given one (an ID or a label), else the one the session started from.
fn node_arg(app: &App, sid: &str, node: Option<&str>) -> ApiResult<String> {
    match node {
        Some(n) => {
            let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
            let id = st
                .label(n)
                .map(String::from)
                .unwrap_or_else(|| n.to_string());
            st.node(&id)
                .map(|_| id.clone())
                .ok_or_else(|| ApiError::not_found(format!("no node or label {n}")))
        }
        None => app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sid)
            .map(|l| l.node.clone())
            .ok_or_else(ApiError::unauthorized),
    }
}

/// `ooz-bridge lineage [NODE]`: the path from the first node to NODE.
pub fn lineage(app: &App, sid: &str, node: Option<&str>) -> ApiResult<Value> {
    let id = node_arg(app, sid, node)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Value::Array(
        st.lineage(&id).into_iter().map(|n| step(&st, n)).collect(),
    ))
}

/// `ooz-bridge children [NODE]`: the nodes made from NODE, and the sessions from it still running.
pub fn children(app: &App, sid: &str, node: Option<&str>) -> ApiResult<Value> {
    let id = node_arg(app, sid, node)?;
    let running: Vec<(String, u64, f64)> = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, l)| l.node == id)
        .map(|(s, l)| (s.clone(), l.calls, l.spent_usd))
        .collect();
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<Value> = st.children(&id).into_iter().map(|n| step(&st, n)).collect();
    for (s, calls, usd) in running {
        let start = start_data(&st, &s);
        out.push(json!({
            "node": null, "session": s, "status": "running", "at": rfc3339_of(&s),
            "labels": start.get("advance").and_then(Value::as_str).map(|a| vec![a]).unwrap_or_default(),
            "why": start.get("why"), "task": start.get("task"),
            "calls": calls, "usd": (usd * 1e6).round() / 1e6,
            "last_words": last_words(&st, &s),
        }));
    }
    Ok(Value::Array(out))
}

/// `ooz-bridge leaves`: the tips of the tree, best verdict first.
pub fn leaves(app: &App, limit: usize) -> Value {
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<Value> = st.leaves(None).into_iter().map(|n| step(&st, n)).collect();
    let score = |x: &Value| x.pointer("/verdict/score").and_then(Value::as_f64);
    v.sort_by(|a, b| {
        score(b)
            .partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b["node"].as_str().cmp(&a["node"].as_str()))
    });
    v.truncate(limit);
    Value::Array(v)
}

/// `ooz-bridge verdict NODE`: every verdict on a node, the latest first.
pub fn verdicts(app: &App, sid: &str, node: Option<&str>) -> ApiResult<Value> {
    let id = node_arg(app, sid, node)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let v: Vec<Value> = st
        .notes_of(&id)
        .into_iter()
        .rev()
        .filter(|n| n.kind == "verdict")
        .map(|n| {
            json!({
                "node": id, "at": rfc3339_of(&n.id),
                "judge": n.data.get("judge").and_then(|j| j.get("name")),
                "score": n.data.get("score"), "result": n.data.get("result"),
                "error": n.data.get("error"),
            })
        })
        .collect();
    Ok(Value::Array(v))
}

/// `ooz-bridge cat NODE:PATH`: a text file from another node's disk. The disk is restored into a machine that lives
/// only for this read (like `ooz diff`); one at a time per session, 10 a minute.
pub async fn cat(app: &Arc<App>, sid: &str, node: &str, path: &str) -> ApiResult<Value> {
    let id = node_arg(app, sid, Some(node))?;
    {
        let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live.get_mut(sid).ok_or_else(ApiError::unauthorized)?;
        l.reads.retain(|t| t.elapsed() < Duration::from_secs(60));
        if l.reading || l.reads.len() >= CAT_PER_MINUTE {
            return Err(ApiError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "cat reads one file at a time, {CAT_PER_MINUTE} a minute (each read starts a machine)"
                ),
            ));
        }
        l.reading = true;
        l.reads.push(Instant::now());
    }
    // In a task of its own: when the bridge gives up (it waits 30 s), the machine is still destroyed and the session
    // may read again.
    let (app, sid, path) = (app.clone(), sid.to_string(), path.to_string());
    crate::api::detached(async move {
        let res = cat_inner(&app, &id, &path).await;
        if let Some(l) = app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&sid)
        {
            l.reading = false;
        }
        res
    })
    .await
}

async fn cat_inner(app: &Arc<App>, id: &str, path: &str) -> ApiResult<Value> {
    let node = ops::get_node(app, id)?;
    let world = node
        .world
        .clone()
        .ok_or_else(|| ApiError::invalid("this node has no disk"))?;
    let workdir = node
        .harness
        .workdir
        .clone()
        .or_else(|| {
            world
                .recipe
                .get("workdir")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_else(|| "/".into());
    let full = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/{}", workdir.trim_end_matches('/'), path)
    };
    if full.contains('\'') || full.split('/').any(|c| c == "..") {
        return Err(ApiError::invalid(format!("bad path {path:?}")));
    }
    // ooz's own session files (the session token) and the throwaway machine's processes are not the node's disk.
    let parts: Vec<&str> = full
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    if matches!(
        parts.as_slice(),
        ["run", "ooz", ..] | ["proc", ..] | ["sys", ..]
    ) {
        return Err(ApiError::new(
            axum::http::StatusCode::FORBIDDEN,
            "forbidden",
            format!("{full}: cat does not read /run/ooz, /proc or /sys"),
        ));
    }
    let pool = app.pool(&world.backend)?;
    let meta = json!({"purpose": "cat", "name": format!("cat-{}", ops::short_id(id)), "node": id});
    let lives = pool.restore(&world.snapshot, 1, &meta).await?;
    let live = lives
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::internal("restore returned no machine"))?;
    ops::still(&pool, &live).await;
    let read = async {
        // From `/`, relative: the same command works in worlds that map the machine's root.
        let size = pool
            .exec(
                &live,
                &format!("wc -c < '.{full}'"),
                &json!({}),
                Some("/"),
                30,
            )
            .await?;
        if size.exit != 0 {
            return Err(ApiError::not_found(format!("no file {full} on node {id}")));
        }
        let n: u64 = size.stdout.trim().parse().unwrap_or(0);
        if n > CAT_MAX {
            return Err(ApiError::invalid(format!(
                "{full} is {n} bytes; cat reads files up to {} KB",
                CAT_MAX / 1024
            )));
        }
        let bytes = pool.read(&live, &full).await?;
        let text = String::from_utf8(bytes)
            .ok()
            .filter(|t| !t.contains('\0'))
            .ok_or_else(|| ApiError::invalid(format!("{full} is not a text file")))?;
        Ok(json!({"node": id, "path": full, "bytes": n, "text": text}))
    }
    .await;
    let _ = pool.destroy(&live).await;
    res_log(id, &full, &read);
    read
}

fn res_log(id: &str, path: &str, r: &ApiResult<Value>) {
    match r {
        Ok(v) => tracing::info!("cat {}:{path} ({} B)", ops::short_id(id), v["bytes"]),
        Err(e) => tracing::info!("cat {}:{path}: {}", ops::short_id(id), e.message),
    }
}
