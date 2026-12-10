//! Text output: one line per thing, IDs in full (they are what you paste back). `--json` skips all of this.

use serde_json::Value;

pub(crate) fn s<'a>(v: &'a Value, p: &str) -> &'a str {
    v.pointer(p).and_then(Value::as_str).unwrap_or("")
}

/// UTC wall time of a ULID.
fn time(id: &str) -> String {
    match ooz_types::id_millis(id) {
        Some(ms) => {
            let secs = ms / 1000;
            format!(
                "{:02}:{:02}:{:02}",
                (secs / 3600) % 24,
                (secs / 60) % 60,
                secs % 60
            )
        }
        None => "--:--:--".into(),
    }
}

fn trunc(t: &str, n: usize) -> String {
    let one: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n {
        format!("{}…", one.chars().take(n).collect::<String>())
    } else {
        one
    }
}

fn model(n: &Value) -> String {
    let p = s(n, "/model/provider");
    if p.is_empty() {
        s(n, "/model/name").to_string()
    } else {
        format!("{p}/{}", s(n, "/model/name"))
    }
}

pub fn node_line(n: &Value) -> String {
    let parents: Vec<&str> = n["parents"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let changed = n
        .pointer("/data/changed")
        .map(|c| format!("  changed {c}"))
        .unwrap_or_default();
    let asleep = if n["world"]["holds"]
        .as_array()
        .is_some_and(|h| h.iter().any(|x| x == "ram"))
    {
        let wakes = match (n["wakes"].as_str(), n["wakes_in_s"].as_u64()) {
            (Some(at), Some(0)) => format!(", wakes now ({})", wake_time(at)),
            (Some(at), Some(s)) => format!(", wakes in {} ({})", dur(s), wake_time(at)),
            _ => String::new(),
        };
        format!(
            "  {}",
            crate::color::cyan(&format!("asleep: disk+memory{wakes}"))
        )
    } else {
        String::new()
    };
    let disk = match (n["disk"]["state"].as_str(), n["world"].is_null()) {
        (Some("removed"), _) => format!("  {}", crate::color::dim("disk removed")),
        (Some("gone"), _) => format!("  {}", crate::color::red("disk gone at the backend")),
        (_, true) if n["data"]["rm"] == true => {
            format!("  {}", crate::color::dim("no disk (--rm)"))
        }
        (_, true) => format!("  {}", crate::color::dim("no disk")),
        _ => String::new(),
    };
    let internet = if n["world"]["recipe"]["internet"] == false {
        format!("  {}", crate::color::dim("no internet"))
    } else {
        String::new()
    };
    format!(
        "{}  {:<6} {}  by {}  model {}  harness {}{}{changed}{asleep}{disk}{internet}",
        s(n, "/id"),
        s(n, "/op"),
        time(s(n, "/id")),
        s(n, "/by"),
        model(n),
        if s(n, "/harness/name").is_empty() {
            "-"
        } else {
            s(n, "/harness/name")
        },
        if parents.is_empty() {
            String::new()
        } else {
            format!("  from {}", parents.join(","))
        },
    )
}

pub fn node_print(n: &Value) {
    println!("{}", node_line(n));
}

pub fn nodes(v: &Value) {
    for n in v.as_array().into_iter().flatten() {
        println!("{}", node_line(n));
    }
}

pub fn record_line(r: &Value) {
    let kind = s(r, "/kind");
    let rec = &r["rec"];
    let id = s(rec, "/id");
    let what = match kind {
        "node" => node_line(rec),
        "entry" => {
            let role = s(rec, "/msg/role");
            let content = rec.pointer("/msg/content").map(|c| match c {
                Value::String(t) => t.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            });
            let tools: String = rec
                .pointer("/msg/tool_calls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|t| {
                            let args = s(t, "/function/arguments");
                            let shown = serde_json::from_str::<Value>(args)
                                .ok()
                                .and_then(|v| {
                                    v.get("command").and_then(Value::as_str).map(String::from)
                                })
                                .unwrap_or_else(|| args.to_string());
                            format!(" [{}: {}]", s(t, "/function/name"), trunc(&shown, 60))
                        })
                        .collect()
                })
                .unwrap_or_default();
            format!(
                "{id}  {role:<9} {}{tools}  by {}",
                trunc(&content.unwrap_or_default(), 70),
                s(rec, "/by")
            )
        }
        "session" if s(rec, "/kind") == "start" => {
            format!(
                "{id}  start  from {}  machine {}  by {}",
                s(rec, "/from"),
                trunc(s(rec, "/sandbox"), 14),
                s(rec, "/by")
            )
        }
        "session" => format!(
            "{id}  stop   session {}  {}  node {}  exit {}  calls {}  ${}",
            s(rec, "/session"),
            s(rec, "/reason"),
            s(rec, "/node"),
            rec.pointer("/data/exit_code")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            rec.pointer("/data/calls")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            rec.pointer("/data/usd/model")
                .map(|v| v.to_string())
                .unwrap_or_default(),
        ),
        "note" => {
            let k = s(rec, "/kind");
            let body = match k {
                "verdict" => format!(
                    "score {}  judge {}",
                    rec.pointer("/data/score")
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                    s(rec, "/data/judge/name")
                ),
                "msg" => format!(
                    "{} ← {}",
                    s(rec, "/data/to"),
                    trunc(s(rec, "/data/text"), 70)
                ),
                _ => trunc(s(rec, "/data/text"), 70),
            };
            format!(
                "{id}  {k:<7} {body}  by {}  node {}",
                s(rec, "/by"),
                s(rec, "/node")
            )
        }
        "label" => format!(
            "{id}  {} → {}  by {}",
            s(rec, "/label"),
            s(rec, "/node"),
            s(rec, "/by")
        ),
        _ => r.to_string(),
    };
    println!(
        "{} {} {}",
        time(id),
        crate::color::kind(&format!("{kind:<7}")),
        what
    );
}

pub fn records(v: &Value) {
    for r in v.as_array().into_iter().flatten() {
        record_line(r);
    }
}

pub fn show(v: &Value) {
    if s(v, "/record/kind") == "session" && !v["start"].is_null() {
        return show_session(v);
    }
    record_line(&v["record"]);
    for k in ["labels", "children"] {
        if let Some(a) = v[k].as_array().filter(|a| !a.is_empty()) {
            println!(
                "  {k}: {}",
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
    }
    for n in v["notes"].as_array().into_iter().flatten() {
        print!("  ");
        record_line(&serde_json::json!({"kind": "note", "rec": n}));
    }
    if let Some(stop) = v.pointer("/made_by/stop").filter(|x| !x.is_null()) {
        print!("  made by ");
        record_line(&serde_json::json!({"kind": "session", "rec": stop}));
        for l in telemetry_lines(&v["made_by"]["telemetry"]) {
            println!("  {l}");
        }
    }
    for st in v["sessions_from"].as_array().into_iter().flatten() {
        print!("  started here ");
        record_line(&serde_json::json!({"kind": "session", "rec": st}));
    }
}

pub fn history(v: &Value) {
    for e in v.as_array().into_iter().flatten() {
        record_line(&serde_json::json!({"kind": "entry", "rec": e}));
    }
}

/// Session results from `run`, `fork`, `wait`.
pub fn results(v: &Value) {
    for r in v.as_array().into_iter().flatten() {
        if r["status"] == "freeze failed" {
            println!("{}", crate::stuck_line(s(r, "/session"), &r["error"]));
            continue;
        }
        let mut err = r
            .get("error")
            .and_then(Value::as_str)
            .map(|e| format!("  error: {}", trunc(e, 120)))
            .unwrap_or_default();
        if r["outside_pin"] == true {
            err.push_str("  outside pin (ooz show <session>)");
        }
        if let Some(at) = r["wakes"].as_str() {
            err.push_str(&format!("  wakes at {}", wake_time(at)));
        }
        println!(
            "node {}  (session {}: {}, exit {}, {} calls, ${}, {}s, {} entries){err}",
            if s(r, "/node").is_empty() {
                "-"
            } else {
                s(r, "/node")
            },
            s(r, "/session"),
            match (s(r, "/reason"), r["exit_code"].as_i64()) {
                ("exit", Some(0)) => crate::color::green("exit"),
                ("exit", _) => crate::color::red("exit"),
                (reason, _) => crate::color::status(reason),
            },
            r["exit_code"],
            r["calls"],
            r["usd"],
            r["seconds"],
            r["entries"],
        );
    }
}

pub fn verdicts(v: &Value) {
    for n in v.as_array().into_iter().flatten() {
        let detail = n
            .pointer("/data/result")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| *k != "score")
                    // A list the judge reported (e.g. lost games) shows as its length; `ooz show NODE` has it all.
                    .map(|(k, v)| match v.as_array() {
                        Some(a) => format!("{k}: {} (ooz show)", a.len()),
                        None => format!("{k} {v}"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let err = n
            .pointer("/data/error")
            .and_then(Value::as_str)
            .map(|e| format!("  error: {e}"))
            .unwrap_or_default();
        println!(
            "node {}  score {}  {}  (judge {}){err}",
            s(n, "/node"),
            n.pointer("/data/score")
                .map(|v| v.to_string())
                .unwrap_or_default(),
            detail,
            s(n, "/data/judge/name")
        );
    }
}

/// `2026-11-25T16:58:30Z` → `16:58:30` (UTC, like the other times), with the date when it is not today.
fn wake_time(at: &str) -> String {
    let today = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86400)
        .unwrap_or(0);
    let (date, time) = (at.get(..10).unwrap_or(""), at.get(11..19).unwrap_or(at));
    let same_day = ooz_types::days_from_civil(date) == Some(today);
    if same_day {
        time.to_string()
    } else {
        format!("{date} {time}")
    }
}

/// `90` → `1m30s`, `900` → `15m`, `3720` → `1h2m`.
pub fn dur(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m{s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h{m}m"),
    }
}

/// `1234567` → `1.2M`, `45300` → `45k`, `812` → `812`.
fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", (n + 500) / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Milliseconds as seconds with one decimal: `4120` → `4.1s`.
fn secs1(ms: &Value) -> String {
    ms.as_f64()
        .map(|m| format!("{:.1}s", m / 1000.0))
        .unwrap_or_else(|| "-".into())
}

/// The share of a session's time inside model calls, for `ooz ps`: `38%`, `-` before the first call.
fn model_share(t: &Value) -> String {
    match (t["calls"].as_u64(), t["model_share"].as_f64()) {
        (Some(c), Some(sh)) if c > 0 => format!("{:.0}%", sh * 100.0),
        _ => "-".into(),
    }
}

/// Telemetry lines for `ooz show` (session or node): where the time, the tokens and the money went.
fn telemetry_lines(t: &Value) -> Vec<String> {
    let calls = t["calls"].as_u64().unwrap_or(0);
    if t.is_null() || calls == 0 {
        return Vec::new();
    }
    let wall = t["wall_s"].as_u64().unwrap_or(0);
    let share = t["model_share"].as_f64().unwrap_or(0.0) * 100.0;
    let tin = t.pointer("/tokens/in").and_then(Value::as_u64).unwrap_or(0);
    let cached = t
        .pointer("/tokens/cached")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let out = t
        .pointer("/tokens/out")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache = if tin > 0 && cached > 0 {
        format!(
            " ({:.0}% from the cache)",
            cached as f64 * 100.0 / tin as f64
        )
    } else {
        String::new()
    };
    vec![
        format!(
            "  time   {share:.0}% of {} inside {calls} model call{} (median {}, first token {}, slowest {}); longest without a call {}",
            dur(wall),
            if calls == 1 { "" } else { "s" },
            secs1(&t["latency_ms_median"]),
            secs1(&t["ttft_ms_median"]),
            secs1(&t["slowest"]["ms"]),
            dur(t["longest_gap_s"].as_u64().unwrap_or(0)),
        ),
        format!(
            "  tokens {} in{cache}, {} out; ${:.4} an hour",
            count(tin),
            count(out),
            t["usd_per_hour"].as_f64().unwrap_or(0.0)
        ),
    ]
}

/// A session's status: running/starting/stopping while live, else how it ended (`exit 0`, `limit`, `killed`, …).
fn session_status(x: &Value) -> String {
    let stop = &x["stop"];
    if stop.is_null() {
        let status = s(x, "/status");
        return match x["quiet_s"].as_u64() {
            Some(q) if status == "running" && q >= 60 => format!("running, quiet {}", dur(q)),
            _ => status.to_string(),
        };
    }
    match (
        s(stop, "/reason"),
        stop.pointer("/data/exit_code").and_then(Value::as_i64),
    ) {
        ("exit", Some(c)) => format!("exit {c}"),
        (r, _) => r.to_string(),
    }
}

/// `$0.0088 / $0.30`, `15 / 300`, `2m13s / 15m`: what a session used against its limits.
fn usage(x: &Value) -> (String, String, String) {
    let spent = x["spent_usd"].as_f64().unwrap_or(0.0);
    let budget = if x.pointer("/limits/no_budget") == Some(&Value::Bool(true)) {
        "none".to_string()
    } else {
        x.pointer("/limits/budget")
            .and_then(Value::as_f64)
            .map(|b| format!("${b:.2}"))
            .unwrap_or_else(|| "-".into())
    };
    let calls = x["calls"].as_u64().unwrap_or(0);
    let calls_limit = x
        .pointer("/limits/calls")
        .and_then(Value::as_u64)
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".into());
    let time = x["elapsed_s"]
        .as_u64()
        .map(dur)
        .unwrap_or_else(|| "-".into());
    let timeout = x
        .pointer("/limits/timeout_s")
        .and_then(Value::as_u64)
        .map(dur)
        .unwrap_or_else(|| "-".into());
    (
        format!("${spent:.4} / {budget}"),
        format!("{calls} / {calls_limit}"),
        format!("{time} / {timeout}"),
    )
}

/// `ooz ps`: a table like `docker ps`. Running sessions show their machine; `ooz ps -a` adds the node each ended on.
pub fn sessions(v: &Value) {
    let a = v.as_array().cloned().unwrap_or_default();
    if a.is_empty() {
        println!("no sessions running (ooz ps -a shows all)");
        return;
    }
    let ended = a.iter().any(|x| !x["stop"].is_null());
    let rows: Vec<Vec<String>> = a
        .iter()
        .map(|x| {
            let (spent, _, time) = usage(x);
            let mut row = vec![
                s(x, "/start/id").to_string(),
                session_status(x),
                s(x, "/start/from").to_string(),
                spent,
                x["calls"].as_u64().unwrap_or(0).to_string(),
                time,
                model_share(&x["telemetry"]),
                if x["stop"].is_null() {
                    trunc(s(x, "/start/sandbox"), 12)
                } else {
                    "-".into()
                },
            ];
            if ended {
                let node = s(x, "/stop/node");
                row.push(if node.is_empty() {
                    "-".into()
                } else {
                    node.into()
                });
            }
            row
        })
        .collect();
    let mut head = vec![
        "SESSION",
        "STATUS",
        "FROM",
        "SPENT / BUDGET",
        "CALLS",
        "TIME / TIMEOUT",
        "MODEL",
        "MACHINE",
    ];
    if ended {
        head.push("NODE");
    }
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    // Widths come from the plain text; the status column is colored after padding, so colors do not shift columns.
    let line = |cells: Vec<String>, header: bool| {
        let last = cells.len() - 1;
        let out: Vec<String> = cells
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let padded = if i == last {
                    c.clone()
                } else {
                    format!("{c:<0$}", w[i])
                };
                if i == 1 && !header {
                    let pad = padded.len() - c.len();
                    format!("{}{}", crate::color::status(&c), " ".repeat(pad))
                } else {
                    padded
                }
            })
            .collect();
        println!("{}", out.join("  "));
    };
    line(head.into_iter().map(String::from).collect(), true);
    for r in rows {
        line(r, false);
    }
    // Why a session is stuck, which the table has no room for.
    for x in a.iter().filter(|x| x["status"] == "freeze failed") {
        println!(
            "{}",
            crate::stuck_line(s(x, "/start/id"), &x["freeze_error"])
        );
    }
}

/// `ooz show <session>`: status, origin, node, then what it used against its limits.
fn show_session(v: &Value) {
    let id = s(v, "/start/id");
    let mut head = format!(
        "session {id}  {}  from {}",
        crate::color::status(&session_status(v)),
        s(v, "/start/from")
    );
    if v["stop"].is_null() {
        head.push_str(&format!("  machine {}", s(v, "/start/sandbox")));
    } else if !s(v, "/stop/node").is_empty() {
        head.push_str(&format!("  → node {}", s(v, "/stop/node")));
    }
    println!("{head}");
    let (spent, calls, time) = usage(v);
    println!(
        "  spent {spent}   calls {calls}   time {time}   entries {}",
        v["entries"]
    );
    for l in telemetry_lines(&v["telemetry"]) {
        println!("{l}");
    }
    if let Some(served) = v["served_by"].as_object().filter(|m| !m.is_empty()) {
        let hosts: Vec<String> = served.iter().map(|(h, n)| format!("{h} {n}")).collect();
        let pin: Vec<&str> = v["pin"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let note = if v["outside_pin"] == true {
            format!(" (outside the pin {})", pin.join(", "))
        } else {
            String::new()
        };
        println!(
            "  served by {} call{}{note}",
            hosts.join(", "),
            if served.len() == 1 && served.values().next().and_then(Value::as_u64) == Some(1) {
                ""
            } else {
                "s"
            }
        );
    }
    if let Some(e) = v.pointer("/stop/data/error").and_then(Value::as_str) {
        println!("  error: {}", trunc(e, 200));
    }
    if let Some(e) = v["freeze_error"].as_str() {
        println!(
            "  {}: {}; the machine is kept: `ooz stop {id}` tries again",
            crate::color::red("freeze failed"),
            trunc(e, 200)
        );
    }
}

pub fn labels(v: &Value) {
    for (k, n) in v.as_object().into_iter().flatten() {
        println!("{k:<16} {}", n.as_str().unwrap_or("-"));
    }
}

/// `ooz diff --stat`: one line per changed file, like `git diff --name-status`, then the counts.
pub fn diff_stat(v: &Value) {
    let changes = v["changes"].as_array().cloned().unwrap_or_default();
    let mut n = std::collections::BTreeMap::new();
    for c in &changes {
        let st = s(c, "/status");
        let st = match st {
            "A" => crate::color::green(st),
            "D" => crate::color::red(st),
            "M" => crate::color::yellow(st),
            _ => st.to_string(),
        };
        println!("{st}  {}", s(c, "/path"));
        *n.entry(s(c, "/status").to_string()).or_insert(0) += 1;
    }
    if changes.is_empty() {
        println!("no changes under {}", s(v, "/path"));
        return;
    }
    let part = |k: &str, word: &str| n.get(k).map(|c| format!("{c} {word}"));
    let parts: Vec<String> = [
        part("A", "added"),
        part("M", "modified"),
        part("D", "deleted"),
    ]
    .into_iter()
    .flatten()
    .collect();
    println!(
        "{} file{} changed: {}",
        changes.len(),
        if changes.len() == 1 { "" } else { "s" },
        parts.join(", ")
    );
}

/// `ooz provider ls`: one row per provider, like `docker context ls`.
pub fn providers(v: &Value) {
    let rows: Vec<[String; 5]> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let key = match (s(x, "/key_env"), x["key_set"].as_bool() == Some(true)) {
                ("", _) => "-".to_string(),
                (k, true) => format!("✓ {k} ({})", s(x, "/key_from")),
                (k, false) => format!("✗ {k} (missing)"),
            };
            let priced = x["priced_models"].as_u64().unwrap_or(0);
            let cost = match (s(x, "/cost"), priced) {
                ("reported", _) => "reported by the provider".to_string(),
                ("free", _) => "free (local)".to_string(),
                (_, 0) => "none: add [prices]".to_string(),
                (_, n) => format!("[prices] for {n} model{}", if n == 1 { "" } else { "s" }),
            };
            [
                s(x, "/name").to_string(),
                s(x, "/url").to_string(),
                key,
                cost,
                s(x, "/source").to_string(),
            ]
        })
        .collect();
    let head = ["NAME", "URL", "KEY", "COST", "SOURCE"];
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    // Widths come from the plain text; the marks and the warning are colored after padding, so columns stay put.
    let line = |cells: Vec<&str>, header: bool| {
        let last = cells.len() - 1;
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let padded = if i == last {
                    c.to_string()
                } else {
                    format!("{c:<0$}", w[i])
                };
                match (header, i) {
                    (false, 2) if c.starts_with('✓') => {
                        padded.replacen('✓', &crate::color::mark(Some(true)), 1)
                    }
                    (false, 2) if c.starts_with('✗') => {
                        padded.replacen('✗', &crate::color::mark(Some(false)), 1)
                    }
                    (false, 2) if *c == "-" => padded.replacen('-', &crate::color::mark(None), 1),
                    (false, 3) if c.starts_with("none:") => {
                        let pad = padded.len() - c.len();
                        format!("{}{}", crate::color::yellow(c), " ".repeat(pad))
                    }
                    _ => padded,
                }
            })
            .collect();
        println!("{}", parts.join("  "));
    };
    line(head.to_vec(), true);
    for r in &rows {
        line(r.iter().map(String::as_str).collect(), false);
    }
}

/// `ooz rm`: what happened to one node's disk.
pub fn rm_line(r: &Value) {
    let kept: Vec<&str> = r["kept_for"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if r["deleted"] == true {
        println!(
            "removed the disk of {}: snapshot {} deleted at {}",
            s(r, "/node"),
            trunc(s(r, "/snapshot"), 40),
            s(r, "/backend")
        );
    } else {
        println!(
            "removed the disk of {}; snapshot {} stays at {}: {} still use{} it",
            s(r, "/node"),
            trunc(s(r, "/snapshot"), 40),
            s(r, "/backend"),
            kept.join(", "),
            if kept.len() == 1 { "s" } else { "" }
        );
    }
}

/// `ooz prune`: the nodes whose disks go (or went), then what stayed and what failed.
pub fn prune(v: &Value) {
    let nodes = v["nodes"].as_array().cloned().unwrap_or_default();
    let shared = v["kept_shared"].as_array().map_or(0, Vec::len);
    if nodes.is_empty() {
        println!("nothing to prune");
    } else {
        println!(
            "{} the disks of {} node(s), {} snapshot(s):",
            if v["dry_run"] == true {
                "would delete"
            } else {
                "deleted"
            },
            nodes.len(),
            v["snapshots"]
        );
        for n in &nodes {
            println!(
                "  {}  {:>8} old  {}  {}",
                s(n, "/node"),
                dur(n["age_s"].as_u64().unwrap_or(0)),
                s(n, "/backend"),
                trunc(s(n, "/snapshot"), 40)
            );
        }
    }
    if shared > 0 {
        println!("kept {shared} node(s) that share their disk with a node that stays");
    }
    for f in v["failed"].as_array().into_iter().flatten() {
        println!(
            "  {} could not delete {} at {}: {}",
            crate::color::mark(Some(false)),
            trunc(s(f, "/snapshot"), 40),
            s(f, "/backend"),
            trunc(s(f, "/error"), 200)
        );
    }
}

/// `ooz provider test`: one line per call, then the verdict.
pub fn provider_test(v: &Value) {
    println!("{} at {}", s(v, "/model"), s(v, "/url"));
    for (i, c) in v["calls"].as_array().into_iter().flatten().enumerate() {
        let kind = if c["stream"] == true {
            "streamed tool call"
        } else {
            "answer to the tool result"
        };
        if let Some(e) = c.get("error") {
            println!(
                "  {} call {} ({kind}): HTTP {} after {} ms: {}",
                crate::color::mark(Some(false)),
                i + 1,
                c["status"],
                c["ms"],
                trunc(e.as_str().unwrap_or(""), 300)
            );
            continue;
        }
        let cost = match (c["cost"].as_f64(), s(c, "/cost_from")) {
            (Some(x), from) => format!("${x:.6} ({from})"),
            _ => "cost unknown".into(),
        };
        let served = [s(c, "/provider"), s(c, "/model")]
            .iter()
            .filter(|x| !x.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "  {} call {} ({kind}): HTTP {} in {} ms, {} tok in, {} tok out, {} tool call(s), {cost}{}",
            crate::color::mark(Some(true)),
            i + 1,
            c["status"],
            c["ms"],
            c.pointer("/usage/prompt_tokens").unwrap_or(&Value::Null),
            c.pointer("/usage/completion_tokens")
                .unwrap_or(&Value::Null),
            c["tool_calls"],
            if served.is_empty() {
                String::new()
            } else {
                format!(", served by {served}")
            }
        );
    }
    // A missing cost only warns (budgets are not enforced); every other problem fails the test.
    for p in v["problems"].as_array().into_iter().flatten() {
        let p = p.as_str().unwrap_or("");
        let m = if p.starts_with("no cost") {
            crate::color::warn()
        } else {
            crate::color::mark(Some(false))
        };
        println!("  {m} {p}");
    }
    if v["ok"] == true {
        println!("{} ok", crate::color::mark(Some(true)));
    } else {
        println!("{} FAILED", crate::color::mark(Some(false)));
    }
}

/// `ooz backend ls`: one row per backend, like `docker plugin ls`.
/// `ooz harness outdated`.
pub fn outdated(v: &Value) {
    let rows: Vec<Vec<String>> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            vec![
                s(x, "/name").to_string(),
                s(x, "/pinned").to_string(),
                s(x, "/latest").to_string(),
                s(x, "/status").to_string(),
                s(x, "/source").to_string(),
            ]
        })
        .collect();
    let head = ["NAME", "PINNED", "LATEST", "STATUS", "SOURCE"];
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String]| {
        let last = cells.len() - 1;
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == last {
                    c.clone()
                } else {
                    format!("{c:<0$}", w[i])
                }
            })
            .collect();
        println!("{}", parts.join("  "));
    };
    line(&head.map(String::from));
    for r in &rows {
        line(r);
    }
    if rows.iter().any(|r| r[3] != "up to date") {
        println!(
            "another version for this project: [harnesses.NAME] version = \"…\" or --harness NAME@VERSION; test it first: ooz harness test NAME"
        );
    }
}

/// `ooz harness ls`.
pub fn harnesses(v: &Value) {
    let rows: Vec<Vec<String>> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            vec![
                format!(
                    "{}{}",
                    s(x, "/name"),
                    if x["default"] == true { " *" } else { "" }
                ),
                s(x, "/version").to_string(),
                s(x, "/kind").to_string(),
                s(x, "/api").to_string(),
                s(x, "/source").to_string(),
            ]
        })
        .collect();
    let head = ["NAME", "VERSION", "KIND", "API", "SOURCE"];
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String]| {
        let last = cells.len() - 1;
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == last {
                    c.clone()
                } else {
                    format!("{c:<0$}", w[i])
                }
            })
            .collect();
        println!("{}", parts.join("  "));
    };
    line(&head.map(String::from));
    for r in &rows {
        line(r);
    }
    println!(
        "* the default (defaults.harness); `ooz harness test NAME` checks one with real sessions"
    );
}

pub fn backends(v: &Value) {
    let rows: Vec<[String; 4]> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let settings: Vec<&str> = x["settings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            [
                format!(
                    "{}{}",
                    s(x, "/name"),
                    if x["default"] == true { " *" } else { "" }
                ),
                s(x, "/source").to_string(),
                if settings.is_empty() {
                    "-".into()
                } else {
                    settings.join(", ")
                },
                s(x, "/command").to_string(),
            ]
        })
        .collect();
    let head = ["NAME", "SOURCE", "SETTINGS", "PLUGIN"];
    let w: Vec<usize> = (0..head.len())
        .map(|i| {
            rows.iter()
                .map(|r| r[i].chars().count())
                .chain([head[i].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: Vec<&str>| {
        let last = cells.len() - 1;
        let parts: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if i == last {
                    c.to_string()
                } else {
                    format!("{c:<0$}", w[i])
                }
            })
            .collect();
        println!("{}", parts.join("  "));
    };
    line(head.to_vec());
    for r in &rows {
        line(r.iter().map(String::as_str).collect());
    }
    println!("* defaults.backend");
}
