//! HTTP API of oozd. Three kinds of callers, three keys:
//! - project key: CLI, scripts, orchestrator agents (everything under /v1 except the two groups below);
//! - proxy key: ooz-proxy (/v1/tokens, /v1/calls);
//! - session token: ooz-bridge inside a machine (/v1/bridge/*).

use crate::alarm;
use crate::app::{ApiError, ApiResult, App, obj};
use crate::ops;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures_util::stream::{self, Stream, StreamExt};
use ooz_types::{Data, Kind, Note, Record, Session, new_id};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_stream::wrappers::BroadcastStream;

pub(crate) type S = State<Arc<App>>;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/nodes", post(create))
        .route("/v1/nodes/{id}/fork", post(fork))
        .route("/v1/nodes/{id}/judge", post(judge))
        .route("/v1/diff", post(diff))
        .route("/v1/nodes/{id}/disk", delete(rm_disk))
        .route("/v1/prune", post(prune))
        .route("/v1/nodes/{id}/lineage", get(lineage))
        .route("/v1/nodes/{id}/children", get(children))
        .route("/v1/nodes/{id}/history", get(history))
        .route("/v1/leaves", get(leaves))
        .route("/v1/show/{id}", get(show))
        .route("/v1/records", get(records))
        .route("/v1/stream", get(stream_records))
        .route("/v1/sessions", get(sessions))
        .route("/v1/sessions/{id}", get(session))
        .route("/v1/sessions/{id}/stop", post(stop_session))
        .route("/v1/sessions/{id}/sleep", post(sleep_session))
        .route("/v1/labels", get(labels))
        .route("/v1/labels/{name}", put(put_label))
        .route("/v1/notes", post(post_note).get(get_notes))
        .route("/v1/blobs", put(blob_put))
        .route("/v1/blobs/{sha}", get(blob_get))
        .route("/v1/tokens/{token}", get(token_info))
        .route("/v1/calls", post(record_call))
        .route("/v1/calls/mark", post(mark_call))
        .route("/v1/bridge/whoami", get(bridge_whoami))
        .route("/v1/bridge/channels", get(bridge_channels))
        .route("/v1/bridge/read", get(bridge_read))
        .route("/v1/bridge/inbox", get(bridge_inbox))
        .route("/v1/bridge/post", post(bridge_post))
        .route("/v1/bridge/sleep", post(bridge_sleep))
        .route("/v1/bridge/exited", post(bridge_exited))
        .route("/v1/bridge/deliver", get(bridge_deliver))
        .route("/v1/bridge/fork", post(bridge_fork))
        .route("/v1/bridge/lineage", get(bridge_lineage))
        .route("/v1/bridge/children", get(bridge_children))
        .route("/v1/bridge/leaves", get(bridge_leaves))
        .route("/v1/bridge/verdict", get(bridge_verdict))
        .route("/v1/bridge/cat", get(bridge_cat))
        .route("/v1/bridge/fork/{id}", get(bridge_fork_state))
        .route(
            "/v1/bridge/webhooks",
            post(bridge_webhook_create).get(bridge_webhook_list),
        )
        .route("/v1/bridge/webhooks/{name}", delete(bridge_webhook_rm))
        .route("/v1/webhooks", post(webhook_create).get(webhook_list))
        .route("/v1/webhooks/{which}", delete(webhook_rm))
        // Public: the token in the path is the only key.
        .route("/v1/hooks/{token}", post(hook_ring))
        .route("/v1/bridge/deliver/{id}", post(bridge_answer))
        .route("/mcp", post(crate::mcp::handle))
        .fallback(not_found)
        // The extractors' own limit; `limit_body` sets the one for each caller.
        .layer(axum::extract::DefaultBodyLimit::max(BIG_BODY))
        .layer(axum::middleware::from_fn_with_state(
            app.clone(),
            limit_body,
        ))
        .with_state(app)
}

/// Request bodies of the project and the proxy: files, blobs, whole model calls.
const BIG_BODY: usize = 256 * 1024 * 1024;
/// An agent's requests (messages, answers, MCP calls).
const SESSION_BODY: usize = 16 * 1024 * 1024;
/// Anyone else (the request is refused for its key anyway).
const ANON_BODY: usize = 64 * 1024;

/// The body limit by who asks, checked before the body is read, so a client without a key cannot make the daemon hold
/// hundreds of megabytes (the daemon may be reachable from the internet through `[daemon] public_url` or the tunnel,
/// and a webhook's URL is meant to be shared). A webhook's body is at most 16 KB whatever its token.
async fn limit_body(
    State(app): S,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let hook = req.uri().path().starts_with("/v1/hooks/");
    let max = if hook {
        crate::webhooks::BODY_MAX
    } else {
        match crate::app::bearer(req.headers()) {
            Some(k) if k == app.project_key || k == app.proxy_key => BIG_BODY,
            Some(k) if app.session_of_token(k, false).is_some() => SESSION_BODY,
            _ => ANON_BODY,
        }
    };
    let too_big = || {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "invalid",
            if hook {
                format!("a webhook message is at most {} KB", max / 1024)
            } else {
                format!("a request body here is at most {} KB", max / 1024)
            },
        )
        .into_response()
    };
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > max) {
        return too_big();
    }
    let (parts, body) = req.into_parts();
    match axum::body::to_bytes(body, max).await {
        Ok(bytes) => {
            next.run(axum::extract::Request::from_parts(
                parts,
                axum::body::Body::from(bytes),
            ))
            .await
        }
        Err(_) => too_big(),
    }
}

/// Any other path: logged, so a client that asks for something the daemon does not serve shows in its log.
async fn not_found(method: axum::http::Method, uri: axum::http::Uri) -> ApiError {
    tracing::info!("no such endpoint: {method} {uri}");
    ApiError::not_found(format!(
        "no endpoint {method} {} (`ooz schema` lists them)",
        uri.path()
    ))
}

/// Run work that holds a machine (a restore, then a destroy) in a task of its own. When the client goes away (Ctrl-C,
/// its timeout) axum drops the handler, and work run inside it would stop between the two, leaving the machine
/// running at the provider.
pub(crate) async fn detached<T: Send + 'static>(
    work: impl std::future::Future<Output = ApiResult<T>> + Send + 'static,
) -> ApiResult<T> {
    tokio::spawn(work)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
}

fn body<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> ApiResult<T> {
    if bytes.is_empty() {
        return Ok(serde_json::from_str("{}")?);
    }
    Ok(serde_json::from_slice(bytes)?)
}

async fn health(State(app): S) -> Json<Value> {
    Json(json!({"ok": true, "store": app.cfg.store, "build": app.cfg.build}))
}

// ---------- write ----------

async fn create(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req = body(&b)?;
    let node = detached(async move { ops::create(&app, req).await }).await?;
    Ok(Json(serde_json::to_value(node)?))
}

async fn fork(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    Ok(Json(ops::fork(&app, &id, body(&b)?).await?))
}

async fn judge(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req = body(&b)?;
    let note = detached(async move { ops::judge(&app, &id, req).await }).await?;
    Ok(Json(serde_json::to_value(note)?))
}

#[derive(Deserialize)]
struct RmQ {
    #[serde(default)]
    force: bool,
}

async fn rm_disk(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<RmQ>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    Ok(Json(
        detached(async move { ops::rm_disk(&app, &id, q.force).await }).await?,
    ))
}

async fn prune(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req = body(&b)?;
    Ok(Json(
        detached(async move { ops::prune(&app, req).await }).await?,
    ))
}

async fn diff(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req = body(&b)?;
    Ok(Json(
        detached(async move { ops::diff(&app, req).await }).await?,
    ))
}

#[derive(Deserialize)]
struct LabelReq {
    node: Option<String>,
}

async fn put_label(
    State(app): S,
    h: HeaderMap,
    Path(name): Path<String>,
    b: Bytes,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req: LabelReq = body(&b)?;
    let l = ops::move_label(&app, &name, req.node.as_deref(), &app.cfg.user)?;
    Ok(Json(serde_json::to_value(l)?))
}

#[derive(Deserialize)]
struct NoteReq {
    node: Option<String>,
    kind: String,
    #[serde(default)]
    data: Data,
}

async fn post_note(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req: NoteReq = body(&b)?;
    let n = Note {
        id: new_id(),
        by: app.cfg.user.clone(),
        node: req.node,
        kind: req.kind,
        data: req.data,
    };
    app.append(Record::Note(n.clone()))?;
    let mut v = serde_json::to_value(&n)?;
    if let Some(d) = crate::doorbell::on_note(&app, &n) {
        v["delivery"] = json!(d);
    }
    Ok(Json(v))
}

async fn blob_put(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let sha = app.blob_put(&b)?;
    Ok(Json(json!({"sha256": sha})))
}

async fn blob_get(State(app): S, h: HeaderMap, Path(sha): Path<String>) -> ApiResult<Response> {
    app.check_project(&h)?;
    let sha = sha.strip_prefix("blob:sha256:").unwrap_or(&sha).to_string();
    let bytes = app
        .store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .blob_get(&sha)
        .map_err(|_| ApiError::not_found("no such blob"))?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

async fn stop_session(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live
        .get_mut(&id)
        .ok_or_else(|| ApiError::not_found("no live session with this id"))?;
    // A session whose machine could not be frozen: try the freeze again.
    if let Some(p) = l.pending.take() {
        l.status = "stopping".into();
        let backend = l.backend.clone();
        drop(live);
        let pool = app.pool(&backend)?;
        tokio::spawn(ops::retry_pending(app.clone(), pool, id.clone(), p));
        return Ok(Json(
            json!({"session": id, "stopping": true, "retrying_freeze": true}),
        ));
    }
    l.stop_requested = true;
    Ok(Json(json!({"session": id, "stopping": true})))
}

/// `ooz sleep`: end the session with the machine's memory frozen too; a session from the node it writes wakes the
/// processes where they stopped. Only backends whose machines keep memory (`caps().ram_snapshot`).
async fn sleep_session(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let backend = {
        let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live
            .get(&id)
            .ok_or_else(|| ApiError::not_found("no live session with this id"))?;
        if l.pending.is_some() {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "conflict",
                "its machine could not be frozen; `ooz stop` tries again",
            ));
        }
        if l.status != "running" {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "conflict",
                format!("the session is {}, not running", l.status),
            ));
        }
        l.backend.clone()
    };
    let pool = app.pool(&backend)?;
    if pool.caps().await?["ram_snapshot"] != true {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "unsupported",
            format!(
                "backend {backend} keeps only the disk, so a machine cannot sleep with its memory; `ooz stop` freezes \
                 the disk. Memory: e2b, daytona, blaxel, freestyle, morph, podman, cube\n→ ooz help backends"
            ),
        ));
    }
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live
        .get_mut(&id)
        .ok_or_else(|| ApiError::not_found("no live session with this id"))?;
    if l.rm {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "this session runs with --rm: it keeps no disk, so it cannot sleep with one; `ooz stop` ends it",
        ));
    }
    l.sleep_requested = true;
    l.stop_requested = true;
    Ok(Json(
        json!({"session": id, "sleeping": true, "relay": l.relay}),
    ))
}

// ---------- read ----------

fn tagged(r: &Record) -> Value {
    serde_json::to_value(r).unwrap_or(Value::Null)
}

/// Pending alarms by node, taken before the store lock (never both at once the other way round).
fn alarms_now(app: &App) -> std::collections::HashMap<String, chrono::DateTime<chrono::Utc>> {
    app.alarms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(n, a)| (n.clone(), a.at))
        .collect()
}

/// A sleeping node with an alarm gets `wakes` (RFC 3339, UTC) and `wakes_in_s`. Takes a node, a list of nodes or a
/// list of tagged records.
fn with_wakes(
    wakes: &std::collections::HashMap<String, chrono::DateTime<chrono::Utc>>,
    mut v: Value,
) -> Value {
    if wakes.is_empty() {
        return v;
    }
    let now = chrono::Utc::now();
    let mark = |n: &mut Value| {
        if let Some(at) = n["id"].as_str().and_then(|id| wakes.get(id)) {
            n["wakes"] = json!(alarm::rfc3339(*at));
            n["wakes_in_s"] = json!((*at - now).num_seconds().max(0));
        }
    };
    match &mut v {
        Value::Array(a) => {
            for x in a {
                if x["kind"] == "node" {
                    mark(&mut x["rec"]);
                } else if x.get("rec").is_none() {
                    mark(x);
                }
            }
        }
        n => mark(n),
    }
    v
}

async fn lineage(State(app): S, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let wakes = alarms_now(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    if st.node(&id).is_none() {
        return Err(ApiError::not_found("no such node"));
    }
    Ok(Json(with_wakes(
        &wakes,
        serde_json::to_value(st.lineage(&id))?,
    )))
}

async fn children(State(app): S, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Json(serde_json::to_value(st.children(&id))?))
}

#[derive(Deserialize)]
struct LeavesQ {
    under: Option<String>,
}

async fn leaves(State(app): S, h: HeaderMap, Query(q): Query<LeavesQ>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let wakes = alarms_now(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let leaves = st.leaves(q.under.as_deref());
    let mut v = serde_json::to_value(&leaves)?;
    if let Value::Array(a) = &mut v {
        for (x, n) in a.iter_mut().zip(&leaves) {
            x["disk"] = ops::disk_view(&st, n);
        }
    }
    Ok(Json(with_wakes(&wakes, v)))
}

#[derive(Deserialize)]
struct HistoryQ {
    #[serde(default)]
    conv: usize,
    format: Option<String>,
}

async fn history(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HistoryQ>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let node = st
        .node(&id)
        .ok_or_else(|| ApiError::not_found("no such node"))?;
    let Some(head) = node.history.get(q.conv) else {
        return Ok(Json(json!([])));
    };
    let chain = st.chain(head);
    if q.format.as_deref() == Some("openai") {
        return Ok(Json(Value::Array(
            chain.iter().map(|e| e.msg.clone()).collect(),
        )));
    }
    Ok(Json(serde_json::to_value(chain)?))
}

async fn show(State(app): S, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let live = live_view(&app);
    let wakes = alarms_now(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    // A label name resolves to its node.
    let id = st.label(&id).map(String::from).unwrap_or(id);
    let rec = st
        .get(&id)
        .ok_or_else(|| ApiError::not_found(format!("{id} not found")))?;
    let mut out = json!({"record": tagged(rec)});
    match rec {
        Record::Node(n) => {
            out["record"]["rec"] = with_wakes(&wakes, out["record"]["rec"].take());
            out["record"]["rec"]["disk"] = ops::disk_view(&st, n);
            out["children"] = json!(st.children(&n.id).iter().map(|c| &c.id).collect::<Vec<_>>());
            out["notes"] = serde_json::to_value(st.notes_of(&n.id))?;
            out["labels"] = json!(
                st.labels()
                    .into_iter()
                    .filter(|(_, node)| *node == Some(n.id.as_str()))
                    .map(|(l, _)| l)
                    .collect::<Vec<_>>()
            );
            let started: Vec<&Session> = st
                .scan(Some(Kind::Session), None)
                .filter_map(|r| match r {
                    Record::Session(s @ Session::Start { from, .. }) if *from == n.id => Some(s),
                    _ => None,
                })
                .collect();
            out["sessions_from"] = serde_json::to_value(started)?;
            if let Some(sid) = n.by.strip_prefix("session:") {
                let stop = st.session_stop(sid);
                let telemetry = crate::telemetry::session(
                    &st.entries_by(&format!("session:{sid}")),
                    record_ms(sid),
                    end_ms(stop),
                );
                out["made_by"] =
                    json!({"start": st.session_start(sid), "stop": stop, "telemetry": telemetry});
            }
        }
        Record::Session(s) => {
            let sid = s.session_id().to_string();
            if let Some(start) = st.session_start(&sid) {
                for (k, v) in session_view(&st, &live, start)
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    out[k] = v.clone();
                }
            }
            out["live"] = json!(live.contains_key(&sid));
        }
        _ => {}
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct RecordsQ {
    kind: Option<Kind>,
    after: Option<String>,
    by: Option<String>,
    limit: Option<usize>,
}

async fn records(State(app): S, h: HeaderMap, Query(q): Query<RecordsQ>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let wakes = alarms_now(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let limit = q.limit.unwrap_or(usize::MAX);
    let out: Vec<Value> = st
        .scan(q.kind, q.after.as_deref())
        .filter(|r| q.by.as_deref().is_none_or(|b| record_by(r) == b))
        .take(limit)
        .map(tagged)
        .collect();
    Ok(Json(with_wakes(&wakes, Value::Array(out))))
}

fn record_by(r: &Record) -> &str {
    match r {
        Record::Node(n) => &n.by,
        Record::Entry(e) => &e.by,
        Record::Session(Session::Start { by, .. }) | Record::Session(Session::Stop { by, .. }) => {
            by
        }
        Record::Note(n) => &n.by,
        Record::Label(l) => &l.by,
    }
}

#[derive(Deserialize)]
struct StreamQ {
    after: Option<String>,
}

async fn stream_records(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<StreamQ>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    app.check_project(&h)?;
    // Subscribe before reading the backlog so nothing falls between the two. A live event is skipped only if the
    // backlog already sent it: comparing IDs would drop a record with an older ID appended late (a session's ID is
    // made before its machine is up).
    let rx = app.events.subscribe();
    let backlog: Vec<Record> = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        st.scan(None, q.after.as_deref()).cloned().collect()
    };
    let sent: std::collections::HashSet<String> =
        backlog.iter().map(|r| r.id().to_string()).collect();
    let sent = std::sync::Arc::new(sent);
    let ev = |r: &Record| {
        Ok(Event::default()
            .id(r.id())
            .event("record")
            .data(serde_json::to_string(r).unwrap_or_default()))
    };
    let head = stream::iter(backlog.iter().map(ev).collect::<Vec<_>>());
    let live = BroadcastStream::new(rx).filter_map(move |r| {
        let sent = sent.clone();
        async move {
            match r {
                Ok(r) if !sent.contains(r.id()) => Some(Ok(Event::default()
                    .id(r.id())
                    .event("record")
                    .data(serde_json::to_string(&r).unwrap_or_default()))),
                _ => None,
            }
        }
    });
    Ok(Sse::new(head.chain(live)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Deserialize)]
struct SessionsQ {
    live: Option<u8>,
}

/// What a live session has used so far.
struct LiveInfo {
    status: String,
    spent: f64,
    calls: u64,
    elapsed_s: u64,
    freeze_error: Option<String>,
    /// Seconds without a model call in flight or any other sign of work.
    quiet_s: Option<u64>,
}

/// Status, spend, calls and time of every live session. Lock order rule: `live` may be taken before `store` (the
/// call recorder holds `live` while appending), never while holding `store`; so read this first, then lock the store.
fn live_view(app: &App) -> std::collections::HashMap<String, LiveInfo> {
    app.live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(k, l)| {
            let info = LiveInfo {
                status: l.status.clone(),
                spent: l.spent_usd,
                calls: l.calls,
                elapsed_s: l.started.elapsed().as_secs(),
                freeze_error: l.pending.as_ref().map(|p| p.freeze_error.clone()),
                quiet_s: (l.inflight <= 0).then(|| l.last_activity.elapsed().as_secs()),
            };
            (k.clone(), info)
        })
        .collect()
}

/// One session as `ps`, `show` and `wait` read it: its records, its status, and what it used against its limits
/// (live numbers while it runs, the stop record's after).
/// When a record was written, from its ID.
fn record_ms(id: &str) -> i64 {
    ooz_types::id_millis(id).unwrap_or(0) as i64
}

/// When a session ended (its stop record), or now while it runs.
fn end_ms(stop: Option<&Session>) -> i64 {
    match stop {
        Some(s @ Session::Stop { .. }) => record_ms(s.id()),
        _ => chrono::Utc::now().timestamp_millis(),
    }
}

fn session_view(
    st: &ooz_store::Store,
    live: &std::collections::HashMap<String, LiveInfo>,
    start: &Session,
) -> Value {
    let id = start.session_id();
    let stop = st.session_stop(id);
    let limits = match start {
        Session::Start { data, .. } => data.get("limits").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let (status, spent, calls, elapsed) = match (live.get(id), stop) {
        (Some(l), _) => (
            l.status.clone(),
            json!(l.spent),
            json!(l.calls),
            json!(l.elapsed_s),
        ),
        (None, Some(Session::Stop { data, .. })) => (
            "stopped".to_string(),
            data.get("usd")
                .and_then(|u| u.get("model"))
                .cloned()
                .unwrap_or(Value::Null),
            data.get("calls").cloned().unwrap_or(Value::Null),
            data.get("wall_s").cloned().unwrap_or(Value::Null),
        ),
        _ => ("stopped".to_string(), Value::Null, Value::Null, Value::Null),
    };
    // Which hosts served the session's calls, and whether any was outside the pin of the route it ran with.
    let entries = st.entries_by(&format!("session:{id}"));
    let mut served: BTreeMap<String, u64> = BTreeMap::new();
    for e in &entries {
        if let Some(p) = e
            .data
            .get("served")
            .and_then(|s| s.get("provider"))
            .and_then(Value::as_str)
        {
            *served.entry(p.to_string()).or_default() += 1;
        }
    }
    let pin = match start {
        Session::Start { from, .. } => st
            .node(from)
            .map(|n| ooz_types::pinned_hosts(&Value::Object(n.model.params.clone())))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let outside = served.keys().any(|p| ooz_types::outside_pin(p, &pin));
    let telemetry = crate::telemetry::session(&entries, record_ms(id), end_ms(stop));
    json!({
        "telemetry": telemetry,
        "start": start,
        "stop": stop,
        "status": status,
        "spent_usd": spent,
        "calls": calls,
        "elapsed_s": elapsed,
        "limits": limits,
        "entries": entries.len(),
        "served_by": served,
        "pin": pin,
        "outside_pin": outside,
        "freeze_error": live.get(id).and_then(|l| l.freeze_error.clone()),
        "quiet_s": live.get(id).and_then(|l| l.quiet_s),
    })
}

async fn sessions(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<SessionsQ>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let live = live_view(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for r in st.scan(Some(Kind::Session), None) {
        if let Record::Session(s @ Session::Start { id, .. }) = r {
            if q.live == Some(1) && !live.contains_key(id) {
                continue;
            }
            out.push(session_view(&st, &live, s));
        }
    }
    Ok(Json(Value::Array(out)))
}

async fn session(State(app): S, h: HeaderMap, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let live = live_view(&app);
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let start = st
        .session_start(&id)
        .ok_or_else(|| ApiError::not_found("no such session"))?;
    Ok(Json(session_view(&st, &live, start)))
}

async fn labels(State(app): S, h: HeaderMap) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let m: BTreeMap<&str, Option<&str>> = st.labels().into_iter().collect();
    Ok(Json(serde_json::to_value(m)?))
}

#[derive(Deserialize)]
struct NotesQ {
    kind: Option<String>,
    to: Option<String>,
    node: Option<String>,
    after: Option<String>,
}

async fn get_notes(State(app): S, h: HeaderMap, Query(q): Query<NotesQ>) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let out: Vec<&Note> = st
        .scan(Some(Kind::Note), q.after.as_deref())
        .filter_map(|r| match r {
            Record::Note(n) => Some(n),
            _ => None,
        })
        .filter(|n| q.kind.as_deref().is_none_or(|k| n.kind == k))
        .filter(|n| {
            q.node
                .as_deref()
                .is_none_or(|x| n.node.as_deref() == Some(x))
        })
        .filter(|n| {
            q.to.as_deref()
                .is_none_or(|t| n.data.get("to").and_then(Value::as_str) == Some(t))
        })
        .collect();
    Ok(Json(serde_json::to_value(out)?))
}

// ---------- proxy ----------

async fn token_info(
    State(app): S,
    h: HeaderMap,
    Path(token): Path<String>,
) -> ApiResult<Json<Value>> {
    app.check_proxy(&h)?;
    let sid = app
        .tokens
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&token)
        .cloned()
        .ok_or_else(|| ApiError::not_found("unknown or expired token"))?;
    let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live
        .get(&sid)
        .ok_or_else(|| ApiError::not_found("session is not live"))?;
    let mut info = json!({
        "session": sid,
        "node": l.node,
        "model": l.model,
        "limit_usd": l.limits.budget,
        "spent_usd": l.spent_usd,
        "calls": l.calls,
        "limit_calls": l.limits.calls,
        "active": !l.limits.spent(l.spent_usd, l.calls) && !l.stop_requested,
    });
    // Only for a world without internet: the proxy then leaves out of the calls what would use it at the provider.
    if l.no_internet {
        info["internet"] = json!(false);
    }
    Ok(Json(info))
}

#[derive(Deserialize)]
struct CallReq {
    token: String,
    request: Value,
    response: Value,
    #[serde(default)]
    meta: Data,
}

/// The proxy reports a finished model call; its messages become entries of the session's conversation.
#[derive(Deserialize)]
struct MarkReq {
    session: String,
    event: String,
}

/// The proxy: a model call of a session started or ended (the daemon never puts a session to sleep mid-call).
async fn mark_call(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_proxy(&h)?;
    let req: MarkReq = body(&b)?;
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(l) = live.get_mut(&req.session) {
        l.inflight += if req.event == "start" { 1 } else { -1 };
        l.last_activity = std::time::Instant::now();
    }
    Ok(Json(json!({"ok": true})))
}

async fn record_call(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_proxy(&h)?;
    let req: CallReq = body(&b)?;
    // A token retired while its call ran (a fork of the live agent) still has the call recorded.
    let sid = app
        .session_of_token(&req.token, true)
        .ok_or_else(|| ApiError::not_found("unknown or expired token"))?;
    let messages = req
        .request
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let message = req
        .response
        .get("message")
        .cloned()
        .ok_or_else(|| ApiError::invalid("response.message missing"))?;
    let cost = req
        .response
        .pointer("/usage/cost")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    // Request parts other than messages: tools go to a blob (they repeat on every call), the rest stays inline.
    let mut params = req.request.as_object().cloned().unwrap_or_default();
    params.remove("messages");
    let tools = params.remove("tools");
    let mut resp_data = obj(json!({
        "usage": req.response.get("usage"),
        "served": {"model": req.response.get("model"), "provider": req.response.get("provider"), "id": req.response.get("id")},
        "finish_reason": req.response.get("finish_reason"),
        "request": {"params": params},
    }));
    if let Some(t) = tools.filter(|t| !t.is_null()) {
        let sha = app.blob_put(serde_json::to_string(&t)?.as_bytes())?;
        resp_data["request"]["tools"] = json!(ooz_types::blob_ref(&sha));
    }
    for (k, v) in req.meta {
        resp_data.insert(k, v);
    }
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live
        .get_mut(&sid)
        .ok_or_else(|| ApiError::not_found("session is not live"))?;
    let entries = l
        .conv
        .plan_call(&format!("session:{sid}"), &messages, message, resp_data);
    l.calls += 1;
    l.spent_usd += cost;
    l.last_activity = std::time::Instant::now();
    let mut ids = Vec::new();
    for e in entries {
        ids.push(e.id.clone());
        app.append(Record::Entry(e))?;
    }
    tracing::info!(
        "session {}: model call #{} recorded: {} new entries (of {} messages sent), ${:.4} so far",
        crate::ops::short_id(&sid),
        l.calls,
        ids.len(),
        messages.len() + 1,
        l.spent_usd
    );
    Ok(Json(
        json!({"session": sid, "entries": ids, "spent_usd": l.spent_usd}),
    ))
}

// ---------- bridge (session token) ----------

fn msg_notes<'a>(
    st: &'a ooz_store::Store,
    after: Option<&str>,
) -> impl Iterator<Item = &'a Note> + 'a {
    st.scan(Some(Kind::Note), after).filter_map(|r| match r {
        Record::Note(n) if n.kind == "msg" => Some(n),
        _ => None,
    })
}

fn note_view(n: &Note) -> Value {
    json!({"id": n.id, "by": n.by, "to": n.data.get("to"), "text": n.data.get("text"), "re": n.data.get("re")})
}

#[derive(Deserialize)]
struct WebhookReq {
    #[serde(default)]
    agent: Option<String>,
    name: String,
    expires: Option<String>,
    why: Option<String>,
}

async fn webhook_create(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    let req: WebhookReq = body(&b)?;
    let agent = req
        .agent
        .ok_or_else(|| ApiError::invalid("which agent: give its label"))?;
    Ok(Json(crate::webhooks::create(
        &app,
        &agent,
        &req.name,
        req.expires.as_deref(),
        req.why.as_deref(),
        &app.cfg.user,
    )?))
}

async fn webhook_list(State(app): S, h: HeaderMap) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    Ok(Json(crate::webhooks::list(&app, None)))
}

async fn webhook_rm(
    State(app): S,
    h: HeaderMap,
    Path(which): Path<String>,
) -> ApiResult<Json<Value>> {
    app.check_project(&h)?;
    Ok(Json(crate::webhooks::remove(
        &app,
        &which,
        None,
        &app.cfg.user,
    )?))
}

/// The agent of a bridge session: webhooks from inside ring only the agent itself.
fn session_agent(app: &App, sid: &str) -> ApiResult<String> {
    app.live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .ok_or_else(ApiError::unauthorized)?
        .agent
        .clone()
        .ok_or_else(|| {
            ApiError::invalid(
                "this session has no agent label: a webhook rings an agent by its label (run from a label)",
            )
        })
}

pub(crate) async fn bridge_webhook_create(
    State(app): S,
    h: HeaderMap,
    b: Bytes,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: WebhookReq = body(&b)?;
    let agent = session_agent(&app, &sid)?;
    Ok(Json(crate::webhooks::create(
        &app,
        &agent,
        &req.name,
        req.expires.as_deref(),
        req.why.as_deref(),
        &format!("session:{sid}"),
    )?))
}

pub(crate) async fn bridge_webhook_list(State(app): S, h: HeaderMap) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let agent = session_agent(&app, &sid)?;
    Ok(Json(crate::webhooks::list(&app, Some(&agent))))
}

pub(crate) async fn bridge_webhook_rm(
    State(app): S,
    h: HeaderMap,
    Path(name): Path<String>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let agent = session_agent(&app, &sid)?;
    Ok(Json(crate::webhooks::remove(
        &app,
        &name,
        Some(&agent),
        &format!("session:{sid}"),
    )?))
}

/// `POST /v1/hooks/<token>`: anyone holding the URL rings its agent; the answer is 202 with the message ID.
async fn hook_ring(
    State(app): S,
    h: HeaderMap,
    Path(token): Path<String>,
    b: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let json_body = h
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    let v = crate::webhooks::ring(&app, &token, &b, json_body)?;
    Ok((StatusCode::ACCEPTED, Json(v)))
}

#[derive(Deserialize)]
pub(crate) struct NodeQ {
    node: Option<String>,
    limit: Option<usize>,
    path: Option<String>,
}

/// Graph reads for the agent: the same questions a person asks with `ooz lineage` and `ooz ls`, read only.
pub(crate) async fn bridge_lineage(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<NodeQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    Ok(Json(crate::graph::lineage(&app, &sid, q.node.as_deref())?))
}

pub(crate) async fn bridge_children(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<NodeQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    Ok(Json(crate::graph::children(&app, &sid, q.node.as_deref())?))
}

pub(crate) async fn bridge_leaves(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<NodeQ>,
) -> ApiResult<Json<Value>> {
    app.session_of(&h)?;
    Ok(Json(crate::graph::leaves(
        &app,
        q.limit.unwrap_or(20).min(200),
    )))
}

pub(crate) async fn bridge_verdict(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<NodeQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    Ok(Json(crate::graph::verdicts(&app, &sid, q.node.as_deref())?))
}

pub(crate) async fn bridge_cat(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<NodeQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let (node, path) = match (q.node, q.path) {
        (Some(n), Some(p)) => (n, p),
        _ => return Err(ApiError::invalid("give node and path")),
    };
    Ok(Json(crate::graph::cat(&app, &sid, &node, &path).await?))
}

#[derive(Deserialize)]
struct ForkSelfReq {
    n: Option<usize>,
    label: Option<String>,
}

/// `ooz-bridge fork`: copies of this running machine, memory and all, while it goes on.
async fn bridge_fork(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: ForkSelfReq = body(&b)?;
    let label = req.label.map(|l| l.trim_start_matches('@').to_string());
    Ok(Json(
        ops::fork_live(&app, &sid, req.n.unwrap_or(1), label).await?,
    ))
}

/// The state of a fork this session asked for.
async fn bridge_fork_state(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    // The fork gave this session a new token while the bridge waited with the old one (an older bridge does not read
    // the session file again), so the old one may still ask how its fork went.
    let tok = crate::app::bearer(&h).ok_or_else(ApiError::unauthorized)?;
    let sid = app
        .session_of_token(tok, true)
        .ok_or_else(ApiError::unauthorized)?;
    let state = app
        .forks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned()
        .filter(|s| s["session"] == sid.as_str())
        .ok_or_else(|| ApiError::not_found(format!("no fork {id} of this session")))?;
    Ok(Json(state))
}

#[derive(Deserialize)]
struct DeliverQ {
    ids: String,
}

/// `ooz-bridge deliver`: the messages to hand to the harness, and its `deliver` command.
async fn bridge_deliver(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<DeliverQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let ids: Vec<&str> = q.ids.split(',').filter(|s| !s.is_empty()).collect();
    Ok(Json(crate::doorbell::messages_for(&app, &sid, &ids)?))
}

#[derive(Deserialize)]
struct AnswerReq {
    reply: Option<String>,
    error: Option<String>,
}

/// `ooz-bridge deliver`: the harness's answer to one message (or why there is none), as a note to its sender.
async fn bridge_answer(
    State(app): S,
    h: HeaderMap,
    Path(id): Path<String>,
    b: Bytes,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: AnswerReq = body(&b)?;
    // Only messages this agent may read; the same check as for reading them.
    crate::doorbell::messages_for(&app, &sid, &[id.as_str()])?;
    let (msg, existing) = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        (
            st.note(&id).cloned(),
            crate::doorbell::answer_of(&st, &id).cloned(),
        )
    };
    let msg = msg.ok_or_else(|| ApiError::not_found(format!("no message {id}")))?;
    // A second delivery of the same message: keep the first answer.
    if let Some(a) = existing {
        return Ok(Json(note_view(&a)));
    }
    let (text, error) = match (req.reply, req.error) {
        (Some(r), _) => (r, false),
        (None, Some(e)) => (format!("not delivered: {e}"), true),
        (None, None) => return Err(ApiError::invalid("give reply or error")),
    };
    let n = crate::doorbell::answer(&app, &msg, &format!("session:{sid}"), &text, error)?;
    tracing::info!(
        "session {}: {} to message {id} through its channel ({} B)",
        crate::ops::short_id(&sid),
        if error { "error" } else { "answer" },
        text.len()
    );
    Ok(Json(note_view(&n)))
}

#[derive(Deserialize)]
struct SleepReq {
    until: Option<String>,
}

/// `ooz-bridge sleep [--until T]`: the agent asks to sleep with its memory now. It wakes at that time, at its earliest
/// job (crontab, Hermes) or when a person runs its node, whichever comes first.
async fn bridge_sleep(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: SleepReq = body(&b)?;
    let now = chrono::Utc::now();
    let until = match req.until.as_deref() {
        Some(u) => {
            let t = alarm::parse_until(u, now).ok_or_else(|| {
                ApiError::invalid(format!(
                    "--until {u:?}: give a time (2026-11-26T07:00:00Z; without a zone it is UTC) or a duration \
                     from now (90m, 2h)"
                ))
            })?;
            if t <= now {
                return Err(ApiError::invalid(format!(
                    "--until {u:?} is not in the future (now: {})",
                    alarm::rfc3339(now)
                )));
            }
            Some(t)
        }
        None => None,
    };
    let backend = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sid)
        .map(|l| l.backend.clone())
        .ok_or_else(ApiError::unauthorized)?;
    let pool = app.pool(&backend)?;
    if pool.caps().await?["ram_snapshot"] != true {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "unsupported",
            format!(
                "this machine runs on {backend}, which keeps only the disk: it cannot sleep with its memory. To wait, \
                 just wait; to stop, exit"
            ),
        ));
    }
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live.get_mut(&sid).ok_or_else(ApiError::unauthorized)?;
    if l.stop_requested {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "this session is already ending",
        ));
    }
    if l.rm {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            "this session runs with --rm: it keeps no disk, so it cannot sleep with one; `ooz stop` ends it",
        ));
    }
    l.wake_at = until;
    l.sleep_requested = true;
    l.stop_requested = true;
    tracing::info!(
        "session {}: the agent asked to sleep{}",
        ops::short_id(&sid),
        until
            .map(|t| format!(" until {}", alarm::rfc3339(t)))
            .unwrap_or_default()
    );
    Ok(Json(json!({
        "session": sid,
        "sleeping": true,
        "until": until.map(alarm::rfc3339),
        "until_unix": until.map(|t| t.timestamp()),
    })))
}

#[derive(Deserialize)]
struct ExitedReq {
    exit_code: i64,
}

/// `ooz-bridge exited CODE`, which the harness's command runs when the harness ends: the session's watch loop asks
/// the plugin about the process now instead of at its next poll, and ends the session with the exit code the plugin
/// answers. A report while the process still runs changes nothing.
async fn bridge_exited(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: ExitedReq = body(&b)?;
    let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live.get_mut(&sid).ok_or_else(ApiError::unauthorized)?;
    l.exit_reported = Some(req.exit_code);
    l.nudge.notify_one();
    Ok(Json(json!({"session": sid, "exit_code": req.exit_code})))
}

pub(crate) async fn bridge_whoami(State(app): S, h: HeaderMap) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    let l = live.get(&sid).ok_or_else(ApiError::unauthorized)?;
    let elapsed = l.started.elapsed().as_secs();
    let round = |x: f64| (x * 1e6).round() / 1e6;
    Ok(Json(json!({
        "session": sid,
        "node": l.node,
        "agent": l.agent,
        "model": l.model.name,
        "budget_usd": l.limits.budget,
        "spent_usd": round(l.spent_usd),
        "left_usd": round((l.limits.budget - l.spent_usd).max(0.0)),
        "calls": l.calls,
        "calls_limit": l.limits.calls,
        "elapsed_s": elapsed,
        "timeout_s": l.limits.timeout_s,
        "left_s": l.limits.timeout_s.saturating_sub(elapsed),
    })))
}

pub(crate) async fn bridge_channels(State(app): S, h: HeaderMap) -> ApiResult<Json<Value>> {
    app.session_of(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let mut chans: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for n in msg_notes(&st, None) {
        if let Some(to) = n
            .data
            .get("to")
            .and_then(Value::as_str)
            .filter(|t| t.starts_with('#'))
        {
            let e = chans.entry(to.to_string()).or_insert((0, String::new()));
            e.0 += 1;
            e.1 = n.id.clone();
        }
    }
    Ok(Json(Value::Array(
        chans
            .into_iter()
            .map(|(c, (n, last))| json!({"channel": c, "messages": n, "last": last}))
            .collect(),
    )))
}

#[derive(Deserialize)]
pub(crate) struct ReadQ {
    to: String,
    after: Option<String>,
    limit: Option<usize>,
    /// Only the newest N (for a reader without a cursor).
    last: Option<usize>,
}

pub(crate) async fn bridge_read(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<ReadQ>,
) -> ApiResult<Json<Value>> {
    app.session_of(&h)?;
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let all = msg_notes(&st, q.after.as_deref())
        .filter(|n| n.data.get("to").and_then(Value::as_str) == Some(q.to.as_str()));
    let out: Vec<Value> = match q.last {
        Some(n) => newest(all.map(note_view).collect(), n),
        None => all
            .take(q.limit.unwrap_or(50).min(200))
            .map(note_view)
            .collect(),
    };
    Ok(Json(Value::Array(out)))
}

/// The last `n` of a list, oldest first (at most 200).
fn newest(mut v: Vec<Value>, n: usize) -> Vec<Value> {
    let keep = n.min(200);
    if v.len() > keep {
        v.drain(..v.len() - keep);
    }
    v
}

#[derive(Deserialize)]
pub(crate) struct InboxQ {
    after: Option<String>,
    /// Only the newest N (for a reader without a cursor).
    last: Option<usize>,
}

/// Messages to this session, to its agent label, and replies to its own messages.
pub(crate) async fn bridge_inbox(
    State(app): S,
    h: HeaderMap,
    Query(q): Query<InboxQ>,
) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let agent = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sid)
        .and_then(|l| l.agent.clone());
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let me = format!("session:{sid}");
    let mine: Vec<String> = msg_notes(&st, None)
        .filter(|n| n.by == me)
        .map(|n| n.id.clone())
        .collect();
    let out: Vec<Value> = msg_notes(&st, q.after.as_deref())
        .filter(|n| {
            let to = n.data.get("to").and_then(Value::as_str).unwrap_or("");
            let re = n.data.get("re").and_then(Value::as_str).unwrap_or("");
            to == me
                || agent.as_deref().is_some_and(|a| to == format!("@{a}"))
                || mine.iter().any(|m| m == re)
        })
        .map(note_view)
        .collect();
    Ok(Json(Value::Array(match q.last {
        Some(n) => newest(out, n),
        None => out,
    })))
}

#[derive(Deserialize)]
struct PostReq {
    to: String,
    text: String,
    re: Option<String>,
    via: Option<String>,
}

pub(crate) async fn bridge_post(State(app): S, h: HeaderMap, b: Bytes) -> ApiResult<Json<Value>> {
    let sid = app.session_of(&h)?;
    let req: PostReq = body(&b)?;
    if req.text.len() > 2048 {
        return Err(ApiError::invalid(
            "text over 2 KB; put larger content in a file",
        ));
    }
    if !(req.to.starts_with('#') || req.to.starts_with('@') || req.to.starts_with("session:")) {
        return Err(ApiError::invalid(
            "to must be #channel, @agent or session:<id>",
        ));
    }
    // `channel` marks the answer to a message, which the doorbell takes as handled: only the daemon writes those
    // (`ooz-bridge deliver` posts them to /v1/bridge/deliver/ID), or one agent could answer another's messages.
    let via = match req.via.as_deref() {
        None | Some("cli") => "cli",
        Some("mcp") => "mcp",
        Some(v) => {
            return Err(ApiError::invalid(format!(
                "via {v:?}: a post is via cli or mcp; answers through a channel come from `ooz-bridge deliver`"
            )));
        }
    };
    {
        let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live.get_mut(&sid).ok_or_else(ApiError::unauthorized)?;
        l.posts.retain(|t| t.elapsed() < Duration::from_secs(60));
        if l.posts.len() >= 10 {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "10 messages per minute",
            ));
        }
        l.posts.push(Instant::now());
    }
    let n = Note {
        id: new_id(),
        by: format!("session:{sid}"),
        node: None,
        kind: "msg".into(),
        data: obj(json!({"to": req.to, "text": req.text, "re": req.re, "via": via})),
    };
    app.append(Record::Note(n.clone()))?;
    tracing::info!(
        "session {}: bridge post to {} ({} B)",
        crate::ops::short_id(&sid),
        req.to,
        req.text.len()
    );
    let mut v = note_view(&n);
    if let Some(d) = crate::doorbell::on_note(&app, &n) {
        v["delivery"] = json!(d);
    }
    Ok(Json(v))
}
