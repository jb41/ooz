//! Write operations that touch machines: create, fork/run (sessions), judge.

use crate::app::{ApiError, ApiResult, App, Limits, Live, fingerprint, new_secret, obj, render};
use crate::conv::ConvIndex;
use crate::plugin::Pool;
use base64::Engine;
use ooz_types::{
    Data, Harness, Label, ModelRoute, Node, NodeOp, Note, Record, Session, StopReason, WorldRef,
    blob_ref, new_id,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BRIDGE_PATH: &str = "/opt/ooz/bin/ooz-bridge";

/// `ooz-bridge` as a command that runs in `workdir`: a path relative to it, so the same command works in worlds that
/// map the machine's root (there `/opt` is this computer's).
pub(crate) fn bridge_from(workdir: &str) -> String {
    let up = "../".repeat(workdir.split('/').filter(|c| !c.is_empty()).count());
    format!("{up}{}", BRIDGE_PATH.trim_start_matches('/'))
}

/// The harness's command with the report of its end after it: when the harness ends, `ooz-bridge exited CODE` tells
/// the daemon, which then looks at once instead of at its next poll. The harness runs in its own `sh -c`, as the
/// plugins run a command, so nothing in it (an `exit`, an `exec`, a comment at the end) reaches the report; the whole
/// command ends with the harness's exit code, which is what `proc_status` answers. The harness's stdin, stdout and
/// stderr are the command's own; the shell around it writes to no stream (what it would say about a harness killed
/// by a signal goes nowhere, as before). The report says nothing, reads nothing and gives up after a few seconds
/// (`ooz-bridge` limits the call).
///
/// The harness gets its stderr back from a shell in between (`exec 2>&3`), not from a redirection on its command:
/// dash, the `sh` of Debian and Ubuntu, applies a command's redirections to itself while it waits for the command,
/// so with `sh -c … 2>&3` its "Killed" line for a harness ended by a signal went into the harness's stderr.
fn with_exit_report(command: &str, workdir: Option<&str>) -> String {
    format!(
        "exec 3>&2 2> /dev/null; sh -c 'exec 2>&3 3>&-; exec sh -c \"$1\"' sh {}; c=$?; \
         {} exited $c > /dev/null 2>&1 < /dev/null 3>&-; exit $c",
        sh_quote(command),
        bridge_from(workdir.unwrap_or("/"))
    )
}

#[derive(Deserialize)]
pub struct WorldSpec {
    pub backend: String,
    /// Passed to the plugin's `create`; oozd itself reads `setup`, `files` and `workdir`.
    #[serde(default)]
    pub recipe: Value,
}

#[derive(Deserialize)]
pub struct CreateReq {
    pub world: WorldSpec,
    pub harness: Harness,
    pub model: ModelRoute,
    #[serde(default)]
    pub files: Map<String, Value>,
    pub label: Option<String>,
    pub why: Option<String>,
}

/// Build a world from a recipe, install the harness and the bridge, freeze the disk, write a `create` node.
pub async fn create(app: &Arc<App>, req: CreateReq) -> ApiResult<Node> {
    check_reserved(&req.harness.env, "the harness env")?;
    app.check_reachable(&req.world.backend).await?;
    let pool = app.pool(&req.world.backend)?;
    // This machine keeps the internet (the image, setup, the harness's install); the ones restored from its node
    // will not. A backend that cannot start those is refused before anything is made.
    if without_internet(&req.world.recipe) {
        app.no_internet(&req.world.backend).await?;
    }
    let t0 = Instant::now();
    tracing::info!(
        "create: new {} machine from image {}, harness {}, model {}/{}",
        req.world.backend,
        req.world
            .recipe
            .get("image")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("?"),
        if req.harness.name.is_empty() {
            &req.harness.source
        } else {
            &req.harness.name
        },
        req.model.provider,
        req.model.name
    );
    let meta = json!({"purpose": "create", "name": "create"});
    let reach = app.reach(&req.world.backend).await?;
    let live = pool
        .create(&req.world.recipe, &meta, reach.as_deref())
        .await?;
    let res = prepare_world(app, &pool, &live, &req).await;
    let frozen = match res {
        Ok(log) => match pool.freeze(&live, &["disk"]).await {
            Ok(snap) => Ok((snap, log)),
            Err(e) => Err(ApiError::from(e)),
        },
        Err(e) => Err(e),
    };
    let _ = pool.destroy(&live).await;
    let ((snapshot, holds), log) = frozen?;
    let log_sha = app.blob_put(log.as_bytes())?;
    let node = Node {
        id: new_id(),
        parents: vec![],
        op: NodeOp::Create,
        by: app.cfg.user.clone(),
        why: req.why.clone(),
        model: req.model,
        harness: req.harness,
        history: vec![],
        world: Some(WorldRef {
            backend: req.world.backend.clone(),
            snapshot,
            holds,
            recipe: req.world.recipe,
        }),
        data: obj(
            json!({"setup_log": blob_ref(&log_sha), "create_s": t0.elapsed().as_secs_f64().round()}),
        ),
    };
    app.append(Record::Node(Box::new(node.clone())))?;
    tracing::info!(
        "create: node {} written ({:.0}s); nothing runs until `ooz run`",
        node.id,
        t0.elapsed().as_secs_f64()
    );
    if let Some(l) = req.label {
        move_label(app, &l, Some(&node.id), &app.cfg.user.clone())?;
    }
    Ok(node)
}

async fn prepare_world(
    app: &Arc<App>,
    pool: &Pool,
    live: &str,
    req: &CreateReq,
) -> ApiResult<String> {
    let mut log = String::new();
    let recipe = &req.world.recipe;
    // Setup runs from / (the workdir is for the harness and often comes from setup itself, e.g. a git clone).
    let mut env = recipe.get("env").cloned().unwrap_or(json!({}));
    // The version the harness pins, or the one asked for (`version = …`, `--harness NAME@VERSION`): presets install it.
    if !req.harness.version.is_empty()
        && let Some(o) = env.as_object_mut()
    {
        o.insert("OOZ_HARNESS_VERSION".into(), json!(req.harness.version));
    }
    let mut steps: Vec<String> = recipe
        .get("setup")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // The workdir exists before anything else, so files and setup steps can use it.
    if let Some(w) = recipe
        .get("workdir")
        .and_then(Value::as_str)
        .filter(|w| !w.is_empty())
    {
        steps.insert(0, format!("mkdir -p '{}'", w.replace('\'', "")));
    }
    if !req.harness.install.trim().is_empty() {
        steps.push(req.harness.install.clone());
    }
    let mut files: Vec<(String, Value)> = Vec::new();
    for src in [
        recipe.get("files").and_then(Value::as_object),
        Some(&req.files),
    ]
    .into_iter()
    .flatten()
    {
        for (k, v) in src {
            files.push((k.clone(), v.clone()));
        }
    }
    // Workdir, then files (setup may use them), then setup steps, then the harness install.
    if let Some(first) = steps
        .first()
        .filter(|s| s.starts_with("mkdir -p '"))
        .cloned()
    {
        let r = pool.exec(live, &first, &json!({}), None, 60).await?;
        log.push_str(&format!("$ {first}\n[exit {}]\n", r.exit));
        steps.remove(0);
    }
    for (path, v) in &files {
        let (bytes, mode) = file_bytes(app, v)?;
        pool.write(live, path, &bytes, mode.as_deref()).await?;
        log.push_str(&format!("$ write {path} ({} bytes)\n", bytes.len()));
    }
    for step in &steps {
        let r = pool.exec(live, step, &env, None, 1800).await?;
        log.push_str(&format!(
            "$ {step}\n{}{}[exit {}]\n",
            r.stdout, r.stderr, r.exit
        ));
        if r.exit != 0 {
            let tail: String = r
                .stderr
                .chars()
                .rev()
                .take(800)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "provider_error",
                format!("setup step failed ({}): {step}\n{tail}", r.exit),
            ));
        }
    }
    // The bridge binary for the machine's CPU. Without it a machine half-works (model calls go straight to the proxy,
    // the agent's commands, deliveries and the token swap after a wake do not), so a missing one is an error.
    let caps = pool.caps().await?;
    let arch = caps.get("arch").and_then(Value::as_str).unwrap_or("x86_64");
    let Some(dir) = &app.cfg.bridge_dir else {
        log.push_str("# ooz-bridge: none (OOZ_BRIDGE_DIR=none)\n");
        return Ok(log);
    };
    let bridge = dir.join(arch).join("ooz-bridge");
    let bytes = std::fs::read(&bridge).map_err(|_| {
        ApiError::new(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "not_configured",
            format!(
                "no ooz-bridge for this backend's machines ({arch}) at {}: `ooz up` downloads this version's for an \
                 installed ooz; from source, scripts/build-bridge.sh builds them, or point OOZ_BRIDGE_DIR at a folder \
                 with <arch>/ooz-bridge\n→ ooz help backends",
                bridge.display()
            ),
        )
    })?;
    pool.write(live, BRIDGE_PATH, &bytes, Some("755")).await?;
    let r = pool.exec(live, &format!("ln -sf {BRIDGE_PATH} /usr/local/bin/ooz-bridge 2>/dev/null || sudo ln -sf {BRIDGE_PATH} /usr/local/bin/ooz-bridge"), &json!({}), None, 60).await?;
    log.push_str(&format!(
        "$ install ooz-bridge ({arch}, {} bytes) [exit {}]\n",
        bytes.len(),
        r.exit
    ));
    Ok(log)
}

/// A file value: `{"blob": "blob:sha256:<hex>", "mode": "755"}` (what the CLI sends), or inline
/// `{"text": ...}` / `{"b64": ...}` / a plain string.
fn file_bytes(app: &App, v: &Value) -> ApiResult<(Vec<u8>, Option<String>)> {
    match v {
        Value::String(s) => Ok((s.as_bytes().to_vec(), None)),
        Value::Object(o) => {
            let mode = o.get("mode").and_then(Value::as_str).map(String::from);
            if let Some(b) = o.get("blob").and_then(Value::as_str) {
                let sha = b.strip_prefix("blob:sha256:").unwrap_or(b);
                let bytes = app
                    .store
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .blob_get(sha)
                    .map_err(|_| ApiError::invalid(format!("file refers to a missing blob {b}")))?;
                return Ok((bytes, mode));
            }
            if let Some(t) = o.get("text").and_then(Value::as_str) {
                return Ok((t.as_bytes().to_vec(), mode));
            }
            let b = o
                .get("b64")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::invalid("file needs blob, text or b64"))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b)
                .map_err(|e| ApiError::invalid(e.to_string()))?;
            Ok((bytes, mode))
        }
        _ => Err(ApiError::invalid("file must be text or an object")),
    }
}

pub fn move_label(app: &App, name: &str, node: Option<&str>, by: &str) -> ApiResult<Label> {
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(ApiError::invalid("bad label name"));
    }
    let l = Label {
        id: new_id(),
        by: by.to_string(),
        label: name.to_string(),
        node: node.map(String::from),
        data: Data::new(),
    };
    app.append(Record::Label(l.clone()))?;
    Ok(l)
}

// ---------- sessions ----------

#[derive(Deserialize, Default)]
pub struct Overrides {
    pub model: Option<ModelRoute>,
    pub harness: Option<Harness>,
}

#[derive(Deserialize, Default)]
pub struct ForkReq {
    #[serde(default)]
    pub n: Option<usize>,
    #[serde(default)]
    pub overrides: Option<Overrides>,
    /// Extra environment for the harness (`-e K=V`); `OOZ_*` names are reserved.
    #[serde(default)]
    pub env: Map<String, Value>,
    /// Instructions for this session (`--task`), given to the harness as `OOZ_TASK`.
    pub task: Option<String>,
    /// Files copied into the machine before the harness starts (`--file LOCAL:PATH`): path → file value.
    #[serde(default)]
    pub files: Map<String, Value>,
    pub stdin: Option<String>,
    pub limits: Option<Limits>,
    pub why: Option<String>,
    /// Agent label: moved to each new node when its session ends (only sensible with n = 1).
    pub advance: Option<String>,
    /// `ooz fork --label NAME`: each copy becomes an agent with a new label, NAME (n = 1) or NAME-1 … NAME-n.
    #[serde(default)]
    pub label: Option<String>,
    /// `--rm`, like `docker run --rm`: each session's machine is destroyed at its end without a freeze, so it ends
    /// as a node without a disk (its conversation, cost and exit code stay); such a session never sleeps.
    #[serde(default)]
    pub rm: bool,
}

/// The labels for n copies made agents: NAME alone, or NAME-1 … NAME-n (as `docker compose --scale` names
/// containers). Refused when one exists already.
pub(crate) fn copy_labels(
    app: &App,
    label: Option<&str>,
    n: usize,
) -> ApiResult<Vec<Option<String>>> {
    let Some(l) = label else {
        return Ok(vec![None; n]);
    };
    if l.is_empty() || l.contains(char::is_whitespace) || l.starts_with('#') {
        return Err(ApiError::invalid(format!("{l:?} is not a label name")));
    }
    let names: Vec<String> = if n == 1 {
        vec![l.to_string()]
    } else {
        (1..=n).map(|i| format!("{l}-{i}")).collect()
    };
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(taken) = names.iter().find(|x| st.label(x).is_some()) {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            format!("label {taken} exists; pick another --label"),
        ));
    }
    Ok(names.into_iter().map(Some).collect())
}

/// `OOZ_*` variables come from the daemon only; refuse them from anywhere else so their origin is always known.
pub fn check_reserved(env: &Map<String, Value>, from: &str) -> ApiResult<()> {
    if let Some(k) = env.keys().find(|k| k.starts_with("OOZ_")) {
        return Err(ApiError::invalid(format!(
            "{k} in {from}: OOZ_* variables are set by the daemon (use --task for OOZ_TASK)"
        )));
    }
    Ok(())
}

/// One reserved place for a session about to start, under `[limits] sessions`; given back when dropped (by then the
/// session is in `live`, or it did not start).
pub(crate) struct Slot(Arc<App>);

impl Drop for Slot {
    fn drop(&mut self) {
        let mut r = self.0.reserved.lock().unwrap_or_else(|e| e.into_inner());
        *r = r.saturating_sub(1);
    }
}

/// Places for `n` sessions, all or none: the live sessions, the ones being started and these `n` stay within
/// `[limits] sessions`, which stops a typo (`-n 500`) and an agent that forks itself again and again alike. Wakes of
/// sleeping agents do not ask, so an agent never misses its job; they count once they run.
pub(crate) fn reserve(app: &Arc<App>, n: usize) -> ApiResult<Vec<Slot>> {
    let mut reserved = app.reserved.lock().unwrap_or_else(|e| e.into_inner());
    let running = app.live.lock().unwrap_or_else(|e| e.into_inner()).len();
    let max = app.cfg.max_sessions;
    if running + *reserved + n > max {
        let starting = if *reserved > 0 {
            format!(" and {} starting", *reserved)
        } else {
            String::new()
        };
        return Err(ApiError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "limit",
            format!(
                "{n} more session(s) would pass [limits] sessions = {max} ({running} running{starting}): wait \
                 for some to end (`ooz ps`), or raise it in ooz.toml and restart the daemon \
                 (`ooz down && ooz up -d`)\n→ ooz help ooz.toml"
            ),
        ));
    }
    *reserved += n;
    Ok((0..n).map(|_| Slot(app.clone())).collect())
}

/// Start n sessions from a node. With overrides, first write one `fork` node with the swapped parts.
pub async fn fork(app: &Arc<App>, node_id: &str, req: ForkReq) -> ApiResult<Value> {
    let parent = get_node(app, node_id)?;
    let n = req.n.unwrap_or(1);
    if n == 0 {
        return Err(ApiError::invalid("n must be at least 1"));
    }
    // Before anything is written (a fork node, labels): the places for the sessions.
    let mut slots = reserve(app, n)?;
    check_reserved(&req.env, "-e")?;
    if let Some(h) = req.overrides.as_ref().and_then(|o| o.harness.as_ref()) {
        check_reserved(&h.env, "the harness env")?;
    }
    if req.rm && (req.advance.is_some() || req.label.is_some()) {
        return Err(ApiError::invalid(
            "--rm keeps no disk, so a label could not point at the node it ends as; drop --label (with --rm the \
             label you ran from stays where it is)",
        ));
    }
    // One running session per agent, like `git worktree add` refusing a branch checked out elsewhere: a second one
    // would start from the label's old node, take half its messages and move the label back when it ends. The claim
    // also covers a wake by an alarm or a message that is restoring the agent right now.
    let mut agent_claim = match req.advance.as_deref() {
        Some(label) => Some(claim_agent(app, label)?),
        None => None,
    };
    if holds_ram(&parent) {
        // Restoring a memory snapshot brings its processes back, so no other harness or model can start on it.
        if req.task.is_some() || req.stdin.is_some() {
            return Err(ApiError::invalid(
                "this node holds a sleeping agent's memory: a session from it wakes the harness where it stopped, \
                 which already has its task. A fresh harness starts from a node that holds only the disk \
                 (`ooz lineage` shows them)",
            ));
        }
        if req
            .overrides
            .as_ref()
            .is_some_and(|o| o.model.is_some() || o.harness.is_some())
        {
            return Err(ApiError::invalid(
                "this node holds a sleeping agent's memory: its processes come back as they were, with their harness \
                 and model. Another harness or model starts from a node that holds only the disk (`ooz lineage` \
                 shows them)",
            ));
        }
    }
    let labels = copy_labels(app, req.label.as_deref(), n)?;
    if labels[0].is_some() && req.advance.is_some() {
        return Err(ApiError::invalid(
            "give --label or a label to move, not both",
        ));
    }
    // The copies' new labels are claimed before they point anywhere, so no message wakes a copy that is starting.
    let mut label_claims = labels
        .iter()
        .map(|l| l.as_deref().map(|l| claim_agent(app, l)).transpose())
        .collect::<ApiResult<Vec<_>>>()?;
    // A sleeping node's alarm or a message waits while a person's run of it starts.
    let _node_hold = holds_ram(&parent)
        .then(|| hold_node(app, &parent.id))
        .flatten();
    app.check_proxy_up().await?;
    let mut base = parent.clone();
    let mut fork_node = None;
    if let Some(o) = &req.overrides
        && (o.model.is_some() || o.harness.is_some())
    {
        let mut changed = Vec::new();
        let mut f = parent.clone();
        f.id = new_id();
        f.parents = vec![parent.id.clone()];
        f.op = NodeOp::Fork;
        f.by = app.cfg.user.clone();
        f.why = req.why.clone();
        f.data = Data::new();
        if let Some(m) = &o.model {
            f.model = m.clone();
            changed.push("model");
        }
        if let Some(h) = &o.harness {
            f.harness = h.clone();
            changed.push("harness");
        }
        f.data.insert("changed".into(), json!(changed));
        app.append(Record::Node(Box::new(f.clone())))?;
        tracing::info!(
            "fork: node {} written (copy of {} with new {}; same snapshot, nothing ran)",
            f.id,
            parent.id,
            f.data
                .get("changed")
                .map(|v| v.to_string())
                .unwrap_or_default()
        );
        fork_node = Some(f.id.clone());
        base = f;
    }
    // The copies' labels point at their start node from the start, so messages reach them while they run.
    for l in labels.iter().flatten() {
        move_label(app, l, Some(&base.id), &app.cfg.user)?;
    }
    let mut sessions = Vec::new();
    let mut handles = Vec::new();
    for (i, label) in labels.into_iter().enumerate() {
        let app = app.clone();
        let base = base.clone();
        let claim = label_claims[i].take().or_else(|| agent_claim.take());
        let opts = SessionOpts {
            env: req.env.clone(),
            task: req.task.clone(),
            files: req.files.clone(),
            stdin: req.stdin.clone(),
            limits: req.limits.clone().unwrap_or_default(),
            advance: label.or_else(|| if n == 1 { req.advance.clone() } else { None }),
            why: req.why.clone(),
            by: app.cfg.user.clone(),
            trigger: holds_ram(&base).then(|| json!({"kind": "user"})),
            claim,
            rm: req.rm,
        };
        let slot = slots.pop();
        handles.push(tokio::spawn(async move {
            let res = start_session(&app, base, opts).await;
            drop(slot);
            res
        }));
    }
    // Every start is awaited: a copy that could not start (a provider's quota, say) leaves the others running, and
    // the answer names both, so no running copy goes unreported. A harness that did not start still has its session
    // (stop reason `error`).
    let mut errors = Vec::new();
    for h in handles {
        match h.await {
            Ok(Ok(s)) => sessions.push(s.sid),
            Ok(Err(e)) => errors.push(e),
            Err(e) => errors.push(ApiError::internal(e.to_string())),
        }
    }
    if sessions.is_empty() && !errors.is_empty() {
        return Err(errors.swap_remove(0));
    }
    let mut out = json!({"fork_node": fork_node, "sessions": sessions});
    if !errors.is_empty() {
        tracing::warn!(
            "fork of {}: {} of {n} sessions did not start: {}",
            parent.id,
            errors.len(),
            errors[0].message
        );
        out["errors"] = json!(errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }
    Ok(out)
}

/// A fork from inside a running machine (`ooz-bridge fork`): freeze it with its memory while it goes
/// on, write a node for that moment, and start n copies from it, each a session with its own token. Answers first and
/// freezes a second later, because the freeze cuts the machine's connections, the call that asked for it too
/// (DECISIONS.md, "RAM freeze on E2B works").
pub async fn fork_live(
    app: &Arc<App>,
    sid: &str,
    n: usize,
    label: Option<String>,
) -> ApiResult<Value> {
    if n == 0 {
        return Err(ApiError::invalid("n must be at least 1"));
    }
    let backend = {
        let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live.get(sid).ok_or_else(ApiError::unauthorized)?;
        if l.status != "running" || l.stop_requested || l.proc.is_none() {
            return Err(ApiError::new(
                axum::http::StatusCode::CONFLICT,
                "conflict",
                format!("this session is {}, not running", l.status),
            ));
        }
        l.backend.clone()
    };
    let pool = app.pool(&backend)?;
    if pool.caps().await?["ram_snapshot"] != true {
        return Err(ApiError::new(
            axum::http::StatusCode::NOT_IMPLEMENTED,
            "unsupported",
            format!(
                "this machine runs on {backend}, which keeps only the disk: it cannot be copied with its memory"
            ),
        ));
    }
    let labels = copy_labels(app, label.as_deref(), n)?;
    app.check_proxy_up().await?;
    // The agent hears at once when its copies would pass [limits] sessions.
    let slots = reserve(app, n)?;
    let id = new_id();
    app.forks.lock().unwrap_or_else(|e| e.into_inner()).insert(
        id.clone(),
        json!({"session": sid, "status": "freezing", "n": n, "labels": labels}),
    );
    let (app2, sid2, id2) = (app.clone(), sid.to_string(), id.clone());
    let labels2 = labels.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let res = copy_live(&app2, &pool, &sid2, labels2, slots).await;
        let sl = short_id(&sid2);
        let state = match res {
            Ok((node, copies, errors)) => {
                tracing::info!(
                    "session {sl}: forked into {} copies from node {node} while it runs on{}",
                    copies.len(),
                    if errors.is_empty() {
                        String::new()
                    } else {
                        format!("; {} did not start: {}", errors.len(), errors[0])
                    }
                );
                let mut state =
                    json!({"session": sid2, "status": "done", "node": node, "copies": copies});
                if !errors.is_empty() {
                    state["errors"] = json!(errors);
                }
                state
            }
            Err(e) => {
                tracing::warn!("session {sl}: fork failed: {}", e.message);
                json!({"session": sid2, "status": "failed", "error": e.message})
            }
        };
        app2.forks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id2, state);
    });
    Ok(json!({"fork": id, "n": n, "labels": labels}))
}

/// Answers the node, the copies that run and why the others did not start.
async fn copy_live(
    app: &Arc<App>,
    pool: &Pool,
    sid: &str,
    labels: Vec<Option<String>>,
    mut slots: Vec<Slot>,
) -> ApiResult<(String, Vec<Value>, Vec<String>)> {
    let (sandbox, from_id, heads, relay, reports_exit, limits, proc) = {
        let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live
            .get(sid)
            .ok_or_else(|| ApiError::invalid("the session ended"))?;
        (
            l.sandbox.clone(),
            l.node.clone(),
            l.conv.heads.clone(),
            l.relay,
            l.reports_exit,
            l.limits.clone(),
            l.proc.clone(),
        )
    };
    let from = get_node(app, &from_id)?;
    let world = from
        .world
        .clone()
        .ok_or_else(|| ApiError::invalid("node has no world"))?;
    let (snapshot, holds) = pool.freeze_opts(&sandbox, &["disk", "ram"], true).await?;
    if !holds.iter().any(|h| h == "ram") {
        return Err(ApiError::invalid(
            "the backend kept only the disk, so there is no process to copy",
        ));
    }
    // The snapshot holds the original's session file, and so its token: anyone who restores the node (its copies
    // until each gets its own token, `cat`, `judge`, `diff`) would act as the original. The original moves to a new
    // token now, so the one in the snapshot is dead.
    let token_id = rotate_token(app, pool, sid, &sandbox).await?;
    let n = labels.len();
    let node = Node {
        id: new_id(),
        parents: vec![from.id.clone()],
        op: NodeOp::Play,
        by: format!("session:{sid}"),
        why: Some(format!("ooz-bridge fork: {n} copies while it runs on")),
        model: from.model.clone(),
        harness: from.harness.clone(),
        history: heads,
        world: Some(WorldRef {
            backend: world.backend.clone(),
            snapshot,
            holds,
            recipe: world.recipe.clone(),
        }),
        // `token_id`: the original's token from here on, for a daemon that restarts while it runs.
        data: obj(json!({
            "proc": proc, "relay": relay, "reports_exit": reports_exit, "live_fork": true, "token_id": token_id,
        })),
    };
    // The copies' labels are claimed before they point at the node, so no message wakes a copy that is starting.
    let mut claims = labels
        .iter()
        .map(|l| l.as_deref().map(|l| claim_agent(app, l)).transpose())
        .collect::<ApiResult<Vec<_>>>()?;
    app.append(Record::Node(Box::new(node.clone())))?;
    for l in labels.iter().flatten() {
        move_label(app, l, Some(&node.id), &format!("session:{sid}"))?;
    }
    let mut handles = Vec::new();
    for (i, label) in labels.into_iter().enumerate() {
        let (app, node) = (app.clone(), node.clone());
        let claim = claims[i].take();
        let opts = SessionOpts {
            env: Map::new(),
            task: None,
            files: Map::new(),
            stdin: None,
            limits: limits.clone(),
            advance: label.clone(),
            why: Some(format!("copy {} of {n} of session {sid}", i + 1)),
            by: format!("session:{sid}"),
            trigger: Some(json!({"kind": "fork", "parent": sid, "index": i + 1, "of": n})),
            claim,
            rm: false,
        };
        let slot = slots.pop();
        handles.push(tokio::spawn(async move {
            let res = start_session(&app, node, opts)
                .await
                .and_then(Started::running)
                .map(|s| json!({"session": s, "label": label}));
            drop(slot);
            res
        }));
    }
    // Every start is awaited, so the copies that run are reported even when another one failed.
    let mut copies = Vec::new();
    let mut errors = Vec::new();
    for h in handles {
        match h.await {
            Ok(Ok(c)) => copies.push(c),
            Ok(Err(e)) => errors.push(e.message),
            Err(e) => errors.push(e.to_string()),
        }
    }
    if copies.is_empty() && !errors.is_empty() {
        return Err(ApiError::internal(errors.swap_remove(0)));
    }
    Ok((node.id, copies, errors))
}

const SESSION_FILE: &str = "/run/ooz/session.json";
/// The harness's process ID in the machine, for a daemon that restarts while it runs: every `spawn` (the relay, each
/// `ooz-bridge deliver`) leaves an output file, so the newest one is not always the harness. A second line,
/// [`REPORTS_EXIT`], when the harness's command reports its end: that daemon then asks as seldom as this one.
const HARNESS_FILE: &str = "/run/ooz/harness";
const REPORTS_EXIT: &str = "reports-exit";

async fn note_harness(pool: &Pool, sandbox: &str, sid: &str, proc: &str, reports_exit: bool) {
    let note = if reports_exit {
        format!("{proc}\n{REPORTS_EXIT}\n")
    } else {
        proc.to_string()
    };
    if let Err(e) = pool
        .write(sandbox, HARNESS_FILE, note.as_bytes(), Some("644"))
        .await
    {
        tracing::warn!(
            "session {}: cannot note the harness process in the machine: {e}",
            short_id(sid)
        );
    }
}

/// Give a running session a new token: the session file in its machine names it (the relay, `ooz-bridge` and the
/// MCP endpoint read the file at every call), and the old one is retired. Answers the new token's fingerprint.
async fn rotate_token(app: &App, pool: &Pool, sid: &str, sandbox: &str) -> ApiResult<String> {
    let mut file: Value = serde_json::from_slice(&pool.read(sandbox, SESSION_FILE).await?)
        .map_err(|e| ApiError::internal(format!("the machine's session file: {e}")))?;
    let new = new_secret("ooz_s_");
    file["session_token"] = json!(new);
    // Valid before the file names it, so no call of the original falls between the two.
    app.tokens
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(new.clone(), sid.to_string());
    let written = pool
        .write(
            sandbox,
            SESSION_FILE,
            serde_json::to_string_pretty(&file)?.as_bytes(),
            Some("644"),
        )
        .await;
    let old = match written {
        Ok(()) => app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(sid)
            .map(|l| (std::mem::replace(&mut l.token, new.clone()), l.relay)),
        Err(e) => {
            app.tokens
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&new);
            return Err(e.into());
        }
    };
    let Some((old, relay)) = old else {
        app.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&new);
        return Err(ApiError::invalid("the session ended"));
    };
    app.retire_token(old, sid);
    tracing::info!(
        "session {}: new session token {} (the old one stays in the fork's snapshot, revoked){}",
        short_id(sid),
        fingerprint(&new),
        if relay {
            ""
        } else {
            "; no relay in this machine, so the harness's model calls carry the old token and fail"
        }
    );
    Ok(fingerprint(&new))
}

/// Stop the agent's processes in a machine restored only to be looked at (`judge`, `diff`, `cat`), or for a fresh
/// harness (`launch`). A node that holds memory brings them back where they were (on Freestyle, Morph and Blaxel every
/// snapshot does, also one that answered holds `["disk"]`): a bot would poll its chat again, a harness call the model.
/// They are the processes with a session token in their environment (the harness and what
/// it started) and `ooz-bridge` (relay, deliver); never PID 1 or this command. From `/` with relative paths: a world
/// that maps the machine's root has no `proc` there. The pattern `ooz-[b]ridge` does not match this command's own line.
const STILL_SH: &str = concat!(
    r#"for d in ./proc/[0-9]*; do p=${d#./proc/}; case "$p" in 1|"$$"|"$PPID") continue;; esac; "#,
    r#"if tr '\0' '\n' < "$d/environ" 2>/dev/null | grep -q '^OOZ_SESSION_TOKEN=' "#,
    r#"|| tr '\0' ' ' < "$d/cmdline" 2>/dev/null | grep -q 'ooz-[b]ridge'; "#,
    r#"then kill -9 "$p" 2>/dev/null; fi; done; true"#
);

pub(crate) async fn still(pool: &Pool, live: &str) {
    if let Err(e) = pool.exec(live, STILL_SH, &json!({}), Some("/"), 30).await {
        tracing::warn!(
            "machine {}: cannot stop the agent's processes: {e}",
            crate::plugin::short(live)
        );
    }
}

/// A node that holds a machine's memory (a sleeping agent): a session from it resumes the processes.
pub(crate) fn holds_ram(node: &Node) -> bool {
    node.world
        .as_ref()
        .is_some_and(|w| w.holds.iter().any(|h| h == "ram"))
}

/// What a session being started holds until it is in `live`: its agent's label (one running session per agent) and,
/// for a wake, the sleeping node. Taken before the machine is restored, which takes seconds; released when dropped,
/// also when the start fails or is cut off. Locks: `live`, then `waking`, then `starting`.
pub struct Claim {
    app: Arc<App>,
    label: Option<String>,
    node: Option<String>,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(n) = &self.node {
            self.app
                .waking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(n);
        }
        if let Some(l) = &self.label {
            self.app
                .starting
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(l);
        }
    }
}

/// Claim an agent for a session about to start: refused (conflict) while one of its sessions runs or starts.
pub(crate) fn claim_agent(app: &Arc<App>, label: &str) -> ApiResult<Claim> {
    let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((sid, l)) = live.iter().find(|(_, l)| l.agent.as_deref() == Some(label)) {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            format!(
                "agent {label} already runs as session {sid} ({}); `ooz stop {sid}` or `ooz sleep {sid}` first, \
                 `ooz wait {sid}` to wait for it, or `ooz fork {label} --label NAME` for a copy\n→ ooz help harnesses",
                l.status
            ),
        ));
    }
    if !app
        .starting
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(label.to_string())
    {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            format!(
                "agent {label} is starting (woken by a message or an alarm, or another run); `ooz ps` shows its \
                 session in a moment\n→ ooz help harnesses"
            ),
        ));
    }
    Ok(Claim {
        app: app.clone(),
        label: Some(label.to_string()),
        node: None,
    })
}

/// Claim a sleeping node, and its agent if it has one, for one wake (an alarm, a message): `None` while a session from
/// the node or of the agent is live or starting, so a wake never makes a second copy of an agent.
pub(crate) fn claim_wake(app: &Arc<App>, node: &str, label: Option<&str>) -> Option<Claim> {
    let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
    if live
        .values()
        .any(|l| l.node == node || (label.is_some() && l.agent.as_deref() == label))
    {
        return None;
    }
    let mut waking = app.waking.lock().unwrap_or_else(|e| e.into_inner());
    let mut starting = app.starting.lock().unwrap_or_else(|e| e.into_inner());
    if waking.contains(node) || label.is_some_and(|l| starting.contains(l)) {
        return None;
    }
    waking.insert(node.to_string());
    if let Some(l) = label {
        starting.insert(l.to_string());
    }
    Some(Claim {
        app: app.clone(),
        label: label.map(String::from),
        node: Some(node.to_string()),
    })
}

/// Hold a sleeping node while a person's run or fork of it starts, so its alarm or a message does not wake it at the
/// same time. Not a refusal: copies of a sleeping node may run beside its agent; `None` when a wake holds it already.
fn hold_node(app: &Arc<App>, node: &str) -> Option<Claim> {
    app.waking
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(node.to_string())
        .then(|| Claim {
            app: app.clone(),
            label: None,
            node: Some(node.to_string()),
        })
}

pub struct SessionOpts {
    pub env: Map<String, Value>,
    pub task: Option<String>,
    pub files: Map<String, Value>,
    pub stdin: Option<String>,
    pub limits: Limits,
    pub advance: Option<String>,
    pub why: Option<String>,
    pub by: String,
    /// Why a sleeping agent wakes: `{"kind": "user"}` (ooz run), `{"kind": "alarm", …}`.
    pub trigger: Option<Value>,
    /// The agent's claim, taken by the caller before anything else; else `start_session` takes it for `advance`.
    pub claim: Option<Claim>,
    /// `--rm`: no freeze at the end; the session ends as a node without a disk.
    pub rm: bool,
}

/// The last `disk` note on a node: its snapshot was removed (`ooz rm`, `ooz prune`) or found gone at the backend.
fn disk_note<'a>(st: &'a ooz_store::Store, node: &str) -> Option<&'a Note> {
    st.notes_of(node)
        .into_iter()
        .rev()
        .find(|n| n.kind == "disk")
}

/// A node's disk, or why it has none, as `(state, why)`: `none` (it ran with `--rm`, so its machine was destroyed
/// without a freeze), `removed` (`ooz rm` or `ooz prune` deleted its snapshot), `gone` (the backend no longer had it
/// when something restored it). Everything that restores a node (a session, judge, diff, cat) asks here first.
pub(crate) fn disk_of(
    st: &ooz_store::Store,
    node: &Node,
) -> Result<WorldRef, (&'static str, String)> {
    let Some(w) = &node.world else {
        return Err(if node.data.get("rm") == Some(&json!(true)) {
            (
                "none",
                "it ran with --rm, so its machine was destroyed without a freeze".into(),
            )
        } else {
            ("none", "it has none".into())
        });
    };
    if let Some(n) = disk_note(st, &node.id) {
        let how = n.data.get("how").and_then(Value::as_str).unwrap_or("?");
        let at = crate::graph::rfc3339_of(&n.id).unwrap_or_default();
        return Err(
            if n.data.get("state").and_then(Value::as_str) == Some("gone") {
                (
                    "gone",
                    format!(
                        "it is gone at the backend {} (found by {how}, {at}): deleted outside ooz",
                        w.backend
                    ),
                )
            } else {
                ("removed", format!("removed by {how}, {at}"))
            },
        );
    }
    Ok(w.clone())
}

/// What `ooz ls` and `ooz show` print about a node's disk: null when it has one, else `{state, why}`.
pub(crate) fn disk_view(st: &ooz_store::Store, node: &Node) -> Value {
    match disk_of(st, node) {
        Ok(_) => Value::Null,
        Err((state, why)) => json!({"state": state, "why": why}),
    }
}

fn no_disk(node: &str, why: &str) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::CONFLICT,
        "conflict",
        format!("node {node} has no disk: {why}"),
    )
}

/// `disk_of` as the API's answer: conflict (exit 7) with the reason.
pub(crate) fn need_disk(app: &App, node: &Node) -> ApiResult<WorldRef> {
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    disk_of(&st, node).map_err(|(_, why)| no_disk(&node.id, &why))
}

/// Whether a world's recipe says `internet = false`: every machine restored from it (a session's, a judge's, a
/// `cat`'s, a `diff`'s, a woken agent's) reaches only the daemon and the proxy.
pub(crate) fn without_internet(recipe: &Value) -> bool {
    recipe.get("internet").and_then(Value::as_bool) == Some(false)
}

/// Restore copies of a node's disk; every machine of a session, a judge, a `cat` and a `diff` starts here. A world
/// without internet (`without_internet`) gets its copies without it, or none where the backend cannot. A snapshot
/// the backend no longer has (-32001: deleted in its console, a plan's limit, its retention) is noted on every node
/// that uses it, so `ooz ls` and `ooz show` say so from then on and the error says what happened.
pub(crate) async fn restore_node(
    app: &App,
    pool: &Pool,
    node: &Node,
    world: &WorldRef,
    n: usize,
    meta: &Value,
    how: &str,
) -> ApiResult<Vec<String>> {
    let internet = !without_internet(&world.recipe);
    let reach = if internet {
        app.reach(&world.backend).await?
    } else {
        Some(app.no_internet(&world.backend).await?)
    };
    match pool
        .restore(&world.snapshot, n, meta, reach.as_deref(), internet)
        .await
    {
        Ok(lives) => Ok(lives),
        Err(crate::plugin::PluginError::Rpc { code, message })
            if code == crate::plugin::NOT_FOUND =>
        {
            let marked = mark_disk(app, world, "gone", how, "daemon", None, false);
            tracing::warn!(
                "snapshot {} of node {} is gone at the backend {} ({message}); noted on {} node(s)",
                world.snapshot,
                node.id,
                world.backend,
                marked.len()
            );
            Err(no_disk(
                &node.id,
                &format!(
                    "it is gone at the backend {} ({message}): deleted outside ooz. ooz noted it on the node \
                     (`ooz show {}`)",
                    world.backend, node.id
                ),
            ))
        }
        Err(e) => Err(e.into()),
    }
}

/// Write a `disk` note (`state`: removed or gone) on the nodes that use this snapshot and still have their disk, or
/// only on `only`. Returns the nodes noted.
fn mark_disk(
    app: &App,
    world: &WorldRef,
    state: &str,
    how: &str,
    by: &str,
    only: Option<&str>,
    deleted: bool,
) -> Vec<String> {
    let ids: Vec<String> = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        st.scan(Some(ooz_types::Kind::Node), None)
            .filter_map(|r| match r {
                Record::Node(n) => Some(n.as_ref()),
                _ => None,
            })
            .filter(|n| only.is_none_or(|o| o == n.id))
            .filter(|n| {
                n.world
                    .as_ref()
                    .is_some_and(|w| w.backend == world.backend && w.snapshot == world.snapshot)
                    && disk_note(&st, &n.id).is_none()
            })
            .map(|n| n.id.clone())
            .collect()
    };
    for id in &ids {
        let note = Note {
            id: new_id(),
            by: by.into(),
            node: Some(id.clone()),
            kind: "disk".into(),
            data: obj(json!({"state": state, "how": how, "backend": world.backend,
                             "snapshot": world.snapshot, "deleted": deleted})),
        };
        if let Err(e) = app.append(Record::Note(note)) {
            tracing::error!("cannot note the disk of node {id}: {}", e.message);
        }
    }
    ids
}

/// The other nodes that use a node's snapshot and still have their disk (a fork node shares its parent's).
fn sharing(st: &ooz_store::Store, node: &Node, world: &WorldRef) -> Vec<String> {
    st.scan(Some(ooz_types::Kind::Node), None)
        .filter_map(|r| match r {
            Record::Node(n) => Some(n.as_ref()),
            _ => None,
        })
        .filter(|n| {
            n.id != node.id
                && disk_of(st, n)
                    .is_ok_and(|w| w.backend == world.backend && w.snapshot == world.snapshot)
        })
        .map(|n| n.id.clone())
        .collect()
}

/// `ooz rm NODE`, like `docker rmi`: delete a node's snapshot at the backend; its record stays, marked "disk removed".
/// A snapshot other nodes still use (a fork node shares its parent's) stays at the backend until the last of them is
/// removed. A node a label points at (a branch, an agent) needs `force`.
pub async fn rm_disk(app: &Arc<App>, id: &str, force: bool) -> ApiResult<Value> {
    let node = get_node(app, id)?;
    let world = need_disk(app, &node)?;
    let (labels, shared) = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        let labels: Vec<String> = st
            .labels()
            .into_iter()
            .filter(|(_, n)| *n == Some(node.id.as_str()))
            .map(|(l, _)| l.to_string())
            .collect();
        (labels, sharing(&st, &node, &world))
    };
    if !labels.is_empty() && !force {
        return Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            format!(
                "label {} points at node {}: without its disk that branch or agent cannot go on; `ooz rm -f {}` \
                 removes it anyway",
                labels.join(", "),
                node.id,
                node.id
            ),
        ));
    }
    let deleted = if shared.is_empty() {
        delete_snapshot(app, &world).await?;
        true
    } else {
        false
    };
    mark_disk(
        app,
        &world,
        "removed",
        "ooz rm",
        &app.cfg.user,
        Some(&node.id),
        deleted,
    );
    tracing::info!(
        "rm: node {}: disk removed{}",
        node.id,
        if deleted {
            format!(", snapshot {} deleted at {}", world.snapshot, world.backend)
        } else {
            format!(
                "; snapshot {} stays, used by {}",
                world.snapshot,
                shared.join(", ")
            )
        }
    );
    Ok(
        json!({"node": node.id, "backend": world.backend, "snapshot": world.snapshot, "deleted": deleted,
              "kept_for": shared}),
    )
}

/// Delete a snapshot at its backend; one the backend no longer has counts as deleted.
async fn delete_snapshot(app: &App, world: &WorldRef) -> ApiResult<()> {
    let pool = app.pool(&world.backend)?;
    match pool.delete_snapshot(&world.snapshot).await {
        Ok(()) => Ok(()),
        Err(crate::plugin::PluginError::Rpc { code, .. }) if code == crate::plugin::NOT_FOUND => {
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
pub struct PruneReq {
    /// Only nodes older than this many seconds.
    pub until_s: Option<u64>,
    /// Only list what would go.
    #[serde(default)]
    pub dry_run: bool,
}

/// `ooz prune`, like `docker image prune`: delete the disks of the nodes nobody needs: not a tip, no label, not the
/// best of its siblings by a judge, no live session from it, older than `until_s`. A snapshot is deleted only when
/// every node that uses it goes; a node sharing one with a node that stays is left alone.
pub async fn prune(app: &Arc<App>, req: PruneReq) -> ApiResult<Value> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let live_from: std::collections::HashSet<String> = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .map(|l| l.node.clone())
        .collect();
    // Groups of nodes by the snapshot they use: deletable when every node in it is a candidate.
    type Group = Vec<(String, u64)>;
    let (groups, kept_shared): (
        std::collections::BTreeMap<(String, String), Group>,
        Vec<Value>,
    ) = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        let labelled: std::collections::HashSet<&str> =
            st.labels().into_iter().filter_map(|(_, n)| n).collect();
        let nodes: Vec<&Node> = st
            .scan(Some(ooz_types::Kind::Node), None)
            .filter_map(|r| match r {
                Record::Node(n) => Some(n.as_ref()),
                _ => None,
            })
            .collect();
        // The latest score of each (node, judge).
        let score = |id: &str| -> Vec<(String, f64)> {
            let mut seen = std::collections::HashSet::new();
            st.notes_of(id)
                .into_iter()
                .rev()
                .filter(|n| n.kind == "verdict")
                .filter_map(|n| {
                    let j = n.data.get("judge")?.get("name")?.as_str()?.to_string();
                    let s = n.data.get("score")?.as_f64()?;
                    seen.insert(j.clone()).then_some((j, s))
                })
                .collect()
        };
        let best = |n: &Node| -> bool {
            let mine = score(&n.id);
            let Some(parent) = n.parents.first() else {
                return false;
            };
            let sibs: Vec<Vec<(String, f64)>> =
                st.children(parent).iter().map(|c| score(&c.id)).collect();
            mine.iter().any(|(j, s)| {
                sibs.iter()
                    .flatten()
                    .filter(|(jj, _)| jj == j)
                    .all(|(_, ss)| s >= ss)
            })
        };
        // (node, age in seconds, whether it may go) per (backend, snapshot).
        type Members = Vec<(String, u64, bool)>;
        let mut all: std::collections::BTreeMap<(String, String), Members> =
            std::collections::BTreeMap::new();
        for n in &nodes {
            let Ok(w) = disk_of(&st, n) else { continue };
            let age_s = ooz_types::id_millis(&n.id)
                .map(|ms| ((now_ms - ms as i64).max(0) / 1000) as u64)
                .unwrap_or(0);
            let candidate = !st.children(&n.id).is_empty()
                && !labelled.contains(n.id.as_str())
                && !live_from.contains(&n.id)
                && req.until_s.is_none_or(|u| age_s > u)
                && !best(n);
            all.entry((w.backend.clone(), w.snapshot.clone()))
                .or_default()
                .push((n.id.clone(), age_s, candidate));
        }
        let mut groups = std::collections::BTreeMap::new();
        let mut kept_shared = Vec::new();
        for (k, members) in all {
            if members.iter().all(|m| m.2) {
                groups.insert(k, members.into_iter().map(|m| (m.0, m.1)).collect());
            } else {
                let stays: Vec<&String> = members.iter().filter(|m| !m.2).map(|m| &m.0).collect();
                for m in members.iter().filter(|m| m.2) {
                    kept_shared.push(json!({"node": m.0, "shares_with": stays}));
                }
            }
        }
        (groups, kept_shared)
    };
    let row = |(backend, snapshot): &(String, String), id: &str, age_s: u64| json!({"node": id, "backend": backend, "snapshot": snapshot, "age_s": age_s});
    let mut nodes = Vec::new();
    let mut failed = Vec::new();
    for (key, members) in &groups {
        if !req.dry_run {
            let world = WorldRef {
                backend: key.0.clone(),
                snapshot: key.1.clone(),
                holds: Vec::new(),
                recipe: Value::Null,
            };
            if let Err(e) = delete_snapshot(app, &world).await {
                failed.push(
                    json!({"backend": key.0, "snapshot": key.1, "error": e.message,
                                   "nodes": members.iter().map(|m| &m.0).collect::<Vec<_>>()}),
                );
                continue;
            }
            mark_disk(
                app,
                &world,
                "removed",
                "ooz prune",
                &app.cfg.user,
                None,
                true,
            );
        }
        for (id, age) in members {
            nodes.push(row(key, id, *age));
        }
    }
    if !req.dry_run {
        tracing::info!(
            "prune: {} snapshot(s) deleted, {} node(s) without a disk now, {} failed",
            groups.len() - failed.len(),
            nodes.len(),
            failed.len()
        );
    }
    Ok(
        json!({"dry_run": req.dry_run, "nodes": nodes, "snapshots": groups.len() - failed.len(),
              "kept_shared": kept_shared, "failed": failed}),
    )
}

pub(crate) fn get_node(app: &App, id: &str) -> ApiResult<Node> {
    app.store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .node(id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("node {id} not found")))
}

/// A session that was started: its ID, and the error when its harness did not start (the session then ended at once
/// with stop reason `error`, as `ooz wait` shows).
pub struct Started {
    pub sid: String,
    pub error: Option<String>,
}

impl Started {
    /// For a start nobody watches (a wake by a message or an alarm): a harness that did not start is a failed try.
    pub fn running(self) -> ApiResult<String> {
        match self.error {
            None => Ok(self.sid),
            Some(e) => Err(ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "failed",
                format!(
                    "session {}: the harness did not start: {e}",
                    short_id(&self.sid)
                ),
            )),
        }
    }
}

pub(crate) async fn start_session(
    app: &Arc<App>,
    node: Node,
    opts: SessionOpts,
) -> ApiResult<Started> {
    let mut opts = opts;
    // Held until this function returns: by then the session is in `live` (or did not start).
    let _claim = match (opts.claim.take(), &opts.advance) {
        (Some(c), _) => Some(c),
        (None, Some(label)) => Some(claim_agent(app, label)?),
        (None, None) => None,
    };
    let world = need_disk(app, &node)?;
    app.check_reachable(&world.backend).await?;
    let pool = app.pool(&world.backend)?;
    let sid = new_id();
    let sl = short_id(&sid);
    tracing::info!(
        "session {sl}: restoring a machine from node {} (snapshot {})",
        node.id,
        world.snapshot
    );
    let meta =
        json!({"purpose": "session", "name": format!("s-{sl}"), "session": sid, "node": node.id});
    let lives = restore_node(app, &pool, &node, &world, 1, &meta, "a session").await?;
    let sandbox = lives
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::internal("restore returned no machine"))?;
    let token = new_secret("ooz_s_");
    let start = Session::Start {
        id: sid.clone(),
        by: opts.by.clone(),
        from: node.id.clone(),
        sandbox: sandbox.clone(),
        data: obj(json!({
            "backend": world.backend,
            "token_id": fingerprint(&token),
            "limits": opts.limits,
            "advance": opts.advance,
            "rm": opts.rm,
            "env": opts.env.keys().collect::<Vec<_>>(),
            "files": opts.files.keys().collect::<Vec<_>>(),
            "why": opts.why,
            // What this session was asked to do, for agents reading the graph (`ooz-bridge children`).
            "task": opts.task.as_deref().map(|t| {
                let t = t.trim();
                if t.chars().count() > 500 {
                    format!("{} …", t.chars().take(500).collect::<String>())
                } else {
                    t.to_string()
                }
            }),
            "resume": holds_ram(&node),
            "trigger": opts.trigger,
        })),
    };
    if let Err(e) = app.append(Record::Session(start)) {
        let _ = pool.destroy(&sandbox).await;
        return Err(e);
    }
    // The agent is awake: its alarm is spent (or no longer needed, when something else woke it first).
    if let Some(a) = app
        .alarms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&node.id)
        && opts.trigger.as_ref().is_none_or(|t| t["kind"] != "alarm")
    {
        tracing::info!(
            "session {sl}: woken before its alarm ({}, due {})",
            a.why,
            crate::alarm::rfc3339(a.at)
        );
    }
    let conv = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        ConvIndex::from_heads(&st, &node.history)
    };
    app.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
        sid.clone(),
        Live {
            node: node.id.clone(),
            backend: world.backend.clone(),
            sandbox: sandbox.clone(),
            token: token.clone(),
            model: node.model.clone(),
            limits: opts.limits.clone(),
            started: Instant::now(),
            conv,
            spent_usd: 0.0,
            calls: 0,
            status: "starting".into(),
            stop_requested: false,
            sleep_requested: false,
            relay: false,
            inflight: 0,
            last_activity: Instant::now(),
            wake_at: None,
            delivering: 0,
            proc: None,
            reports_exit: false,
            exit_reported: None,
            nudge: Arc::new(tokio::sync::Notify::new()),
            reads: Vec::new(),
            reading: false,
            agent: opts.advance.clone(),
            posts: Vec::new(),
            rm: opts.rm,
            no_internet: without_internet(&world.recipe),
            pending: None,
        },
    );
    app.tokens
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(token.clone(), sid.clone());
    tracing::info!(
        "session {sl}: started (id {sid}); session token {} issued, budget ${}, timeout {}s",
        fingerprint(&token),
        opts.limits.budget,
        opts.limits.timeout_s
    );

    let started = if holds_ram(&node) {
        resume(app, &pool, &node, &world, &sandbox, &sid, &token, &opts).await
    } else {
        launch(app, &pool, &node, &world, &sandbox, &sid, &token, &opts).await
    };
    let error = match started {
        Ok(proc) => {
            tracing::info!(
                "session {sl}: harness running in machine {}; its model calls go through the proxy",
                crate::plugin::short(&sandbox)
            );
            set_status(app, &sid, "running");
            let app2 = app.clone();
            let sid2 = sid.clone();
            tokio::spawn(async move { monitor(app2, pool, node, sid2, proc, opts.advance).await });
            None
        }
        Err(e) => {
            let msg = e.message.clone();
            tracing::warn!("session {sl}: harness did not start: {msg}");
            finish(
                app,
                &pool,
                &node,
                &sid,
                None,
                None,
                StopReason::Error,
                Some(msg.clone()),
                None,
            )
            .await;
            Some(msg)
        }
    };
    Ok(Started { sid, error })
}

/// Wake a sleeping agent: its machine was restored from a node that holds memory, so the harness and the relay run
/// again where they stopped. Nothing is started: the session file gets the new session's token (the relay sends it
/// from the next call on) and the daemon watches the same harness process. Files of `--file` are copied in.
#[allow(clippy::too_many_arguments)]
async fn resume(
    app: &Arc<App>,
    pool: &Pool,
    node: &Node,
    world: &WorldRef,
    sandbox: &str,
    sid: &str,
    token: &str,
    opts: &SessionOpts,
) -> ApiResult<String> {
    let proc = node
        .data
        .get("proc")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::invalid("this node holds memory but names no harness process"))?
        .to_string();
    let relay = node
        .data
        .get("relay")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // The command that runs is the one the harness was started with: it reports its end when that one did.
    let reports_exit = node
        .data
        .get("reports_exit")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (daemon_url, proxy_url) = app.machine_urls(&world.backend).await?;
    // `trigger` tells a waiting `ooz-bridge sleep` why it woke.
    let session_json = json!({
        "daemon_url": daemon_url, "proxy_url": proxy_url, "session_token": token, "session_id": sid,
        "node_id": node.id, "agent": opts.advance, "trigger": opts.trigger,
    });
    pool.write(
        sandbox,
        SESSION_FILE,
        serde_json::to_string_pretty(&session_json)?.as_bytes(),
        Some("644"),
    )
    .await?;
    for (path, v) in &opts.files {
        let (bytes, mode) = file_bytes(app, v)?;
        pool.write(sandbox, path, &bytes, mode.as_deref()).await?;
    }
    note_harness(pool, sandbox, sid, &proc, reports_exit).await;
    if let Some(l) = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(sid)
    {
        l.relay = relay;
        l.reports_exit = reports_exit;
    }
    tracing::info!(
        "session {}: woke node {}: the harness (proc {proc}) continues where it slept{}",
        short_id(sid),
        node.id,
        if relay {
            "; the relay sends the new token"
        } else {
            "; no relay in this machine, so its model calls carry the old token and fail"
        }
    );
    Ok(proc)
}

/// The model relay in every machine (`ooz-bridge relay`): the harness's model address.
const RELAY_URL: &str = "http://127.0.0.1:7779/v1";

/// Start the relay and wait until it listens. A machine whose bridge has no relay (a node made before it, or no
/// bridge at all) runs without one: the harness then talks to the proxy directly, as before.
/// A machine keeps the `ooz-bridge` it was created with; a session started from an older node gets this daemon's, so
/// the relay and the commands inside match the daemon (the relay learned `/mcp` in 0.5.0). One hash check, and the
/// upload only when it differs.
async fn refresh_bridge(app: &App, pool: &Pool, sandbox: &str, sid: &str) {
    use sha2::{Digest, Sha256};
    let Ok(caps) = pool.caps().await else { return };
    let arch = caps.get("arch").and_then(Value::as_str).unwrap_or("x86_64");
    let Some(dir) = &app.cfg.bridge_dir else {
        return;
    };
    let Ok(bytes) = std::fs::read(dir.join(arch).join("ooz-bridge")) else {
        return;
    };
    let want = hex::encode(Sha256::digest(&bytes));
    let have = pool
        .exec(
            sandbox,
            &format!(
                "sha256sum {BRIDGE_PATH} 2>/dev/null || shasum -a 256 {BRIDGE_PATH} 2>/dev/null"
            ),
            &json!({}),
            Some("/"),
            30,
        )
        .await
        .map(|r| r.stdout)
        .unwrap_or_default();
    if have.starts_with(&want) {
        return;
    }
    match pool.write(sandbox, BRIDGE_PATH, &bytes, Some("755")).await {
        Ok(()) => {
            let _ = pool
                .exec(
                    sandbox,
                    &format!("ln -sf {BRIDGE_PATH} /usr/local/bin/ooz-bridge 2>/dev/null || true"),
                    &json!({}),
                    None,
                    30,
                )
                .await;
            tracing::info!(
                "session {}: ooz-bridge in the machine updated to this daemon's",
                short_id(sid)
            );
        }
        Err(e) => tracing::warn!(
            "session {}: cannot update ooz-bridge in the machine: {e}",
            short_id(sid)
        ),
    }
}

/// What the machine's `ooz-bridge` does for a session.
struct Bridge {
    /// The model relay runs.
    relay: bool,
    /// It knows `exited`, so the harness's command can report its end (`with_exit_report`).
    reports_exit: bool,
}

/// What the check below prints when the machine's `ooz-bridge` knows `exited`.
const KNOWS_EXITED: &str = "ooz-bridge-knows-exited";

/// Start the relay and wait until it listens; the same call asks the machine's `ooz-bridge` whether it knows `exited`
/// (one from an older ooz does not, and a machine may have none). That check runs the bridge by a path relative to
/// `/`, like the other probes, so it also works in worlds that map the machine's root; the relay does not run there
/// (its port would be this computer's), hence its absolute path.
async fn start_bridge(pool: &Pool, sandbox: &str, sid: &str) -> Bridge {
    let sl = short_id(sid);
    let no_env = json!({});
    let none = Bridge {
        relay: false,
        reports_exit: false,
    };
    if let Err(e) = pool
        .spawn(
            sandbox,
            &format!("{BRIDGE_PATH} relay"),
            &no_env,
            Some("/"),
            None,
        )
        .await
    {
        tracing::info!(
            "session {sl}: no model relay ({e}); the harness talks to the proxy directly"
        );
        return none;
    }
    match pool
        .exec(
            sandbox,
            &format!(
                "{} exited 0 --dry-run > /dev/null 2>&1 && echo {KNOWS_EXITED}; {BRIDGE_PATH} relay --wait",
                bridge_from("/")
            ),
            &no_env,
            Some("/"),
            30,
        )
        .await
    {
        Ok(r) => {
            let relay = r.exit == 0;
            if relay {
                tracing::info!("session {sl}: model relay up on {RELAY_URL}");
            } else {
                tracing::info!(
                    "session {sl}: no model relay in this machine ({}); the harness talks to the proxy directly",
                    r.stderr
                        .trim()
                        .lines()
                        .last()
                        .unwrap_or("exit code ")
                        .trim()
                );
            }
            Bridge {
                relay,
                reports_exit: r.stdout.lines().any(|l| l.trim() == KNOWS_EXITED),
            }
        }
        Err(e) => {
            tracing::info!(
                "session {sl}: no model relay ({e}); the harness talks to the proxy directly"
            );
            none
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn launch(
    app: &Arc<App>,
    pool: &Pool,
    node: &Node,
    world: &WorldRef,
    sandbox: &str,
    sid: &str,
    token: &str,
    opts: &SessionOpts,
) -> ApiResult<String> {
    // A disk-only node from a world whose snapshots keep memory anyway resumes the harness that ran when it froze (a
    // session ended by `ooz stop` or a limit): left running, it would work in the same /work and reach the model with
    // this session's token, which the relay reads from the session file. Stop it before anything of this session runs.
    still(pool, sandbox).await;
    let (daemon_url, proxy_url) = app.machine_urls(&world.backend).await?;
    tracing::info!(
        "session {}: machine reaches the daemon at {daemon_url}, the proxy at {proxy_url}",
        short_id(sid)
    );
    // Values only the daemon sets; nobody can override them.
    let mut ooz = Map::new();
    ooz.insert("OOZ_PROXY_URL".into(), json!(proxy_url));
    ooz.insert("OOZ_URL".into(), json!(daemon_url));
    if !node.harness.version.is_empty() {
        ooz.insert("OOZ_HARNESS_VERSION".into(), json!(node.harness.version));
    }
    ooz.insert("OOZ_MODEL_NAME".into(), json!(node.model.name));
    ooz.insert("OOZ_SESSION_TOKEN".into(), json!(token));
    ooz.insert("OOZ_SESSION_ID".into(), json!(sid));
    ooz.insert("OOZ_NODE_ID".into(), json!(node.id));
    if let Some(t) = &opts.task {
        ooz.insert("OOZ_TASK".into(), json!(t));
    }
    // The session file first: the relay reads the proxy's address and the token from it.
    let session_json = json!({
        "daemon_url": daemon_url, "proxy_url": proxy_url, "session_token": token, "session_id": sid,
        "node_id": node.id, "agent": opts.advance,
    });
    pool.write(
        sandbox,
        SESSION_FILE,
        serde_json::to_string_pretty(&session_json)?.as_bytes(),
        Some("644"),
    )
    .await?;
    refresh_bridge(app, pool, sandbox, sid).await;
    let Bridge {
        relay,
        reports_exit,
    } = start_bridge(pool, sandbox, sid).await;
    // The daemon's MCP endpoint, for a harness that asks for it: through the relay (it puts the current token on every
    // call, so it survives a wake), else the daemon itself with the token in the harness's own header.
    if node.harness.mcp {
        let url = if relay {
            format!("{}/mcp", RELAY_URL.trim_end_matches("/v1"))
        } else {
            format!("{}/mcp", daemon_url.trim_end_matches('/'))
        };
        ooz.insert("OOZ_MCP_URL".into(), json!(url));
    }
    let model_url = if relay {
        ooz.insert("OOZ_RELAY_URL".into(), json!(RELAY_URL));
        if let Some(l) = app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(sid)
        {
            l.relay = true;
        }
        RELAY_URL.to_string()
    } else {
        proxy_url.clone()
    };
    // Defaults most harnesses read; the harness env may override them. Anthropic's SDKs (Claude Code) add `/v1/messages`
    // to their base URL themselves and send the token as `Authorization: Bearer`.
    let mut env = Map::new();
    env.insert("OPENAI_BASE_URL".into(), json!(model_url));
    env.insert("OPENAI_API_KEY".into(), json!(token));
    env.insert(
        "ANTHROPIC_BASE_URL".into(),
        json!(model_url.trim_end_matches('/').trim_end_matches("/v1")),
    );
    env.insert("ANTHROPIC_AUTH_TOKEN".into(), json!(token));
    let mut vars = ooz.clone();
    for (k, v) in &node.harness.env {
        env.insert(
            k.clone(),
            Value::String(render(v.as_str().unwrap_or(""), &vars)),
        );
    }
    for (k, v) in &opts.env {
        env.insert(k.clone(), v.clone());
    }
    for k in [
        "OPENAI_BASE_URL",
        "OPENAI_API_KEY",
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_AUTH_TOKEN",
    ] {
        if let Some(v) = env.get(k) {
            vars.insert(k.into(), v.clone());
        }
    }
    for (k, v) in &ooz {
        env.insert(k.clone(), v.clone());
    }
    for (path, v) in &node.harness.files {
        let (bytes, mode) = file_bytes(app, v)?;
        let text = render(&String::from_utf8_lossy(&bytes), &vars);
        pool.write(sandbox, path, text.as_bytes(), mode.as_deref())
            .await?;
    }
    // Files for this session only (`ooz run/fork --file`), as they are; they stay on the new node's disk.
    for (path, v) in &opts.files {
        let (bytes, mode) = file_bytes(app, v)?;
        pool.write(sandbox, path, &bytes, mode.as_deref()).await?;
    }
    let workdir = node
        .harness
        .workdir
        .as_deref()
        .or_else(|| world.recipe.get("workdir").and_then(Value::as_str));
    // A machine whose bridge cannot report runs the harness's command as it is, and is asked at every tick.
    let command = if reports_exit {
        with_exit_report(&node.harness.command, workdir)
    } else {
        node.harness.command.clone()
    };
    let proc = pool
        .spawn(
            sandbox,
            &command,
            &Value::Object(env),
            workdir,
            opts.stdin.as_deref(),
        )
        .await?;
    note_harness(pool, sandbox, sid, &proc, reports_exit).await;
    if let Some(l) = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(sid)
    {
        l.reports_exit = reports_exit;
    }
    tracing::info!(
        "session {}: {}",
        short_id(sid),
        if reports_exit {
            format!(
                "the machine reports the harness's end (ooz-bridge exited); the daemon also asks every {}s",
                POLL_FALLBACK.as_secs()
            )
        } else {
            format!(
                "no ooz-bridge in this machine that reports the harness's end; the daemon asks every {:.1}s",
                TICK.as_secs_f64()
            )
        }
    );
    Ok(proc)
}

/// Last 6 characters of a ULID: the random part, enough to tell sessions apart in logs and container names.
pub fn short_id(id: &str) -> String {
    id.chars().skip(id.len().saturating_sub(6)).collect()
}

fn set_status(app: &App, sid: &str, status: &str) {
    if let Some(l) = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(sid)
    {
        l.status = status.to_string();
    }
}

/// The longest a machine of this node's backend may run in one go: `max_awake` in `[backends.NAME]`, else 55 minutes
/// on E2B (its Hobby plan kills a machine after an hour).
fn max_awake_s(node: &Node) -> Option<u64> {
    let world = node.world.as_ref()?;
    match world
        .recipe
        .pointer("/config/max_awake")
        .and_then(Value::as_str)
    {
        Some(v) => ooz_types::parse_secs(v),
        None => (world.backend == "e2b").then_some(55 * 60),
    }
}

/// Whether a machine is idle enough to sleep: no `/run/ooz/stay-awake`, and CPU under 10% over two probes 30 s apart
/// (a world without `/proc/stat` counts as idle).
#[derive(Default)]
struct Quiet {
    last: Option<Instant>,
    prev: Option<(u64, u64)>,
    low: u32,
    busy: Option<f64>,
    /// The job time already logged as keeping the machine awake.
    told: Option<chrono::DateTime<chrono::Utc>>,
}

impl Quiet {
    fn due(&self) -> bool {
        self.last
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
    }

    /// Read one probe's output; true when the machine may sleep now.
    fn idle(&mut self, out: &str) -> bool {
        self.last = Some(Instant::now());
        if out.lines().any(|l| l.trim() == "STAY-AWAKE") {
            self.low = 0;
            return false;
        }
        let Some(cpu) = out.lines().find(|l| l.starts_with("cpu ")) else {
            return true;
        };
        let f: Vec<u64> = cpu
            .split_whitespace()
            .skip(1)
            .filter_map(|x| x.parse().ok())
            .collect();
        let total: u64 = f.iter().sum();
        let idle = f.get(3).copied().unwrap_or(0) + f.get(4).copied().unwrap_or(0);
        if let Some((pt, pi)) = self.prev {
            let (dt, di) = (total.saturating_sub(pt), idle.saturating_sub(pi));
            let busy = if dt == 0 {
                0.0
            } else {
                1.0 - di as f64 / dt as f64
            };
            self.busy = Some(busy);
            self.low = if busy < 0.10 { self.low + 1 } else { 0 };
        }
        self.prev = Some((total, idle));
        self.low >= 2
    }

    fn cpu_text(&self) -> String {
        match self.busy {
            Some(b) => format!("CPU {:.0}% over the last minute", b * 100.0),
            None => "no CPU figures from this world".to_string(),
        }
    }
}

/// How often the watch loop looks at a session: stop and sleep requests, its limits, the quiet check. A machine
/// that cannot report its harness's end is also asked about the process this often.
const TICK: Duration = Duration::from_millis(1500);

/// How often the watch loop asks the plugin whether the harness has ended (`proc_status`, a command in the machine)
/// when the machine reports the end itself (`with_exit_report`): the fallback for a machine that died or could not
/// report. At 1.5 s, 400 sessions made about 270 plugin calls a second.
const POLL_FALLBACK: Duration = Duration::from_secs(30);

/// A report comes a moment before the process is gone: `ooz-bridge exited` runs at the end of the harness's command,
/// and the plugin notes the exit code after that command. So a `proc_status` that still says "running" after a report
/// is asked again after these pauses (together longer than `ooz-bridge exited` waits for its answer); then the report
/// is dropped, it was not the harness's end, and the fallback goes on.
const CONFIRM_PAUSES_MS: [u64; 5] = [100, 300, 1000, 2000, 4000];

/// After this many dropped reports a session's reports are no longer heeded: anything that holds the session token
/// can send one (an agent that found `ooz-bridge exited` and calls it in a loop), and each costs plugin calls. The
/// fallback still finds the real end.
const DROPPED_REPORTS_MAX: usize = 3;

async fn monitor(
    app: Arc<App>,
    pool: Arc<Pool>,
    node: Node,
    sid: String,
    proc: String,
    advance: Option<String>,
) {
    let sl = short_id(&sid);
    let mut errors = 0;
    let (reports_exit, nudge) = {
        let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        match live.get_mut(&sid) {
            Some(l) => {
                l.proc = Some(proc.clone());
                (l.reports_exit, l.nudge.clone())
            }
            None => return,
        }
    };
    // When the plugin was last asked about the harness process (never yet: the first tick asks, which also finds a
    // harness that ended before this loop could hear its report).
    let mut asked: Option<Instant> = None;
    // A report being confirmed: the exit code it named and how often the plugin has said "still running" since.
    let mut report: Option<(i64, usize)> = None;
    let mut dropped_reports = 0;
    // A harness that keeps running (`sleep_after`) sleeps with its memory when it is quiet, and its time and budget
    // limits put it to sleep instead of stopping it, on backends that keep memory.
    let quiet_after = node.harness.sleep_after_s;
    let rm = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&sid)
        .is_some_and(|l| l.rm);
    let can_sleep =
        !rm && quiet_after.is_some() && pool.caps().await.is_ok_and(|c| c["ram_snapshot"] == true);
    let max_awake = if can_sleep { max_awake_s(&node) } else { None };
    let mut quiet = Quiet::default();
    let (exit, reason, error) = loop {
        // A tick, cut short by a report; while a report is being confirmed, only the pause before the next question.
        let pause = match report {
            Some((_, said_running)) if said_running > 0 => {
                Duration::from_millis(CONFIRM_PAUSES_MS[said_running - 1])
            }
            _ => TICK,
        };
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = nudge.notified() => {}
        }
        let (elapsed, timeout_s, stop, sleep, budget_over, inflight, idle_for, delivering) = {
            let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
            match live.get_mut(&sid) {
                Some(l) => {
                    // A report that came since the last look is confirmed below; one that comes while another is
                    // being confirmed says nothing new.
                    if let Some(code) = l.exit_reported.take()
                        && report.is_none()
                        && dropped_reports < DROPPED_REPORTS_MAX
                    {
                        tracing::info!(
                            "session {sl}: its machine reports that the harness ended (exit {code})"
                        );
                        report = Some((code, 0));
                    }
                    (
                        l.started.elapsed().as_secs(),
                        l.limits.timeout_s,
                        l.stop_requested,
                        l.sleep_requested,
                        l.limits.spent(l.spent_usd, l.calls),
                        l.inflight,
                        l.last_activity.elapsed(),
                        l.delivering,
                    )
                }
                None => return,
            }
        };
        if stop {
            let reason = if sleep {
                StopReason::Sleep
            } else {
                StopReason::Killed
            };
            break (None, reason, None);
        }
        let limit = if budget_over {
            // The proxy refuses calls past the budget; end at once instead of letting the harness retry until the
            // timeout.
            Some("budget or call limit spent")
        } else if elapsed > timeout_s {
            Some("wall time limit")
        } else if max_awake.is_some_and(|m| elapsed > m) {
            Some("the backend's longest time awake (max_awake)")
        } else {
            None
        };
        if let Some(why) = limit {
            if can_sleep {
                tracing::info!("session {sl}: {why}; it sleeps to keep its memory");
                break (None, StopReason::Sleep, None);
            }
            break (None, StopReason::Limit, Some(why.to_string()));
        }
        // A call in flight blocks a sleep; a count left by a proxy that went away stops counting after 20 minutes.
        // A message being handed to the harness blocks it too.
        let calls_in_flight =
            (inflight > 0 && idle_for < Duration::from_secs(1200)) || delivering > 0;
        if let Some(q) = quiet_after
            && can_sleep
            && !calls_in_flight
            && idle_for >= Duration::from_secs(q)
            && quiet.due()
        {
            let sandbox = app
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&sid)
                .map(|l| l.sandbox.clone())
                .unwrap_or_default();
            // From `/`, relative paths: the same command works in worlds that map the machine's root. The timers come
            // along: no sleep when the alarm would ring within a minute anyway.
            let probe = pool
                .exec(
                    &sandbox,
                    &format!(
                        "test -e ./run/ooz/stay-awake && echo STAY-AWAKE; head -1 ./proc/stat 2>/dev/null; {}",
                        crate::alarm::TIMERS_SH
                    ),
                    &json!({}),
                    Some("/"),
                    30,
                )
                .await;
            let (machine, timers) = match &probe {
                Ok(r) => match r.stdout.find("== tz") {
                    Some(i) => (&r.stdout[..i], &r.stdout[i..]),
                    None => (r.stdout.as_str(), ""),
                },
                Err(_) => ("", ""),
            };
            let due_soon = |j: &crate::alarm::Job| {
                j.at - chrono::Duration::seconds(crate::alarm::LEAD_S)
                    < chrono::Utc::now() + chrono::Duration::seconds(60)
            };
            let mut soon = crate::alarm::next_job(timers, chrono::Utc::now()).filter(due_soon);
            let idle = probe.is_ok() && quiet.idle(machine);
            // The harness's own jobs only now that it would sleep: its `wake_at` may start a program.
            if idle
                && soon.is_none()
                && let Some(w) = crate::alarm::wake_command(&node.harness)
                && let Ok(r) = pool
                    .exec(
                        &sandbox,
                        &crate::alarm::timers_sh(Some(&w)),
                        &json!({}),
                        Some("/"),
                        30,
                    )
                    .await
            {
                soon = crate::alarm::next_job(&r.stdout, chrono::Utc::now()).filter(due_soon);
            }
            if let Some(j) = soon.filter(|_| idle) {
                if quiet.told != Some(j.at) {
                    tracing::info!(
                        "session {sl}: quiet, but {} is due at {}: it stays awake",
                        j.what,
                        crate::alarm::rfc3339(j.at)
                    );
                    quiet.told = Some(j.at);
                }
            } else if idle {
                tracing::info!(
                    "session {sl}: quiet for {}s (no model call in flight, {}): it goes to sleep",
                    idle_for.as_secs(),
                    quiet.cpu_text()
                );
                break (None, StopReason::Sleep, None);
            }
        }
        // Has the harness ended? A machine that reports its end is asked when it has just reported, when the last
        // question failed (a machine that is gone is lost after five in a row, as before) and every `POLL_FALLBACK`;
        // any other machine at every tick.
        let ask = !reports_exit
            || report.is_some()
            || errors > 0
            || asked.is_none_or(|t| t.elapsed() >= POLL_FALLBACK);
        if !ask {
            continue;
        }
        let sandbox = app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&sid)
            .map(|l| l.sandbox.clone())
            .unwrap_or_default();
        let status = pool.proc_status(&sandbox, &proc).await;
        asked = Some(Instant::now());
        match status {
            Ok(Some(code)) => {
                if reports_exit && report.is_none() {
                    tracing::info!(
                        "session {sl}: the harness's end was found by asking the machine; no report of it came"
                    );
                }
                let reason = if budget_over {
                    StopReason::Limit
                } else {
                    StopReason::Exit
                };
                break (Some(code), reason, None);
            }
            Ok(None) => {
                errors = 0;
                report = match report {
                    Some((code, said_running)) if said_running < CONFIRM_PAUSES_MS.len() => {
                        Some((code, said_running + 1))
                    }
                    Some((code, said_running)) => {
                        dropped_reports += 1;
                        tracing::warn!(
                            "session {sl}: a report said the harness ended (exit {code}), but its process still runs \
                             after {} checks; the report is dropped{}",
                            said_running + 1,
                            if dropped_reports == DROPPED_REPORTS_MAX {
                                ", and this session's later reports are not heeded"
                            } else {
                                ""
                            }
                        );
                        None
                    }
                    None => None,
                };
            }
            Err(e) => {
                errors += 1;
                if errors >= 5 {
                    break (None, StopReason::Lost, Some(e.to_string()));
                }
            }
        }
    };
    finish(
        &app,
        &pool,
        &node,
        &sid,
        Some(&proc),
        exit,
        reason,
        error,
        advance,
    )
    .await;
}

/// A session's end that could not freeze its machine yet: what `finish` needs to try again.
pub struct PendingStop {
    pub from: Node,
    pub proc: Option<String>,
    pub exit: Option<i64>,
    pub reason: StopReason,
    pub error: Option<String>,
    pub advance: Option<String>,
    /// The last freeze error, shown by `ooz show` and `ooz ps`.
    pub freeze_error: String,
}

/// Pauses between freeze attempts at a session's end (three attempts in all).
const FREEZE_PAUSES_S: [u64; 2] = [2, 5];

/// Try `finish` again for a session whose machine could not be frozen (`ooz stop` on it).
pub async fn retry_pending(app: Arc<App>, pool: Arc<Pool>, sid: String, p: PendingStop) {
    tracing::info!("session {}: trying the freeze again", short_id(&sid));
    finish(
        &app,
        &pool,
        &p.from,
        &sid,
        p.proc.as_deref(),
        p.exit,
        p.reason,
        p.error,
        p.advance,
    )
    .await;
}

/// End a session: collect output, freeze the disk, write the `play` node and the stop record, drop the token.
/// A freeze that fails three times keeps the machine and leaves the session open (status `freeze failed`), so the
/// agent's work is not lost: `ooz stop` tries again, and so does the next daemon start (`rescue_open_sessions`).
#[allow(clippy::too_many_arguments)]
async fn finish(
    app: &Arc<App>,
    pool: &Pool,
    from: &Node,
    sid: &str,
    proc: Option<&str>,
    exit: Option<i64>,
    reason: StopReason,
    error: Option<String>,
    advance: Option<String>,
) {
    set_status(app, sid, "stopping");
    let Some((sandbox, token, started, heads, spent, calls, backend, relay, reports_exit, rm)) = ({
        let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        live.get(sid).map(|l| {
            (
                l.sandbox.clone(),
                l.token.clone(),
                l.started,
                l.conv.heads.clone(),
                l.spent_usd,
                l.calls,
                l.backend.clone(),
                l.relay,
                l.reports_exit,
                l.rm,
            )
        })
    }) else {
        return;
    };
    // A sleep keeps the memory too: the processes continue when a session wakes the node.
    let holds_wanted: &[&str] = if reason == StopReason::Sleep {
        &["disk", "ram"]
    } else {
        &["disk"]
    };
    let sl = short_id(sid);
    tracing::info!(
        "session {sl}: harness ended ({reason:?}, exit {}) after {}s, {calls} model calls, ${spent:.4}; token revoked, {}",
        exit.map(|e| e.to_string()).unwrap_or_else(|| "-".into()),
        started.elapsed().as_secs(),
        if rm {
            "destroying the machine without a freeze (--rm)"
        } else {
            "freezing the disk"
        }
    );
    // The model route closes first, so nothing lands after the freeze.
    app.tokens
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&token);
    let mut data = obj(json!({
        "exit_code": exit,
        "calls": calls,
        "usd": {"model": (spent * 1e6).round() / 1e6},
        "wall_s": started.elapsed().as_secs(),
    }));
    if let Some(p) = proc
        && let Ok((out, err)) = pool.proc_output(&sandbox, p).await
    {
        for (k, text) in [("stdout", out), ("stderr", err)] {
            if !text.is_empty()
                && let Ok(sha) = app.blob_put(text.as_bytes())
            {
                data.insert(k.into(), json!(blob_ref(&sha)));
            }
        }
    }
    // A sleeping agent's alarm, read from the machine before it freezes.
    let wake = if reason == StopReason::Sleep {
        crate::alarm::next_wake(
            app,
            pool,
            &sandbox,
            sid,
            crate::alarm::wake_command(&from.harness).as_deref(),
        )
        .await
    } else {
        None
    };
    let mut node_id = None;
    let mut attempt = 0;
    // `--rm`: nothing is frozen, the node has no disk.
    let frozen = if rm {
        Ok(None)
    } else {
        loop {
            match pool.freeze(&sandbox, holds_wanted).await {
                Ok(v) => break Ok(Some(v)),
                Err(e) if attempt < FREEZE_PAUSES_S.len() => {
                    tracing::warn!(
                        "session {sl}: freeze failed ({e}); trying again in {}s",
                        FREEZE_PAUSES_S[attempt]
                    );
                    tokio::time::sleep(Duration::from_secs(FREEZE_PAUSES_S[attempt])).await;
                    attempt += 1;
                }
                Err(e) => break Err(e),
            }
        }
    };
    let frozen = match frozen {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(
                "session {sl}: freeze failed {} times ({e}); keeping machine {sandbox} and the session open: \
                 `ooz stop {sid}` tries again, so does the next daemon start",
                attempt + 1
            );
            if let Some(l) = app
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(sid)
            {
                l.status = "freeze failed".into();
                l.pending = Some(PendingStop {
                    from: from.clone(),
                    proc: proc.map(String::from),
                    exit,
                    reason,
                    error,
                    advance,
                    freeze_error: e.to_string(),
                });
            }
            return;
        }
    };
    let holds: Vec<String> = frozen.as_ref().map(|(_, h)| h.clone()).unwrap_or_default();
    let mut error = error;
    let with_ram = holds.iter().any(|h| h == "ram");
    // A node that holds memory records the harness process to keep watching when it wakes, whether that process
    // reaches the model through the relay (without it a woken process keeps the old, revoked token), and whether its
    // command reports its end (the session that wakes it then asks as seldom as this one did).
    let mut node_data = Data::new();
    let mut reason = reason;
    if with_ram {
        node_data.insert("proc".into(), json!(proc));
        node_data.insert("relay".into(), json!(relay));
        node_data.insert("reports_exit".into(), json!(reports_exit));
    } else if reason == StopReason::Sleep {
        reason = StopReason::Killed;
        error = Some(format!(
            "{}{}, so the session was stopped instead of put to sleep",
            error.map(|e| format!("{e}; ")).unwrap_or_default(),
            if rm {
                "it ran with --rm and keeps no disk"
            } else {
                "the backend kept only the disk"
            }
        ));
    }
    if rm {
        node_data.insert("rm".into(), json!(true));
    }
    let recipe = from
        .world
        .as_ref()
        .map(|w| w.recipe.clone())
        .unwrap_or(Value::Null);
    let node = Node {
        id: new_id(),
        parents: vec![from.id.clone()],
        op: NodeOp::Play,
        by: format!("session:{sid}"),
        why: None,
        model: from.model.clone(),
        harness: from.harness.clone(),
        history: heads,
        world: frozen.map(|(snapshot, holds)| WorldRef {
            backend,
            snapshot,
            holds,
            recipe,
        }),
        data: node_data,
    };
    match app.append(Record::Node(Box::new(node.clone()))) {
        Ok(_) => {
            tracing::info!(
                "session {sl}: node {} written (play, parent {}, {} conversation(s) in history)",
                node.id,
                from.id,
                node.history.len()
            );
            node_id = Some(node.id.clone())
        }
        Err(e) => {
            error = Some(format!(
                "{}; node: {}",
                error.unwrap_or_default(),
                e.message
            ))
        }
    }
    let _ = pool.destroy(&sandbox).await;
    if let Some(e) = &error {
        data.insert("error".into(), json!(e));
    }
    let wake = wake.filter(|_| reason == StopReason::Sleep && node_id.is_some());
    if let Some((at, _)) = &wake {
        data.insert("wakes".into(), json!(crate::alarm::rfc3339(*at)));
    }
    let reason = if node_id.is_none() && reason == StopReason::Exit {
        StopReason::Error
    } else {
        reason
    };
    let stop = Session::Stop {
        id: new_id(),
        by: "daemon".into(),
        session: sid.to_string(),
        reason,
        node: node_id.clone(),
        data,
    };
    if let Err(e) = app.append(Record::Session(stop)) {
        tracing::error!(session = sid, "cannot write stop: {}", e.message);
    } else {
        tracing::info!(
            "session {sl}: stopped ({reason:?}){}",
            error
                .as_deref()
                .map(|e| format!(", error: {e}"))
                .unwrap_or_default()
        );
    }
    // The label moves while the session is still live: a message or an alarm that looks in between finds the agent
    // stopping (and waits), never gone with its label on the node it woke from (and wakes that again).
    if let (Some(label), Some(n)) = (&advance, &node_id) {
        let _ = move_label(app, label, Some(n), &format!("session:{sid}"));
    }
    // The token as it is now (a fork of the live agent may have replaced it since the start of this function), and
    // the ones it retired.
    let gone = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid);
    if let Some(l) = gone {
        app.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&l.token);
    }
    app.retired
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, (s, _)| s != sid);
    // After the label moved, so the agent that wakes moves it on again.
    if let (Some((at, why)), Some(n)) = (wake, node_id) {
        crate::alarm::set(app, &n, at, &why, advance);
        tracing::info!(
            "session {sl}: wakes at {} ({why})",
            crate::alarm::rfc3339(at)
        );
    }
}

// ---------- judge ----------

#[derive(Deserialize)]
pub struct JudgeSpec {
    pub name: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub version: String,
    /// Runs in the machine's workdir; the last stdout line with a JSON object holding `score` is the verdict.
    pub command: String,
    /// File name → content (`{"b64": ...}` or text); written under /judge/.
    #[serde(default)]
    pub files: Map<String, Value>,
    #[serde(default = "judge_timeout")]
    pub timeout_s: u64,
}
fn judge_timeout() -> u64 {
    600
}

#[derive(Deserialize)]
pub struct JudgeReq {
    pub judge: JudgeSpec,
}

/// Run a non-AI judge in a fresh copy of the node's world and pin its verdict to the node.
pub async fn judge(app: &Arc<App>, node_id: &str, req: JudgeReq) -> ApiResult<Note> {
    let node = get_node(app, node_id)?;
    let world = need_disk(app, &node)?;
    let pool = app.pool(&world.backend)?;
    let spec = req.judge;
    let t0 = Instant::now();
    tracing::info!(
        "judge {}: fresh copy of node {} for the verdict",
        spec.name,
        node.id
    );
    let meta = json!({"purpose": "judge", "name": format!("judge-{}", short_id(&node.id)), "node": node.id});
    let live = restore_node(app, &pool, &node, &world, 1, &meta, "a judge")
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::internal("restore returned no machine"))?;
    still(&pool, &live).await;
    let result = async {
        for (name, v) in &spec.files {
            if name.contains('/') || name.starts_with('.') {
                return Err(ApiError::invalid(format!("bad judge file name {name}")));
            }
            let (bytes, mode) = file_bytes(app, v)?;
            pool.write(&live, &format!("/judge/{name}"), &bytes, mode.as_deref())
                .await?;
        }
        let workdir = world.recipe.get("workdir").and_then(Value::as_str);
        Ok(pool
            .exec(&live, &spec.command, &json!({}), workdir, spec.timeout_s)
            .await?)
    }
    .await;
    let _ = pool.destroy(&live).await;
    let r = result?;
    let output = format!("== stdout ==\n{}\n== stderr ==\n{}", r.stdout, r.stderr);
    let sha = app.blob_put(output.as_bytes())?;
    let parsed: Option<Map<String, Value>> = r.stdout.lines().rev().find_map(|l| {
        serde_json::from_str::<Value>(l.trim())
            .ok()
            .and_then(|v| v.as_object().cloned())
            .filter(|o| o.contains_key("score"))
    });
    let mut data = obj(json!({
        "judge": {"name": spec.name, "source": spec.source, "version": spec.version},
        "exit": r.exit,
        "output": blob_ref(&sha),
        "judge_s": t0.elapsed().as_secs(),
    }));
    match parsed {
        Some(o) => {
            data.insert(
                "score".into(),
                o.get("score").cloned().unwrap_or(Value::Null),
            );
            data.insert("result".into(), Value::Object(o));
        }
        None => {
            data.insert("score".into(), Value::Null);
            data.insert("error".into(), json!("no JSON line with a score on stdout"));
        }
    }
    if r.exit != 0 && !data.contains_key("error") {
        data.insert(
            "error".into(),
            json!(format!("judge exited with {}", r.exit)),
        );
    }
    let note = Note {
        id: new_id(),
        by: format!("judge:{}", spec.name),
        node: Some(node.id.clone()),
        kind: "verdict".into(),
        data,
    };
    app.append(Record::Note(note.clone()))?;
    tracing::info!(
        "judge {}: verdict on {}: score {} ({:.0}s)",
        note.by,
        node.id,
        note.data
            .get("score")
            .map(|v| v.to_string())
            .unwrap_or_default(),
        t0.elapsed().as_secs_f64()
    );
    Ok(note)
}

// ---------- diff ----------

#[derive(Deserialize)]
pub struct DiffReq {
    pub a: String,
    pub b: String,
    /// A file or directory in the machine; absolute, or relative to node a's workdir. None = the whole disk.
    #[serde(default)]
    pub path: Option<String>,
    /// Also the unified diff of each changed file (else only the list of changes).
    #[serde(default)]
    pub content: bool,
    /// Patterns to leave out, besides DIFF_SKIP: `*.log` (a name anywhere), `node_modules/` (a directory anywhere),
    /// `/work/build` (a path in the machine). `*` and `?` as in shell globs.
    #[serde(default)]
    pub ignore: Vec<String>,
}

/// `find` tests that prune one ignore pattern, or why the pattern cannot be used.
fn prune_test(pattern: &str) -> Result<String, String> {
    let p = pattern.trim();
    if p.is_empty()
        || p == "/"
        || p.contains('\'')
        || p.contains('\n')
        || p.split('/').any(|c| c == "..")
    {
        return Err(format!("bad ignore pattern {pattern:?}"));
    }
    let (body, dir) = match p.strip_suffix('/') {
        Some(b) => (b, " -type d"),
        None => (p, ""),
    };
    Ok(if let Some(abs) = body.strip_prefix('/') {
        format!("\\( -path './{abs}'{dir} \\)")
    } else if body.contains('/') {
        // A relative path with a slash matches at any depth, like `src/gen` → `*/src/gen`.
        format!("\\( -path '*/{body}'{dir} \\)")
    } else {
        format!("\\( -name '{body}'{dir} \\)")
    })
}

/// Never part of a diff: pseudo filesystems, ooz's own session files, and what the container runtime writes for each
/// machine (Docker rewrites /etc/hostname and /etc/hosts in every container).
const DIFF_SKIP: &[&str] = &[
    "./proc",
    "./sys",
    "./dev",
    "./run/ooz",
    "./var/lib/ooz",
    "./opt/ooz",
    "./tmp/ooz-diff",
    "./etc/hostname",
    "./etc/hosts",
    "./etc/resolv.conf",
];
const DIFF_MAX_FILES: usize = 100;
const DIFF_MAX_BYTES: u64 = 256 * 1024;

/// `sha256  ./path` and `size ./path` lines for every regular file under `path`, run from `/` (relative paths, so it
/// works in any world that maps the machine's root).
fn listing_script(path: &str, ignore: &[String]) -> String {
    // Python's byte-code caches are rewritten whenever a script runs; they would drown the real changes.
    let mut prune: Vec<String> = DIFF_SKIP.iter().map(|p| format!("-path '{p}'")).collect();
    prune.push("-name __pycache__".into());
    prune.extend(ignore.iter().cloned());
    format!(
        "H=sha256sum; echo | sha256sum >/dev/null 2>&1 || H='shasum -a 256'; \
         mkdir -p ./tmp/ooz-diff; \
         find '{path}' -xdev \\( {} \\) -prune -o -type f -print0 2>/dev/null > ./tmp/ooz-diff/list; \
         xargs -0 $H < ./tmp/ooz-diff/list 2>/dev/null; echo '-- sizes --'; \
         xargs -0 wc -c < ./tmp/ooz-diff/list 2>/dev/null",
        prune.join(" -o ")
    )
}

/// path → (sha256, size) from the listing output.
fn parse_listing(out: &str) -> std::collections::BTreeMap<String, (String, u64)> {
    let mut files = std::collections::BTreeMap::new();
    let (sums, sizes) = out.split_once("-- sizes --").unwrap_or((out, ""));
    for l in sums.lines() {
        if let Some((h, p)) = l.split_once("  ")
            && let Some(p) = p.strip_prefix('.')
        {
            files.insert(p.to_string(), (h.to_string(), 0));
        }
    }
    for l in sizes.lines() {
        let l = l.trim_start();
        if let Some((n, p)) = l.split_once(' ')
            && let (Ok(n), Some(p)) = (n.parse::<u64>(), p.trim_start().strip_prefix('.'))
            && let Some(f) = files.get_mut(p)
        {
            f.1 = n;
        }
    }
    files
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// What changed on disk from node a to node b, like `git diff` (and `docker diff`): regular files compared by content.
/// Both disks are restored into throwaway machines; b's machine also runs `diff -u` against a's copies.
pub async fn diff(app: &Arc<App>, req: DiffReq) -> ApiResult<Value> {
    let (na, nb) = (get_node(app, &req.a)?, get_node(app, &req.b)?);
    let (wa, wb) = (need_disk(app, &na)?, need_disk(app, &nb)?);
    if wa.backend != wb.backend {
        return Err(ApiError::invalid(format!(
            "the nodes run on different backends ({} and {}); a diff needs one",
            wa.backend, wb.backend
        )));
    }
    let workdir = wa
        .recipe
        .get("workdir")
        .and_then(Value::as_str)
        .unwrap_or("/");
    let path = match req.path.as_deref() {
        None | Some("") | Some("/") => "/".to_string(),
        Some(p) if p.starts_with('/') => p.trim_end_matches('/').to_string(),
        Some(p) => format!(
            "{}/{}",
            workdir.trim_end_matches('/'),
            p.trim_end_matches('/')
        ),
    };
    if path.contains('\'') || path.split('/').any(|c| c == "..") {
        return Err(ApiError::invalid(format!("bad path {path:?}")));
    }
    let ignore = req
        .ignore
        .iter()
        .map(|p| prune_test(p))
        .collect::<Result<Vec<_>, _>>()
        .map_err(ApiError::invalid)?;
    let mut out = json!({"a": na.id, "b": nb.id, "path": path, "changes": [], "same_snapshot": false,
                         "ignore": req.ignore});
    if wa.snapshot == wb.snapshot {
        // A fork node shares its parent's disk.
        out["same_snapshot"] = json!(true);
        return Ok(out);
    }
    let pool = app.pool(&wa.backend)?;
    let meta =
        |n: &str| json!({"purpose": "diff", "name": format!("diff-{}", short_id(n)), "node": n});
    let (ma, mb) = (meta(&na.id), meta(&nb.id));
    let (ra, rb) = tokio::join!(
        restore_node(app, &pool, &na, &wa, 1, &ma, "a diff"),
        restore_node(app, &pool, &nb, &wb, 1, &mb, "a diff")
    );
    let lives: Vec<String> = [&ra, &rb]
        .iter()
        .filter_map(|r| r.as_ref().ok().and_then(|l| l.first().cloned()))
        .collect();
    let result = async {
        let (la, lb) = match (ra?.into_iter().next(), rb?.into_iter().next()) {
            (Some(a), Some(b)) => (a, b),
            _ => return Err(ApiError::internal("restore returned no machine")),
        };
        tokio::join!(still(&pool, &la), still(&pool, &lb));
        // `find ./` prints `.//x` on BSD; start from `.` for the whole disk.
        let script = listing_script(
            &if path == "/" {
                ".".to_string()
            } else {
                format!(".{path}")
            },
            &ignore,
        );
        let no_env = json!({});
        let (xa, xb) = tokio::join!(
            pool.exec(&la, &script, &no_env, Some("/"), 600),
            pool.exec(&lb, &script, &no_env, Some("/"), 600)
        );
        let (fa, fb) = (parse_listing(&xa?.stdout), parse_listing(&xb?.stdout));
        let mut changes = Vec::new();
        for (p, (h, size)) in &fa {
            match fb.get(p) {
                None => changes.push((p.clone(), "D", *size)),
                Some((h2, size2)) if h2 != h => changes.push((p.clone(), "M", *size2.max(size))),
                _ => {}
            }
        }
        for (p, (_, size)) in &fb {
            if !fa.contains_key(p) {
                changes.push((p.clone(), "A", *size));
            }
        }
        changes.sort();
        let mut text = String::new();
        if req.content {
            for (i, (p, status, size)) in changes.iter().enumerate() {
                if i == DIFF_MAX_FILES {
                    text.push_str(&format!(
                        "… {} more changed files not shown; narrow with a PATH\n",
                        changes.len() - DIFF_MAX_FILES
                    ));
                    break;
                }
                if *size > DIFF_MAX_BYTES {
                    text.push_str(&format!("{status} {p}: {size} bytes, too large to show\n"));
                    continue;
                }
                let copy = format!("/tmp/ooz-diff/a{p}");
                if *status != "A" {
                    let bytes = pool.read(&la, p).await?;
                    pool.write(&lb, &copy, &bytes, None).await?;
                }
                let (left, llabel) = if *status == "A" {
                    ("/dev/null".to_string(), "/dev/null".to_string())
                } else {
                    (format!(".{copy}"), format!("a{p}"))
                };
                let (right, rlabel) = if *status == "D" {
                    ("/dev/null".to_string(), "/dev/null".to_string())
                } else {
                    (format!(".{p}"), format!("b{p}"))
                };
                let cmd = format!(
                    "diff -u --label {} --label {} {} {}",
                    sh_quote(&llabel),
                    sh_quote(&rlabel),
                    sh_quote(&left),
                    sh_quote(&right)
                );
                let r = pool.exec(&lb, &cmd, &json!({}), Some("/"), 120).await?;
                text.push_str(&r.stdout);
                if r.exit > 1 {
                    text.push_str(&format!("{status} {p}: diff failed: {}\n", r.stderr.trim()));
                }
            }
        }
        Ok((changes, text))
    }
    .await;
    for l in &lives {
        let _ = pool.destroy(l).await;
    }
    let (changes, text) = result?;
    out["changes"] = json!(
        changes
            .iter()
            .map(|(p, s, size)| json!({"path": p, "status": s, "size": size}))
            .collect::<Vec<_>>()
    );
    if req.content {
        out["diff"] = json!(text);
    }
    Ok(out)
}

// ---------- after a restart ----------

/// Sessions without a stop record belong to an earlier daemon run (`ooz down --force`, a crash, a kill). For each:
/// - its machine is gone → closed as `lost`, without a node;
/// - its harness is still running and the machine still reaches this daemon at the same address → re-attached: the
///   session token works again, the session keeps its budget, calls and wall-time clock, and ends as usual;
/// - its harness ended while the daemon was down → closed as usual (`exit` with its exit code), frozen into a node;
/// - otherwise (no token or process found, the address changed, e.g. a new tunnel) → frozen as it is, `lost`.
///
/// `register_open_sessions` runs first, before the doorbell and the alarms start: it puts every open session into
/// `live` as `rescuing`, so nothing wakes a second copy of an agent whose session is still running while its machine
/// is being checked here.
pub fn register_open_sessions(app: &App) -> Vec<OpenSession> {
    let open: Vec<(String, String, String, Data)> = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        st.scan(Some(ooz_types::Kind::Session), None)
            .filter_map(|r| match r {
                Record::Session(Session::Start {
                    id,
                    from,
                    sandbox,
                    data,
                    ..
                }) if st.session_stop(id).is_none() => {
                    Some((id.clone(), from.clone(), sandbox.clone(), data.clone()))
                }
                _ => None,
            })
            .collect()
    };
    let mut out = Vec::new();
    for (sid, from, sandbox, data) in open {
        let Ok(node) = get_node(app, &from) else {
            close_lost(app, &sid, "the daemon restarted; the start node is missing");
            continue;
        };
        let backend = data
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("docker")
            .to_string();
        let (heads, spent, calls) = {
            let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
            session_heads(&st, &sid, &node.history)
        };
        let started_ms = ooz_types::id_millis(&sid).unwrap_or(0);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let started = Instant::now()
            .checked_sub(Duration::from_millis(now_ms.saturating_sub(started_ms)))
            .unwrap_or_else(Instant::now);
        let limits: Limits = data
            .get("limits")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let conv = {
            let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
            ConvIndex::from_heads(&st, &heads)
        };
        let advance = data
            .get("advance")
            .and_then(Value::as_str)
            .map(String::from);
        app.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
            sid.clone(),
            Live {
                node: node.id.clone(),
                backend: backend.clone(),
                sandbox: sandbox.clone(),
                // Known once the machine is read (`rescue_open_sessions`).
                token: String::new(),
                model: node.model.clone(),
                limits,
                started,
                conv,
                spent_usd: spent,
                calls,
                status: "rescuing".into(),
                stop_requested: false,
                sleep_requested: false,
                relay: node
                    .data
                    .get("relay")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                inflight: 0,
                last_activity: Instant::now(),
                wake_at: None,
                delivering: 0,
                proc: None,
                // Known once the machine is read (`rescue_open_sessions`).
                reports_exit: false,
                exit_reported: None,
                nudge: Arc::new(tokio::sync::Notify::new()),
                reads: Vec::new(),
                reading: false,
                agent: advance.clone(),
                posts: Vec::new(),
                rm: data.get("rm").and_then(Value::as_bool).unwrap_or(false),
                no_internet: node
                    .world
                    .as_ref()
                    .is_some_and(|w| without_internet(&w.recipe)),
                pending: None,
            },
        );
        out.push(OpenSession {
            sid,
            node,
            sandbox,
            data,
            backend,
            advance,
        });
    }
    out
}

/// A session left open by an earlier run, already in `live` as `rescuing`.
pub struct OpenSession {
    sid: String,
    node: Node,
    sandbox: String,
    data: Data,
    backend: String,
    advance: Option<String>,
}

pub async fn rescue_open_sessions(app: Arc<App>, open: Vec<OpenSession>) {
    for OpenSession {
        sid,
        node,
        sandbox,
        data,
        backend,
        advance,
    } in open
    {
        let sl = short_id(&sid);
        let pool = match app.pool(&backend) {
            Ok(p) => p,
            Err(e) => {
                close_lost(
                    &app,
                    &sid,
                    &format!("the daemon restarted; backend {backend}: {}", e.message),
                );
                continue;
            }
        };
        // Is the machine still there? Find the harness process too: the one noted in the machine at its start; for a
        // machine started before that note, the start node's (a wake), else the newest output file.
        // Relative to `/`, so it also works in worlds that map the machine root.
        let (proc, reports_exit) = match pool
            .exec(
                &sandbox,
                &format!(
                    "cat .{HARNESS_FILE} 2>/dev/null; echo; echo ==; ls -t ./var/lib/ooz/proc/*.out 2>/dev/null | head -1"
                ),
                &json!({}),
                Some("/"),
                30,
            )
            .await
        {
            Ok(r) => {
                let (noted, newest) = r.stdout.split_once("==").unwrap_or(("", &r.stdout));
                // The note: the process ID, then whether its command reports its end (`note_harness`).
                let mut note = noted.lines().map(str::trim).filter(|l| !l.is_empty());
                let noted = note.next().unwrap_or("");
                let reports_exit = note.any(|l| l == REPORTS_EXIT);
                let proc = if !noted.is_empty() {
                    Some(noted.to_string())
                } else if let Some(p) = holds_ram(&node)
                    .then(|| node.data.get("proc").and_then(Value::as_str))
                    .flatten()
                {
                    Some(p.to_string())
                } else {
                    newest
                        .trim()
                        .rsplit('/')
                        .next()
                        .and_then(|f| f.strip_suffix(".out"))
                        .map(String::from)
                };
                (proc, reports_exit)
            }
            Err(_) => {
                tracing::info!(
                    "session {sl}: the daemon restarted and the machine is gone; closing it without a node"
                );
                close_lost(&app, &sid, "the daemon restarted and the machine was gone");
                continue;
            }
        };
        // The token the harness holds is in the machine; the start record keeps its fingerprint, and each fork of the
        // live agent the fingerprint of the token it moved to.
        let known = token_ids(&app, &sid, &data);
        let daemon_url = app.machine_urls(&backend).await.ok().map(|u| u.0);
        let token = match pool.read(&sandbox, SESSION_FILE).await {
            Ok(b) => serde_json::from_slice::<Value>(&b).ok().filter(|v| {
                v["session_token"]
                    .as_str()
                    .is_some_and(|t| known.contains(&fingerprint(t)))
                    && daemon_url
                        .as_deref()
                        .is_some_and(|u| v["daemon_url"].as_str() == Some(u))
            }),
            Err(_) => None,
        }
        .and_then(|v| v["session_token"].as_str().map(String::from));
        let status = match (&proc, &token) {
            (Some(p), Some(_)) => pool.proc_status(&sandbox, p).await.ok(),
            _ => None,
        };
        if let Some(l) = app
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&sid)
        {
            l.token = token.clone().unwrap_or_default();
            l.reports_exit = reports_exit;
        }
        match (status, token, proc) {
            (Some(None), Some(token), Some(proc)) => {
                tracing::info!(
                    "session {sl}: the daemon restarted while it ran; its harness still runs, re-attached"
                );
                app.tokens
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(token, sid.clone());
                set_status(&app, &sid, "running");
                let (app2, sid2) = (app.clone(), sid.clone());
                tokio::spawn(async move { monitor(app2, pool, node, sid2, proc, advance).await });
            }
            (Some(Some(exit)), _, Some(proc)) => {
                tracing::info!(
                    "session {sl}: its harness ended (exit {exit}) while the daemon was down; freezing it"
                );
                finish(
                    &app,
                    &pool,
                    &node,
                    &sid,
                    Some(&proc),
                    Some(exit),
                    StopReason::Exit,
                    None,
                    advance,
                )
                .await;
            }
            (_, _, proc) => {
                tracing::info!(
                    "session {sl}: the daemon restarted while it ran and cannot re-attach; freezing its machine as it is"
                );
                finish(
                    &app,
                    &pool,
                    &node,
                    &sid,
                    proc.as_deref(),
                    None,
                    StopReason::Lost,
                    Some(
                        "the daemon restarted while the session ran; its machine was frozen as it was"
                            .into(),
                    ),
                    advance,
                )
                .await;
            }
        }
    }
}

/// Fingerprints of the tokens a session had: the one it started with, and one per fork of it while it ran.
fn token_ids(app: &App, sid: &str, start: &Data) -> Vec<String> {
    let by = format!("session:{sid}");
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    start
        .get("token_id")
        .and_then(Value::as_str)
        .map(String::from)
        .into_iter()
        .chain(st.scan(Some(ooz_types::Kind::Node), None).filter_map(|r| {
            match r {
                Record::Node(n) if n.by == by => n
                    .data
                    .get("token_id")
                    .and_then(Value::as_str)
                    .map(String::from),
                _ => None,
            }
        }))
        .collect()
}

fn close_lost(app: &App, sid: &str, why: &str) {
    app.live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(sid);
    let stop = Session::Stop {
        id: new_id(),
        by: "daemon".into(),
        session: sid.to_string(),
        reason: StopReason::Lost,
        node: None,
        data: obj(json!({"error": why})),
    };
    if let Err(e) = app.append(Record::Session(stop)) {
        tracing::error!(session = sid, "cannot close lost session: {}", e.message);
    }
}

/// Conversation heads a session left (newest first), followed by the parent's heads it did not continue; plus the
/// model spend and call count recorded for it.
fn session_heads(st: &ooz_store::Store, sid: &str, parent: &[String]) -> (Vec<String>, f64, u64) {
    let mine = st.entries_by(&format!("session:{sid}"));
    let mut continued = std::collections::HashSet::new();
    for r in st.scan(Some(ooz_types::Kind::Entry), None) {
        if let Record::Entry(e) = r
            && let Some(p) = &e.prev
        {
            continued.insert(p.clone());
        }
    }
    let mut heads: Vec<String> = mine
        .iter()
        .filter(|e| !continued.contains(&e.id))
        .map(|e| e.id.clone())
        .collect();
    heads.sort();
    heads.reverse();
    let in_chains: std::collections::HashSet<String> = heads
        .iter()
        .flat_map(|h| st.chain(h).into_iter().map(|e| e.id.clone()))
        .collect();
    for h in parent {
        if !in_chains.contains(h) && !heads.contains(h) {
            heads.push(h.clone());
        }
    }
    let spent = mine
        .iter()
        .filter_map(|e| {
            e.data
                .get("usage")
                .and_then(|u| u.get("cost"))
                .and_then(Value::as_f64)
        })
        .sum();
    let calls = mine
        .iter()
        .filter(|e| e.msg.get("role").and_then(Value::as_str) == Some("assistant"))
        .count() as u64;
    (heads, spent, calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_reads_probes() {
        let mut q = Quiet::default();
        assert!(
            !q.idle("STAY-AWAKE\ncpu  1 0 1 100 0 0 0 0 0 0"),
            "stay-awake keeps it awake"
        );
        assert!(Quiet::default().idle(""), "no /proc/stat: idle");
        let mut q = Quiet::default();
        assert!(
            !q.idle("cpu  100 0 100 1000 0 0 0 0 0 0"),
            "the first probe only sets the baseline"
        );
        assert!(
            !q.idle("cpu  101 0 100 2000 0 0 0 0 0 0"),
            "one quiet interval"
        );
        assert!(
            !q.idle("cpu  900 0 100 2100 0 0 0 0 0 0"),
            "a busy interval starts over"
        );
        assert!(!q.idle("cpu  901 0 100 3100 0 0 0 0 0 0"));
        assert!(
            q.idle("cpu  902 0 100 4100 0 0 0 0 0 0"),
            "two quiet intervals in a row"
        );
        assert!(q.cpu_text().starts_with("CPU 0%"), "{}", q.cpu_text());
    }

    /// The harness's command with the report after it: it ends with the harness's exit code, hands the harness its
    /// stdin and its output, and calls `ooz-bridge exited CODE` by a path relative to the workdir; whatever the
    /// harness's command does (`exit`, `exec`, a comment at its end) and whatever the report does (it fails, it
    /// prints, there is no bridge) changes none of that.
    #[test]
    fn exit_report_keeps_the_harness_as_it_is() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let root = std::env::temp_dir().join(format!("ooz-exit-report-{}", std::process::id()));
        let work = root.join("work/deep");
        std::fs::create_dir_all(&work).unwrap();
        let run = |harness: &str| -> (i32, String, String) {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(with_exit_report(harness, Some("/work/deep")))
                .current_dir(&work)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(b"typed\n").unwrap();
            let o = child.wait_with_output().unwrap();
            (
                o.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            )
        };
        // No bridge in this "machine": the report fails without a word.
        assert_eq!(
            run("echo out; echo err >&2; exit 3"),
            (3, "out\n".into(), "err\n".into())
        );
        // A bridge that notes how it was called, prints and fails.
        let bridge = root.join(BRIDGE_PATH.trim_start_matches('/'));
        std::fs::create_dir_all(bridge.parent().unwrap()).unwrap();
        std::fs::write(
            &bridge,
            "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/calls\"; cat; echo noise; echo noise >&2; exit 9\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let cases = [
            ("exit 3", 3, ""),
            ("true # a comment at the end", 0, ""),
            ("exec sh -c 'exit 7'", 7, ""),
            ("cat; kill -9 $$", 137, "typed\n"),
            ("echo 'it'\\''s quoted' \"$0\"", 0, "it's quoted sh\n"),
            ("cd / && pwd", 0, "/\n"),
        ];
        for (harness, code, out) in cases {
            assert_eq!(
                run(harness),
                (code, out.to_string(), String::new()),
                "{harness}"
            );
        }
        let calls = std::fs::read_to_string(bridge.with_file_name("calls")).unwrap();
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            [
                "exited 3",
                "exited 0",
                "exited 7",
                "exited 137",
                "exited 0",
                "exited 0"
            ],
            "one report per harness, with its exit code"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
