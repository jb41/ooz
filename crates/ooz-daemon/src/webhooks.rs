//! Webhooks (docs/DECISIONS.md, "Alarm, doorbell, messages"): a URL that rings one agent from anywhere. `POST /v1/hooks/<token>` with the message
//! as its body writes an ordinary message to the agent's label (`by: webhook:<name>`, `via: webhook`), so the doorbell
//! delivers it like any other: at once to an awake agent with a channel, after the merge window to a sleeping one.
//! A person makes one with `ooz webhook create`, an agent for itself with `ooz-bridge webhook create`. The token is
//! shown once; the store keeps only its sha256 (a `webhook` note), and `webhook_rm` notes end them.

use crate::app::{ApiError, ApiResult, App, new_secret, obj};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use ooz_types::{Kind, Note, Record, new_id};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The longest message a webhook takes.
pub const BODY_MAX: usize = 16 * 1024;
/// Calls a webhook takes per minute.
pub const PER_MINUTE: usize = 10;
/// Webhooks an agent may hold that it made itself.
pub const AGENT_MAX: usize = 5;

/// A live webhook, by the sha256 of its token.
#[derive(Clone, Debug)]
pub struct Hook {
    pub id: String,
    pub name: String,
    pub agent: String,
    pub by: String,
    pub expires: Option<DateTime<Utc>>,
    pub calls: Vec<Instant>,
}

fn sha(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Live webhooks at daemon start: `webhook` notes without a `webhook_rm`.
pub fn load(app: &App) {
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let mut hooks = app.hooks.lock().unwrap_or_else(|e| e.into_inner());
    for r in st.scan(Some(Kind::Note), None) {
        let Record::Note(n) = r else { continue };
        match n.kind.as_str() {
            "webhook" => {
                if let Some((k, h)) = from_note(n) {
                    hooks.insert(k, h);
                }
            }
            "webhook_rm" => {
                let id = n.data.get("webhook").and_then(Value::as_str).unwrap_or("");
                hooks.retain(|_, h| h.id != id);
            }
            _ => {}
        }
    }
}

fn from_note(n: &Note) -> Option<(String, Hook)> {
    let s = |k: &str| n.data.get(k).and_then(Value::as_str).map(String::from);
    Some((
        s("token_sha256")?,
        Hook {
            id: n.id.clone(),
            name: s("name")?,
            agent: s("agent")?,
            by: n.by.clone(),
            expires: s("expires")
                .and_then(|e| DateTime::parse_from_rfc3339(&e).ok())
                .map(|e| e.with_timezone(&Utc)),
            calls: Vec::new(),
        },
    ))
}

/// The URL others call: the daemon's public address (`[daemon] public_url` or the tunnel), else its local one.
pub fn base_url(app: &App) -> (String, bool) {
    let (url, _) = app.public_urls();
    let public = !url.starts_with("http://127.0.0.1") && !url.starts_with("http://localhost");
    (url, public)
}

fn view(app: &App, h: &Hook, token: Option<&str>) -> Value {
    let (base, public) = base_url(app);
    let mut v = json!({
        "id": h.id, "name": h.name, "agent": format!("@{}", h.agent), "by": h.by,
        "expires": h.expires.map(crate::alarm::rfc3339),
    });
    if let Some(t) = token {
        v["url"] = json!(format!("{base}/v1/hooks/{t}"));
        v["public"] = json!(public);
    }
    v
}

/// Make a webhook for `agent` (a label). `by` is a person or `session:ID`; an agent may hold `AGENT_MAX` of its own.
pub fn create(
    app: &App,
    agent: &str,
    name: &str,
    expires: Option<&str>,
    why: Option<&str>,
    by: &str,
) -> ApiResult<Value> {
    let agent = agent.trim_start_matches('@');
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return Err(ApiError::invalid(
            "a webhook name is 1-64 letters, digits, '-', '_' or '.'",
        ));
    }
    if app
        .store
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .label(agent)
        .is_none()
    {
        return Err(ApiError::not_found(format!(
            "no agent @{agent}: a webhook rings an agent by its label (`ooz label`)"
        )));
    }
    let expires = match expires {
        Some(e) => Some(
            Utc::now()
                + chrono::Duration::seconds(ooz_types::parse_secs(e).ok_or_else(|| {
                    ApiError::invalid(format!("--expires {e:?}: a duration, e.g. 12h or 30d"))
                })? as i64),
        ),
        None => None,
    };
    let token = new_secret("ooz_w_");
    {
        let mut hooks = app.hooks.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut hooks);
        if hooks.values().any(|h| h.name == name) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "conflict",
                format!(
                    "a webhook named {name} exists (`ooz webhook ls`); pick another name or remove it"
                ),
            ));
        }
        if by.starts_with("session:")
            && hooks
                .values()
                .filter(|h| h.agent == agent && h.by.starts_with("session:"))
                .count()
                >= AGENT_MAX
        {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!(
                    "an agent holds at most {AGENT_MAX} webhooks it made itself; remove one first"
                ),
            ));
        }
    }
    let n = Note {
        id: new_id(),
        by: by.to_string(),
        node: None,
        kind: "webhook".into(),
        data: obj(json!({
            "name": name, "agent": agent, "token_sha256": sha(&token),
            "expires": expires.map(crate::alarm::rfc3339), "why": why,
        })),
    };
    app.append(Record::Note(n.clone()))?;
    let (k, h) = from_note(&n).expect("just written");
    let v = view(app, &h, Some(&token));
    app.hooks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(k, h);
    tracing::info!("webhook {name}: made by {by} for @{agent}");
    Ok(v)
}

fn expire(hooks: &mut HashMap<String, Hook>) {
    let now = Utc::now();
    hooks.retain(|_, h| h.expires.is_none_or(|e| e > now));
}

/// Live webhooks, optionally only an agent's.
pub fn list(app: &App, agent: Option<&str>) -> Value {
    let mut hooks = app.hooks.lock().unwrap_or_else(|e| e.into_inner());
    expire(&mut hooks);
    let mut v: Vec<&Hook> = hooks
        .values()
        .filter(|h| agent.is_none_or(|a| h.agent == a))
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    Value::Array(v.into_iter().map(|h| view(app, h, None)).collect())
}

/// Remove a webhook by name or ID; with `agent`, only one of that agent's.
pub fn remove(app: &App, which: &str, agent: Option<&str>, by: &str) -> ApiResult<Value> {
    let found = {
        let hooks = app.hooks.lock().unwrap_or_else(|e| e.into_inner());
        hooks
            .iter()
            .find(|(_, h)| (h.name == which || h.id == which) && agent.is_none_or(|a| h.agent == a))
            .map(|(k, h)| (k.clone(), h.clone()))
    };
    let (k, h) = found
        .ok_or_else(|| ApiError::not_found(format!("no webhook {which} (`ooz webhook ls`)")))?;
    app.append(Record::Note(Note {
        id: new_id(),
        by: by.to_string(),
        node: None,
        kind: "webhook_rm".into(),
        data: obj(json!({"webhook": h.id, "name": h.name})),
    }))?;
    app.hooks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&k);
    tracing::info!("webhook {}: removed by {by}", h.name);
    Ok(json!({"removed": h.id, "name": h.name}))
}

/// `POST /v1/hooks/<token>`: the body (plain text, or JSON with `text`) becomes a message to the webhook's agent.
pub fn ring(app: &App, token: &str, body: &[u8], json_body: bool) -> ApiResult<Value> {
    let gone = || ApiError::not_found("no such webhook (removed or expired?)");
    let hook = {
        let mut hooks = app.hooks.lock().unwrap_or_else(|e| e.into_inner());
        expire(&mut hooks);
        let h = hooks.get_mut(&sha(token)).ok_or_else(gone)?;
        h.calls.retain(|t| t.elapsed() < Duration::from_secs(60));
        if h.calls.len() >= PER_MINUTE {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                format!("a webhook takes {PER_MINUTE} calls a minute"),
            ));
        }
        h.calls.push(Instant::now());
        h.clone()
    };
    if body.len() > BODY_MAX {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "invalid",
            format!("a webhook message is at most {} KB", BODY_MAX / 1024),
        ));
    }
    let raw = String::from_utf8_lossy(body).into_owned();
    let text = if json_body {
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.get("text").and_then(Value::as_str).map(String::from))
            .unwrap_or(raw)
    } else {
        raw
    };
    if text.trim().is_empty() {
        return Err(ApiError::invalid(
            "an empty message: put the text in the body",
        ));
    }
    let n = Note {
        id: new_id(),
        by: format!("webhook:{}", hook.name),
        node: None,
        kind: "msg".into(),
        data: obj(json!({"to": format!("@{}", hook.agent), "text": text, "via": "webhook"})),
    };
    app.append(Record::Note(n.clone()))?;
    let delivery = crate::doorbell::on_note(app, &n);
    tracing::info!(
        "webhook {}: a message to @{} ({} B)",
        hook.name,
        hook.agent,
        text.len()
    );
    Ok(json!({"id": n.id, "to": format!("@{}", hook.agent), "delivery": delivery}))
}
