//! Text output: one line per thing, IDs in full (they are what you paste back). `--json` skips all of this.

use serde_json::Value;

fn s<'a>(v: &'a Value, p: &str) -> &'a str {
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
    format!(
        "{}  {:<6} {}  by {}  model {}  harness {}{}{}",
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
        n.pointer("/data/changed")
            .map(|c| format!("  changed {c}"))
            .unwrap_or_default(),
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
    println!("{} {:<7} {}", time(id), kind, what);
}

pub fn records(v: &Value) {
    for r in v.as_array().into_iter().flatten() {
        record_line(r);
    }
}

pub fn show(v: &Value) {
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
    }
    for st in v["sessions_from"].as_array().into_iter().flatten() {
        print!("  started here ");
        record_line(&serde_json::json!({"kind": "session", "rec": st}));
    }
    if v.get("entries").is_some() {
        println!("  entries {}  live {}", v["entries"], v["live"]);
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
        let err = r
            .get("error")
            .and_then(Value::as_str)
            .map(|e| format!("  error: {}", trunc(e, 120)))
            .unwrap_or_default();
        println!(
            "node {}  (session {}: {}, exit {}, {} calls, ${}, {}s, {} entries){err}",
            if s(r, "/node").is_empty() {
                "-"
            } else {
                s(r, "/node")
            },
            s(r, "/session"),
            s(r, "/reason"),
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
        if n.get("id").is_none() {
            println!("node {}  error: {}", s(n, "/node"), s(n, "/error"));
            continue;
        }
        let detail = n
            .pointer("/data/result")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| *k != "score")
                    .map(|(k, v)| format!("{k} {v}"))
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

pub fn sessions(v: &Value) {
    let a = v.as_array().cloned().unwrap_or_default();
    if a.is_empty() {
        println!("no sessions running (ooz ps -a shows all)");
    }
    for x in a {
        println!(
            "{}  {:<9} from {}  machine {}  node {}",
            s(&x, "/start/id"),
            s(&x, "/status"),
            s(&x, "/start/from"),
            trunc(s(&x, "/start/sandbox"), 14),
            if s(&x, "/stop/node").is_empty() {
                "-"
            } else {
                s(&x, "/stop/node")
            }
        );
    }
}

pub fn labels(v: &Value) {
    for (k, n) in v.as_object().into_iter().flatten() {
        println!("{k:<16} {}", n.as_str().unwrap_or("-"));
    }
}
