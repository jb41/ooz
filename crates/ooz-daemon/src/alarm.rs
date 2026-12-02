//! The alarm (docs/DECISIONS.md, "Alarm, doorbell, messages"). When an agent goes to sleep, the daemon reads the machine's timers (the user
//! crontabs, the harness's own scheduled jobs through its `wake_at` command) and the time the agent asked for (`ooz-bridge sleep --until`), writes a `wake`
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

/// Shell, run from `/` with relative paths (the fake world maps the machine's root there): the machine's UTC offset and
/// the user crontabs (what `crontab -e` writes; /etc/crontab and /etc/cron.d belong to packages and would wake the
/// agent for their hourly jobs). Cheap enough for every quiet check.
pub const TIMERS_SH: &str = "echo '== tz'; date +%z; echo '== cron'; \
     for f in ./var/spool/cron/crontabs/*; do [ -f \"$f\" ] && cat \"$f\"; done; true";

/// The harness's `wake_at` command. A node of the built-in hermes made before `wake_at` existed (0.3.0) has none and
/// no `/opt/ooz/hermes-wake.py` in its machine, so it gets the same script inline: its scheduled jobs keep waking it.
pub fn wake_command(h: &ooz_types::Harness) -> Option<String> {
    if let Some(w) = h.wake_at.as_deref().filter(|w| !w.trim().is_empty()) {
        return Some(w.to_string());
    }
    let hermes = h
        .deliver
        .as_deref()
        .is_some_and(|d| d.contains("/opt/ooz/hermes-deliver.py"));
    hermes.then(|| {
        format!(
            "PY=$(ls -d /root/.hermes/tools/python-*/bin/python3 2>/dev/null | tail -1); \"${{PY:-python3}}\" - <<'OOZ_WAKE'\n{}\nOOZ_WAKE",
            include_str!("../../ooz/src/presets/hermes-wake.py").trim_end()
        )
    })
}

/// [`TIMERS_SH`] with the harness's `wake_at` command (its own scheduled jobs, one `TIME [what]` line each). That one
/// may start a program (OpenClaw's CLI), so it runs only when the agent is about to sleep, not at every quiet check,
/// where its CPU would make the machine look busy.
pub fn timers_sh(wake_at: Option<&str>) -> String {
    match wake_at.filter(|w| !w.trim().is_empty()) {
        // The closing parenthesis on its own line: a command may end with a here-document.
        Some(w) => format!("{TIMERS_SH}; echo '== harness'; ( {w}\n) 2>/dev/null; true"),
        None => TIMERS_SH.to_string(),
    }
}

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

/// The earliest job in a [`timers_sh`] output: the next run of each crontab line after `now`, and each line of the
/// harness's `wake_at` (a job up to 2 minutes overdue counts: the harness may not have run it yet).
pub fn next_job(out: &str, now: DateTime<Utc>) -> Option<Job> {
    let (mut section, mut tz, mut cron, mut harness) = ("", None, Vec::new(), Vec::new());
    for line in out.lines() {
        match line.trim() {
            "== tz" | "== cron" | "== harness" => {
                section = &line.trim()[3..];
                continue;
            }
            _ => {}
        }
        match section {
            "tz" => tz = parse_offset(line.trim()).or(tz),
            "cron" => cron.push(line),
            "harness" => harness.push(line),
            _ => {}
        }
    }
    let tz = tz.unwrap_or_else(|| FixedOffset::east_opt(0).expect("zero offset"));
    let since = now - chrono::Duration::seconds(120);
    let mut jobs: Vec<Job> = cron.iter().filter_map(|l| cron_job(l, tz, now)).collect();
    jobs.extend(
        harness
            .iter()
            .filter_map(|l| harness_job(l, tz))
            .filter(|j| j.at >= since),
    );
    jobs.into_iter().min_by_key(|j| j.at)
}

/// One line of a harness's `wake_at` output: `TIME [what]`, the time in RFC 3339, Unix seconds or milliseconds, or a
/// local time without a zone (the machine's).
fn harness_job(line: &str, tz: FixedOffset) -> Option<Job> {
    let line = line.trim();
    let (time, what) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let at = if !time.is_empty() && time.bytes().all(|b| b.is_ascii_digit()) {
        let n: i64 = time.parse().ok()?;
        if n > 100_000_000_000 {
            DateTime::from_timestamp_millis(n)?
        } else {
            DateTime::from_timestamp(n, 0)?
        }
    } else {
        parse_time(time, tz)?
    };
    let what = what.trim();
    Some(Job {
        at,
        what: if what.is_empty() {
            "a scheduled job of the harness".into()
        } else {
            what.chars().take(80).collect()
        },
    })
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
    wake_at: Option<&str>,
) -> Option<(DateTime<Utc>, String)> {
    let asked = app
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(sid)
        .and_then(|l| l.wake_at);
    let job = match pool
        .exec(sandbox, &timers_sh(wake_at), &json!({}), Some("/"), 30)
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
    let (limits, advance) = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        let advance = a.agent.clone().filter(|l| st.label(l) == Some(node_id));
        (crate::doorbell::limits_of(&st, &node), advance)
    };
    // Something else is waking it, or it is awake: the alarm is not needed.
    let Some(claim) = ops::claim_wake(app, node_id, advance.as_deref()) else {
        app.alarms
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(node_id);
        return Err(crate::app::ApiError::new(
            axum::http::StatusCode::CONFLICT,
            "conflict",
            "the agent is awake already",
        ));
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
        claim: Some(claim),
        rm: false,
    };
    match app.check_proxy_up().await {
        Ok(()) => ops::start_session(app, node, opts)
            .await
            .and_then(ops::Started::running),
        Err(e) => Err(e),
    }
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
                   30 12 * * * /usr/bin/report\n*/15 * * * * sh /root/poll.sh\n== harness\n";
        // */15 in +0100: 11:15 local = 10:15 UTC, before 12:30 local.
        let j = next_job(out, now).unwrap();
        assert_eq!(j.at, t("2026-11-25T10:15:00Z"));
        assert!(j.what.contains("poll.sh"), "{}", j.what);
        let daily = "== tz\n+0000\n== cron\n@daily /bin/rotate\n";
        assert_eq!(next_job(daily, now).unwrap().at, t("2026-11-26T00:00:00Z"));
        assert_eq!(next_job("== tz\n+0000\n== cron\n# nothing\n", now), None);
    }

    #[test]
    fn harness_lines() {
        let now = t("2026-11-25T10:00:00Z");
        let out = "== tz\n+0000\n== cron\n== harness\n\
                   2026-11-25T11:30:00.123456+01:00 Hermes job \"summary\"\n\
                   2026-11-25T09:00:00+00:00 stale\n\
                   1795608000000 OpenClaw job \"brief\"\n\
                   not-a-time ignored\n";
        let j = next_job(out, now).unwrap();
        assert_eq!(j.at, t("2026-11-25T10:30:00.123456Z"));
        assert_eq!(j.what, "Hermes job \"summary\"");
        // Unix milliseconds and seconds.
        let ms = "== harness\n1795608000000 OpenClaw job\n";
        assert_eq!(next_job(ms, now).unwrap().at, t("2026-11-25T12:00:00Z"));
        let secs = "== harness\n1795608000\n";
        let j = next_job(secs, now).unwrap();
        assert_eq!(
            (j.at, j.what.as_str()),
            (t("2026-11-25T12:00:00Z"), "a scheduled job of the harness")
        );
        // A time without a zone is the machine's; a job up to 2 minutes overdue counts.
        assert_eq!(
            next_job("== tz\n-0130\n== harness\n2026-11-25T12:00:00 x\n", now)
                .unwrap()
                .at,
            t("2026-11-25T13:30:00Z")
        );
        assert_eq!(
            next_job("== harness\n2026-11-25T09:59:00Z late\n", now)
                .unwrap()
                .what,
            "late"
        );
        assert_eq!(timers_sh(None), TIMERS_SH);
        // A hermes node from before `wake_at` gets the script inline.
        let mut h: ooz_types::Harness = serde_json::from_value(json!({"command": "x",
            "deliver": "exec python3 /opt/ooz/hermes-deliver.py"}))
        .unwrap();
        assert!(
            wake_command(&h)
                .is_some_and(|w| w.contains("<<'OOZ_WAKE'") && w.contains("next_run_at"))
        );
        h.wake_at = Some("cat /jobs".into());
        assert_eq!(wake_command(&h).as_deref(), Some("cat /jobs"));
        h.deliver = None;
        h.wake_at = None;
        assert_eq!(wake_command(&h), None);
        assert!(
            timers_sh(Some("cat /x")).ends_with("echo '== harness'; ( cat /x\n) 2>/dev/null; true")
        );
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
