//! The doorbell (docs/DECISIONS.md, "Alarm, doorbell, messages"). A message to an agent (`to` = `@label`) whose harness has a channel (`deliver`)
//! reaches the running harness: the ooz store is the agent's mailbox, so the message waits there whatever the machine
//! does. An awake agent gets it at once; a sleeping one (its label on a node that holds memory) wakes 30 s after the
//! first message, with every message that came meanwhile; a stopped one keeps its messages until someone runs it.
//!
//! The delivery is the same in each case: the daemon starts `ooz-bridge deliver ID…` in the machine, the bridge runs
//! the harness's `deliver` command once per message (text on stdin, `OOZ_MSG_ID`, `OOZ_MSG_FROM`, `OOZ_MSG_THREAD`) and
//! posts its stdout back as the reply: a note to the sender with `re` = the message and `via: channel`. That reply is
//! also the record that the message was handled. Replies through a channel wake no one, so two agents never answer each
//! other forever.

use crate::app::{ApiError, ApiResult, App, Limits, obj};
use crate::ops::{self, SessionOpts};
use ooz_store::Store;
use ooz_types::{Kind, Note, Record, Session, new_id};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a sleeping agent's first message waits for more before the agent wakes.
pub const MERGE_S: u64 = 30;
/// How long the harness may take to answer one message.
pub const PER_MESSAGE_S: u64 = 600;
/// Deliveries (or wakes) of one message before the daemon answers it with an error itself.
const TRIES: u32 = 3;
/// The longest reply kept in a note; the rest is cut.
pub const REPLY_MAX: usize = 64 * 1024;

/// Messages waiting for one agent.
#[derive(Default)]
pub struct Inbox {
    /// Not yet answered, in arrival order.
    pub notes: Vec<String>,
    /// When the oldest waiting message arrived (the merge window counts from here).
    pub since: Option<Instant>,
    pub in_flight: HashSet<String>,
    pub tries: HashMap<String, u32>,
    pub waking: bool,
    pub last_error: Option<String>,
}

/// The agent a message rings: addressed to `@label`, not itself an answer through a channel, and the label's node
/// runs a harness with `deliver`.
pub fn target(st: &Store, n: &Note) -> Option<String> {
    if n.kind != "msg" || n.data.get("via").and_then(Value::as_str) == Some("channel") {
        return None;
    }
    let label = n.data.get("to")?.as_str()?.strip_prefix('@')?;
    let node = st.label(label)?;
    st.node(node)?.harness.deliver.as_ref()?;
    Some(label.to_string())
}

/// After a message is stored: queue it for its agent. Says how it reaches the agent: `channel` (delivered into the
/// running harness, waking it if it sleeps), `inbox` (an agent without a channel reads it with `ooz-bridge inbox`).
pub fn on_note(app: &App, n: &Note) -> Option<&'static str> {
    let label = target(&app.store.lock().unwrap_or_else(|e| e.into_inner()), n);
    match label {
        Some(l) => {
            let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
            let ib = inboxes.entry(l).or_default();
            if !ib.notes.contains(&n.id) {
                ib.notes.push(n.id.clone());
                ib.since.get_or_insert_with(Instant::now);
            }
            Some("channel")
        }
        None => n
            .data
            .get("to")
            .and_then(Value::as_str)
            .filter(|t| t.starts_with('@'))
            .map(|_| "inbox"),
    }
}

/// Messages left unanswered by an earlier run of the daemon: queued again, and a sleeping agent wakes for them at once.
pub fn load(app: &App) {
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let answered: HashSet<String> = st
        .scan(Some(Kind::Note), None)
        .filter_map(|r| match r {
            Record::Note(n) if n.data.get("via").and_then(Value::as_str) == Some("channel") => {
                n.data.get("re").and_then(Value::as_str).map(String::from)
            }
            _ => None,
        })
        .collect();
    let long_ago = Instant::now().checked_sub(Duration::from_secs(MERGE_S));
    let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
    let mut count = 0;
    for r in st.scan(Some(Kind::Note), None) {
        let Record::Note(n) = r else { continue };
        if answered.contains(&n.id) {
            continue;
        }
        if let Some(l) = target(&st, n) {
            let ib = inboxes.entry(l).or_default();
            ib.notes.push(n.id.clone());
            if ib.since.is_none() {
                ib.since = long_ago.or(Some(Instant::now()));
            }
            count += 1;
        }
    }
    if count > 0 {
        tracing::info!("doorbell: {count} message(s) still to deliver");
    }
}

/// The address an answer goes to: the sender's label when an agent with a label sent it, else who sent it.
pub fn reply_address(st: &Store, by: &str) -> String {
    by.strip_prefix("session:")
        .and_then(|sid| st.session_start(sid))
        .and_then(|s| match s {
            Session::Start { data, .. } => data.get("advance").and_then(Value::as_str),
            _ => None,
        })
        .map(|l| format!("@{l}"))
        .unwrap_or_else(|| by.to_string())
}

/// The first message of the `re` chain: one conversation in the harness per thread.
pub fn thread(st: &Store, n: &Note) -> String {
    let mut id = n.id.clone();
    let mut re = n.data.get("re").and_then(Value::as_str).map(String::from);
    for _ in 0..100 {
        match re.and_then(|r| st.note(&r)) {
            Some(p) => {
                id = p.id.clone();
                re = p.data.get("re").and_then(Value::as_str).map(String::from);
            }
            None => break,
        }
    }
    id
}

/// The answer to a message through the channel, if there is one already.
pub fn answer_of<'a>(st: &'a Store, id: &str) -> Option<&'a Note> {
    st.scan(Some(Kind::Note), Some(id)).find_map(|r| match r {
        Record::Note(n)
            if n.data.get("re").and_then(Value::as_str) == Some(id)
                && n.data.get("via").and_then(Value::as_str) == Some("channel") =>
        {
            Some(n)
        }
        _ => None,
    })
}

/// Write the answer to a message (or the error in its place) as a note to its sender.
pub fn answer(app: &App, msg: &Note, by: &str, text: &str, error: bool) -> ApiResult<Note> {
    let to = reply_address(
        &app.store.lock().unwrap_or_else(|e| e.into_inner()),
        &msg.by,
    );
    let mut text = text.trim_end().to_string();
    if text.len() > REPLY_MAX {
        let mut cut = REPLY_MAX;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[… cut: the answer was longer than 64 KB]");
    }
    let mut data = json!({"to": to, "text": text, "re": msg.id, "via": "channel"});
    if error {
        data["error"] = json!(true);
    }
    let n = Note {
        id: new_id(),
        by: by.to_string(),
        node: None,
        kind: "msg".into(),
        data: obj(data),
    };
    app.append(Record::Note(n.clone()))?;
    Ok(n)
}

/// Every second: deliver to awake agents, wake sleeping ones whose merge window has passed.
pub async fn run(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let labels: Vec<String> = app
            .inboxes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, ib)| !ib.waking && ib.notes.iter().any(|n| !ib.in_flight.contains(n)))
            .map(|(l, _)| l.clone())
            .collect();
        for label in labels {
            step(&app, &label);
        }
    }
}

fn step(app: &Arc<App>, label: &str) {
    // An awake agent: deliver once its session runs (a starting or stopping one waits).
    let live = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(_, l)| l.agent.as_deref() == Some(label))
        .map(|(sid, l)| {
            let ready = l.status == "running" && !l.stop_requested && l.pending.is_none();
            (sid.clone(), ready)
        });
    if let Some((sid, ready)) = live {
        if ready {
            let ids = take(app, label);
            if !ids.is_empty() {
                let (app, label) = (app.clone(), label.to_string());
                tokio::spawn(async move { deliver(app, sid, label, ids).await });
            }
        }
        return;
    }
    // Asleep: wake it once the merge window has passed. A stopped agent keeps its messages.
    let node = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        st.label(label).and_then(|n| st.node(n)).cloned()
    };
    let Some(node) = node.filter(ops::holds_ram) else {
        return;
    };
    let due = app
        .inboxes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(label)
        .and_then(|ib| ib.since)
        .is_some_and(|t| t.elapsed() >= Duration::from_secs(MERGE_S));
    if !due {
        return;
    }
    let Some(claim) = ops::claim_wake(app, &node.id, Some(label)) else {
        return;
    };
    let ids = {
        let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
        let ib = inboxes.entry(label.to_string()).or_default();
        ib.waking = true;
        ib.notes.clone()
    };
    let (app, label) = (app.clone(), label.to_string());
    tokio::spawn(async move { wake(app, label, node, ids, claim).await });
}

/// The waiting messages not yet being delivered, marked as in flight.
fn take(app: &App, label: &str) -> Vec<String> {
    let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ib) = inboxes.get_mut(label) else {
        return Vec::new();
    };
    let ids: Vec<String> = ib
        .notes
        .iter()
        .filter(|n| !ib.in_flight.contains(*n))
        .cloned()
        .collect();
    ib.in_flight.extend(ids.iter().cloned());
    ids
}

async fn wake(
    app: Arc<App>,
    label: String,
    node: ooz_types::Node,
    ids: Vec<String>,
    claim: ops::Claim,
) {
    let limits = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        limits_of(&st, &node)
    };
    let opts = SessionOpts {
        env: Map::new(),
        task: None,
        files: Map::new(),
        stdin: None,
        limits,
        advance: Some(label.clone()),
        why: Some(format!("{} message(s) to @{label}", ids.len())),
        by: "daemon".into(),
        trigger: Some(json!({"kind": "msg", "notes": ids})),
        claim: Some(claim),
        rm: false,
    };
    let res = match app.check_proxy_up().await {
        Ok(()) => ops::start_session(&app, node.clone(), opts)
            .await
            .and_then(ops::Started::running),
        Err(e) => Err(e),
    };
    match res {
        Ok(sid) => {
            tracing::info!(
                "doorbell: @{label} woke as session {} for {} message(s)",
                ops::short_id(&sid),
                ids.len()
            );
            if let Some(ib) = app
                .inboxes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&label)
            {
                ib.waking = false;
            }
        }
        Err(e) => {
            tracing::warn!("doorbell: cannot wake @{label}: {}", e.message);
            failed(
                &app,
                &label,
                &ids,
                &format!("could not wake @{label}: {}", e.message),
            );
            if let Some(ib) = app
                .inboxes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_mut(&label)
            {
                ib.waking = false;
                // Try again after another window, not at once.
                ib.since = Some(Instant::now());
            }
        }
    }
}

/// The limits of the session that put the node to sleep (its woken session gets the same).
pub fn limits_of(st: &Store, node: &ooz_types::Node) -> Limits {
    node.by
        .strip_prefix("session:")
        .and_then(|s| st.session_start(s))
        .and_then(|s| match s {
            Session::Start { data, .. } => data.get("limits").cloned(),
            _ => None,
        })
        .and_then(|l| serde_json::from_value::<Limits>(l).ok())
        .unwrap_or_default()
}

/// Run `ooz-bridge deliver` in the agent's machine and wait for it; then requeue what got no answer.
async fn deliver(app: Arc<App>, sid: String, label: String, ids: Vec<String>) {
    let sl = ops::short_id(&sid);
    let res = run_bridge(&app, &sid, &ids).await;
    if let Some(l) = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_mut(&sid)
    {
        l.delivering = l.delivering.saturating_sub(1);
        l.last_activity = Instant::now();
    }
    let err = match &res {
        Ok(()) => None,
        Err(e) => {
            tracing::warn!("session {sl}: delivering to @{label}: {e}");
            Some(e.clone())
        }
    };
    let answered: HashSet<String> = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        ids.iter()
            .filter(|id| answer_of(&st, id).is_some())
            .cloned()
            .collect()
    };
    let mut give_up = Vec::new();
    {
        let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
        let ib = inboxes.entry(label.clone()).or_default();
        for id in &ids {
            ib.in_flight.remove(id);
            if answered.contains(id) {
                ib.notes.retain(|n| n != id);
                ib.tries.remove(id);
                continue;
            }
            let t = ib.tries.entry(id.clone()).or_default();
            *t += 1;
            if *t >= TRIES {
                give_up.push(id.clone());
            }
        }
        if err.is_some() {
            ib.last_error = err.clone();
        }
        // Nothing waits any more: the next message to a sleeping agent opens a new merge window.
        if ib.notes.is_empty() {
            ib.since = None;
        }
        let why = ib.last_error.clone();
        drop(inboxes);
        if !give_up.is_empty() {
            failed_now(
                &app,
                &label,
                &give_up,
                &format!(
                    "@{label} did not answer after {TRIES} tries{}",
                    why.map(|w| format!(" ({w})")).unwrap_or_default()
                ),
            );
        }
    }
    if !answered.is_empty() {
        tracing::info!(
            "session {sl}: {} message(s) to @{label} answered through its channel",
            answered.len()
        );
    }
}

async fn run_bridge(app: &Arc<App>, sid: &str, ids: &[String]) -> Result<(), String> {
    let (sandbox, node_id, token, backend) = {
        let mut live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live.get_mut(sid).ok_or("the session ended")?;
        l.delivering += 1;
        (
            l.sandbox.clone(),
            l.node.clone(),
            l.token.clone(),
            l.backend.clone(),
        )
    };
    let node = ops::get_node(app, &node_id).map_err(|e| e.message)?;
    let pool = app.pool(&backend).map_err(|e| e.message)?;
    let workdir = node
        .harness
        .workdir
        .clone()
        .or_else(|| {
            node.world
                .as_ref()
                .and_then(|w| w.recipe.get("workdir"))
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_else(|| "/".into());
    // Relative to the workdir, like the quiet probe: the same command works in worlds that map the machine's root.
    let up = "../".repeat(workdir.split('/').filter(|c| !c.is_empty()).count());
    let cmd = format!("{up}opt/ooz/bin/ooz-bridge deliver {}", ids.join(" "));
    let (daemon_url, _) = app.machine_urls(&backend).await.map_err(|e| e.message)?;
    let env = json!({"OOZ_URL": daemon_url, "OOZ_SESSION_TOKEN": token});
    let proc = pool
        .spawn(&sandbox, &cmd, &env, Some(&workdir), None)
        .await
        .map_err(|e| format!("cannot start ooz-bridge deliver: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(PER_MESSAGE_S * ids.len() as u64 + 60);
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        match pool.proc_status(&sandbox, &proc).await {
            Ok(Some(0)) => return Ok(()),
            Ok(Some(code)) => {
                let err = pool
                    .proc_output(&sandbox, &proc)
                    .await
                    .map(|(_, e)| e)
                    .unwrap_or_default();
                let last = err.trim().lines().last().unwrap_or("").to_string();
                return Err(format!("ooz-bridge deliver exited {code}: {last}"));
            }
            Ok(None) if Instant::now() < deadline => {}
            Ok(None) => return Err("ooz-bridge deliver took too long".into()),
            // The machine went to sleep or away: what got no answer is delivered at the next wake.
            Err(e) => return Err(format!("lost the delivery: {e}")),
        }
    }
}

/// A wake that failed: count a try for each message; answer with an error the ones out of tries.
fn failed(app: &App, label: &str, ids: &[String], why: &str) {
    let out: Vec<String> = {
        let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
        let ib = inboxes.entry(label.to_string()).or_default();
        ib.last_error = Some(why.to_string());
        ids.iter()
            .filter(|id| {
                let t = ib.tries.entry((*id).clone()).or_default();
                *t += 1;
                *t >= TRIES
            })
            .cloned()
            .collect()
    };
    if !out.is_empty() {
        failed_now(app, label, &out, why);
    }
}

/// Give up on these messages: an error answer to each sender, and out of the queue.
fn failed_now(app: &App, label: &str, ids: &[String], why: &str) {
    for id in ids {
        let msg = app
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note(id)
            .cloned();
        if let Some(m) = msg {
            let _ = answer(app, &m, "daemon", &format!("not delivered: {why}"), true);
        }
    }
    let mut inboxes = app.inboxes.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ib) = inboxes.get_mut(label) {
        ib.notes.retain(|n| !ids.contains(n));
        for id in ids {
            ib.tries.remove(id);
            ib.in_flight.remove(id);
        }
        if ib.notes.is_empty() {
            ib.since = None;
        }
    }
    tracing::warn!(
        "doorbell: gave up on {} message(s) to @{label}: {why}",
        ids.len()
    );
}

/// For `GET /v1/bridge/deliver`: the session's agent may read only messages to itself.
pub fn messages_for(app: &App, sid: &str, ids: &[&str]) -> ApiResult<Value> {
    let (agent, node_id) = {
        let live = app.live.lock().unwrap_or_else(|e| e.into_inner());
        let l = live.get(sid).ok_or_else(ApiError::unauthorized)?;
        (l.agent.clone(), l.node.clone())
    };
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let command = st
        .node(&node_id)
        .and_then(|n| n.harness.deliver.clone())
        .ok_or_else(|| ApiError::invalid("this session's harness has no `deliver` command"))?;
    let to = agent.map(|a| format!("@{a}"));
    let mut msgs = Vec::new();
    for id in ids {
        let n = st
            .note(id)
            .filter(|n| n.kind == "msg")
            .ok_or_else(|| ApiError::not_found(format!("no message {id}")))?;
        if to.is_none() || n.data.get("to").and_then(Value::as_str) != to.as_deref() {
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "forbidden",
                format!("message {id} is not to this agent"),
            ));
        }
        msgs.push(json!({
            "id": n.id,
            "from": reply_address(&st, &n.by),
            "thread": thread(&st, n),
            "text": n.data.get("text").and_then(Value::as_str).unwrap_or(""),
        }));
    }
    Ok(json!({"command": command, "timeout_s": PER_MESSAGE_S, "messages": msgs}))
}
