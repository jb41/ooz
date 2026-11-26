//! The alarm (docs/M2.md, step 6). When an agent goes to sleep, the daemon reads the machine's timers (the user
//! crontabs, Hermes's scheduled jobs) and the time the agent asked for (`ooz-bridge sleep --until`), writes a `wake`
//! note on the sleeping node for the earliest, and at that time starts a session from the node: the agent wakes.
//! A job wakes it 90 s early, because cron needs up to a minute after a wake (DECISIONS.md, "RAM freeze on E2B works").

use crate::app::{ApiResult, App, obj};
use crate::ops::{self, SessionOpts};
use crate::plugin::Pool;
use chrono::{DateTime, FixedOffset, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use ooz_types::{Kind, Note, Record, Session, new_id};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

/// How early a job wakes the machine.
pub const LEAD_S: i64 = 90;
/// Tries to wake before giving up (a `wake_failed` note), 30 s apart, then 60 s.
const TRIES: u32 = 3;

/// Shell, run from `/` with relative paths (the fake world maps the machine's root there): the machine's UTC offset,
/// the user crontabs (what `crontab -e` writes; /etc/crontab and /etc/cron.d belong to packages and would wake the
/// agent for their hourly jobs) and Hermes's jobs.
pub const TIMERS_SH: &str = "echo '== tz'; date +%z; echo '== cron'; \
     for f in ./var/spool/cron/crontabs/*; do [ -f \"$f\" ] && cat \"$f\"; done; \
     echo '== hermes'; cat ./root/.hermes/cron/jobs.json 2>/dev/null; true";

/// A pending alarm: the `wake` note on a sleeping node.
#[derive(Clone, Debug)]
pub struct Alarm {
    pub note: String,
    pub at: DateTime<Utc>,
    pub why: String,
    pub agent: Option<String>,
    pub tries: u32,
    pub next_try: DateTime<Utc>,
    pub busy: bool,
}

/// One timer found in the machine.
#[derive(Debug, PartialEq)]
pub struct Job {
    pub at: DateTime<Utc>,
    pub what: String,
}

pub fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The earliest job in a [`TIMERS_SH`] output: the next run of each crontab line after `now`, and each scheduled
/// Hermes job's `next_run_at` (a job up to 2 minutes overdue counts: Hermes may not have run it yet).
pub fn next_job(out: &str, now: DateTime<Utc>) -> Option<Job> {
    let (mut section, mut tz, mut cron, mut hermes) = ("", None, Vec::new(), String::new());
    for line in out.lines() {
        match line.trim() {
            "== tz" | "== cron" | "== hermes" => {
                section = &line.trim()[3..];
                continue;
            }
            _ => {}
        }
        match section {
            "tz" => tz = parse_offset(line.trim()).or(tz),
            "cron" => cron.push(line),
            "hermes" => {
                hermes.push_str(line);
                hermes.push('\n');
            }
            _ => {}
        }
    }
    let tz = tz.unwrap_or_else(|| FixedOffset::east_opt(0).expect("zero offset"));
    let mut jobs: Vec<Job> = cron.iter().filter_map(|l| cron_job(l, tz, now)).collect();
    jobs.extend(hermes_jobs(
        &hermes,
        tz,
        now - chrono::Duration::seconds(120),
    ));
    jobs.into_iter().min_by_key(|j| j.at)
}

/// `date +%z`: `+0100`, `-0530`.
fn parse_offset(s: &str) -> Option<FixedOffset> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if rest.len() != 4 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m): (i32, i32) = (rest[..2].parse().ok()?, rest[2..].parse().ok()?);
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

/// One line of a user crontab: five fields (or `@daily` and the like) and the command.
fn cron_job(line: &str, tz: FixedOffset, now: DateTime<Utc>) -> Option<Job> {
    let line = line.trim();
    let first = line.split_whitespace().next()?;
    if first.starts_with('#') || first.contains('=') || first == "@reboot" {
        return None;
    }
    let pattern = if first.starts_with('@') {
        first.to_string()
    } else {
        let fields: Vec<&str> = line.split_whitespace().take(6).collect();
        if fields.len() < 6 {
            return None;
        }
        fields[..5].join(" ")
    };
    let cron = croner::Cron::from_str(&pattern).ok()?;
    let next = cron
        .find_next_occurrence(&now.with_timezone(&tz), false)
        .ok()?;
    let short: String = line.chars().take(60).collect();
    Some(Job {
        at: next.with_timezone(&Utc),
        what: format!("crontab: {short}"),
    })
}

/// Hermes's `~/.hermes/cron/jobs.json`: `{"jobs": [...]}`, each enabled, scheduled job with its `next_run_at`.
fn hermes_jobs(text: &str, tz: FixedOffset, since: DateTime<Utc>) -> Vec<Job> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let jobs = v.get("jobs").unwrap_or(&v);
    jobs.as_array()
        .into_iter()
        .flatten()
        .filter(|j| {
            j["enabled"] != false
                && !matches!(j["state"].as_str(), Some("paused" | "completed" | "error"))
                && j["paused_at"].is_null()
        })
        .filter_map(|j| {
            let at = parse_time(j["next_run_at"].as_str()?, tz)?;
            let name = j["name"].as_str().or(j["id"].as_str()).unwrap_or("?");
            (at >= since).then(|| Job {
                at,
                what: format!("Hermes job {name:?}"),
            })
        })
        .collect()
}

/// RFC 3339, or a time without a zone in `tz`.
fn parse_time(s: &str, tz: FixedOffset) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
    .and_then(|n| tz.from_local_datetime(&n).single())
    .map(|t| t.with_timezone(&Utc))
}

/// `ooz-bridge sleep --until`: a time (RFC 3339; without a zone it is UTC) or a duration from now (`90m`, `2h`).
pub fn parse_until(s: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let utc = FixedOffset::east_opt(0).expect("zero offset");
    parse_time(s.trim(), utc).or_else(|| {
        ooz_types::parse_secs(s.trim()).map(|secs| now + chrono::Duration::seconds(secs as i64))
    })
}

/// When a sleeping agent wakes: 90 s before the machine's earliest job, or the time it asked for, whichever comes
/// first. Read from the machine just before it freezes; None means no alarm (a message or a person wakes it).
pub async fn next_wake(
    app: &App,
    pool: &Pool,
    sandbox: &str,
    sid: &str,
) -> Option<(DateTime<Utc>, String)> {
    let asked = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .and_then(|l| l.wake_at);
    let job = match pool
        .exec(sandbox, TIMERS_SH, &json!({}), Some("/"), 30)
        .await
    {
        Ok(r) => next_job(&r.stdout, Utc::now()),
        Err(e) => {
            tracing::warn!(
                "session {}: cannot read the machine's timers ({e}); no alarm from them",
                ops::short_id(sid)
            );
            None
        }
    };
    let mut best = asked.map(|t| (t, "the time it asked for".to_string()));
    if let Some(j) = job {
        let at = j.at - chrono::Duration::seconds(LEAD_S);
        if best.as_ref().is_none_or(|(t, _)| at < *t) {
            best = Some((at, format!("{} at {}", j.what, rfc3339(j.at))));
        }
    }
    best
}

/// Write the `wake` note on a sleeping node and queue it.
pub fn set(app: &App, node: &str, at: DateTime<Utc>, why: &str, agent: Option<String>) {
    let note = Note {
        id: new_id(),
        by: "daemon".into(),
        node: Some(node.to_string()),
        kind: "wake".into(),
        data: obj(json!({"at": rfc3339(at), "why": why, "agent": agent})),
    };
    match app.append(Record::Note(note.clone())) {
        Ok(_) => {
            if let Some(a) = from_note(&note) {
                app.alarms
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(node.to_string(), a);
            }
        }
        Err(e) => tracing::error!(
            "alarm: cannot write the wake note of node {node}: {}",
            e.message
        ),
    }
}

/// Pending alarms at daemon start: `wake` notes whose node no session started from yet and that did not fail.
pub fn load(app: &App) {
    let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
    let woken: HashSet<&str> = st
        .scan(Some(Kind::Session), None)
        .filter_map(|r| match r {
            Record::Session(Session::Start { from, .. }) => Some(from.as_str()),
            _ => None,
        })
        .collect();
    let mut alarms = app.alarms.lock().unwrap_or_else(|e| e.into_inner());
    for r in st.scan(Some(Kind::Note), None) {
        let Record::Note(n) = r else { continue };
        let Some(node) = n.node.as_deref() else {
            continue;
        };
        if n.kind != "wake"
            || woken.contains(node)
            || st.notes_of(node).iter().any(|x| x.kind == "wake_failed")
        {
            continue;
        }
        if let Some(a) = from_note(n) {
            alarms.insert(node.to_string(), a);
        }
    }
    if !alarms.is_empty() {
        tracing::info!("alarm: {} sleeping agent(s) to wake", alarms.len());
    }
}

pub fn from_note(n: &Note) -> Option<Alarm> {
    let at = DateTime::parse_from_rfc3339(n.data.get("at")?.as_str()?)
        .ok()?
        .with_timezone(&Utc);
    Some(Alarm {
        note: n.id.clone(),
        at,
        why: n
            .data
            .get("why")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        agent: n
            .data
            .get("agent")
            .and_then(Value::as_str)
            .map(String::from),
        tries: 0,
        next_try: at,
        busy: false,
    })
}

/// The scheduler: every 2 s, wake the agents whose time has come. An alarm missed while the daemon was down rings at
/// once.
pub async fn run(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let now = Utc::now();
        let due: Vec<(String, Alarm)> = {
            let mut alarms = app.alarms.lock().unwrap_or_else(|e| e.into_inner());
            alarms
                .iter_mut()
                .filter(|(_, a)| !a.busy && a.at <= now && a.next_try <= now)
                .map(|(node, a)| {
                    a.busy = true;
                    (node.clone(), a.clone())
                })
                .collect()
        };
        for (node, a) in due {
            let app = app.clone();
            tokio::spawn(async move { ring(app, node, a).await });
        }
    }
}

async fn ring(app: Arc<App>, node: String, a: Alarm) {
    match wake(&app, &node, &a).await {
        Ok(sid) => tracing::info!(
            "alarm: node {node} woke as session {} ({})",
            ops::short_id(&sid),
            a.why
        ),
        Err(e) => {
            let mut alarms = app.alarms.lock().unwrap_or_else(|e| e.into_inner());
            let Some(x) = alarms.get_mut(&node) else {
                return;
            };
            x.busy = false;
            x.tries += 1;
            if x.tries < TRIES {
                x.next_try = Utc::now() + chrono::Duration::seconds(30 * x.tries as i64);
                tracing::warn!(
                    "alarm: cannot wake node {node} ({}); trying again in {}s",
                    e.message,
                    30 * x.tries
                );
                return;
            }
            alarms.remove(&node);
            drop(alarms);
            tracing::error!(
                "alarm: cannot wake node {node} after {TRIES} tries ({}); `ooz run {node}` wakes it by hand",
                e.message
            );
            let _ = app.append(Record::Note(Note {
                id: new_id(),
                by: "daemon".into(),
                node: Some(node.clone()),
                kind: "wake_failed".into(),
                data: obj(json!({"wake": a.note, "error": e.message})),
            }));
        }
    }
}

/// Start a session from the sleeping node, with the limits of the session that put it to sleep. The agent's label
/// moves on only if it still points here.
async fn wake(app: &Arc<App>, node_id: &str, a: &Alarm) -> ApiResult<String> {
    let node = ops::get_node(app, node_id)?;
    // Something else is waking it, or it is awake: the alarm is not needed.
    if !ops::claim_wake(app, node_id) {
        app.alarms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(node_id);
        return Err(crate::app::ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            "the agent is awake already",
        ));
    }
    let (limits, advance) = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        let advance = a.agent.clone().filter(|l| st.label(l) == Some(node_id));
        (crate::doorbell::limits_of(&st, &node), advance)
    };
    let opts = SessionOpts {
        env: Map::new(),
        task: None,
        files: Map::new(),
        stdin: None,
        limits,
        advance,
        why: Some(format!("alarm: {}", a.why)),
        by: "daemon".into(),
        trigger: Some(json!({"kind": "alarm", "wake": a.note, "why": a.why})),
    };
    let res = match app.check_proxy_up().await {
        Ok(()) => ops::start_session(app, node, opts).await,
        Err(e) => Err(e),
    };
    ops::release_wake(app, node_id);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn crontab_lines() {
        let now = t("2026-11-25T10:00:30Z");
        let out = "== tz\n+0100\n== cron\n# DO NOT EDIT THIS FILE\nMAILTO=\"\"\n@reboot /bin/x\n\
                   30 12 * * * /usr/bin/report\n*/15 * * * * sh /root/poll.sh\n== hermes\n";
        // */15 in +0100: 11:15 local = 10:15 UTC, before 12:30 local.
        let j = next_job(out, now).unwrap();
        assert_eq!(j.at, t("2026-11-25T10:15:00Z"));
        assert!(j.what.contains("poll.sh"), "{}", j.what);
        let daily = "== tz\n+0000\n== cron\n@daily /bin/rotate\n";
        assert_eq!(next_job(daily, now).unwrap().at, t("2026-11-26T00:00:00Z"));
        assert_eq!(next_job("== tz\n+0000\n== cron\n# nothing\n", now), None);
    }

    #[test]
    fn hermes_jobs_json() {
        let now = t("2026-11-25T10:00:00Z");
        let jobs = r#"{"jobs": [
            {"name": "paused one", "enabled": false, "next_run_at": "2026-11-25T10:01:00+00:00"},
            {"name": "done", "state": "completed", "next_run_at": "2026-11-25T10:02:00+00:00"},
            {"name": "summary", "state": "scheduled", "next_run_at": "2026-11-25T11:30:00.123456+01:00"},
            {"name": "stale", "state": "scheduled", "next_run_at": "2026-11-25T09:00:00+00:00"},
            {"name": "later", "state": "scheduled", "next_run_at": "2026-11-25T12:00:00"}
        ], "updated_at": "2026-11-25T10:00:00+00:00"}"#;
        let out = format!("== tz\n+0000\n== cron\n== hermes\n{jobs}\n");
        let j = next_job(&out, now).unwrap();
        assert_eq!(j.at, t("2026-11-25T10:30:00.123456Z"));
        assert_eq!(j.what, "Hermes job \"summary\"");
        // A time without a zone is the machine's.
        let one = r#"{"jobs": [{"id": "x1", "next_run_at": "2026-11-25T12:00:00"}]}"#;
        let out = format!("== tz\n-0130\n== hermes\n{one}");
        assert_eq!(next_job(&out, now).unwrap().at, t("2026-11-25T13:30:00Z"));
    }

    #[test]
    fn until_values() {
        let now = t("2026-11-25T10:00:00Z");
        assert_eq!(
            parse_until("2026-11-26T07:00:00Z", now),
            Some(t("2026-11-26T07:00:00Z"))
        );
        assert_eq!(
            parse_until("2026-11-26T07:00", now),
            Some(t("2026-11-26T07:00:00Z"))
        );
        assert_eq!(parse_until("90m", now), Some(t("2026-11-25T11:30:00Z")));
        assert_eq!(parse_until("tomorrow", now), None);
    }
}
