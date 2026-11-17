//! `--pretty` output: one line per thing, IDs in full (they are what you paste back).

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

pub fn node_line(n: &Value) -> String {
    let op = s(n, "/op");
    let parents: Vec<&str> = n["parents"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    format!(
        "{} {:<6} {}  by {}  model {}  conv {}  {}{}",
        s(n, "/id"),
        op,
        time(s(n, "/id")),
        s(n, "/by"),
        s(n, "/model/name"),
        n["history"].as_array().map(Vec::len).unwrap_or(0),
        if parents.is_empty() {
            String::new()
        } else {
            format!("from {}", parents.join(","))
        },
        n.pointer("/data/changed")
            .map(|c| format!("  changed {c}"))
            .unwrap_or_default(),
    )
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
                other => other.to_string(),
            });
            let tools = rec
                .pointer("/msg/tool_calls")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .map(|t| {
                            let args = t
                                .pointer("/function/arguments")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let shown = serde_json::from_str::<Value>(args)
                                .ok()
                                .and_then(|v| {
                                    v.get("command").and_then(Value::as_str).map(String::from)
                                })
                                .unwrap_or_else(|| args.to_string());
                            format!(" [{}: {}]", s(t, "/function/name"), trunc(&shown, 60))
                        })
                        .collect::<String>()
                })
                .unwrap_or_default();
            format!(
                "{id} {role:<9} {}{tools}  by {}",
                trunc(&content.unwrap_or_default(), 70),
                s(rec, "/by")
            )
        }
        "session" => {
            if s(rec, "/kind") == "start" {
                format!(
                    "{id} start  from {}  sandbox {}  by {}",
                    s(rec, "/from"),
                    trunc(s(rec, "/sandbox"), 14),
                    s(rec, "/by")
                )
            } else {
                format!(
                    "{id} stop   session {}  {}  node {}  exit {}  calls {}  ${}",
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
                )
            }
        }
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
                _ => trunc(&rec["data"].to_string(), 70),
            };
            format!(
                "{id} {k:<7} {}  by {}  node {}",
                body,
                s(rec, "/by"),
                s(rec, "/node")
            )
        }
        "label" => format!(
            "{id} {} → {}  by {}",
            s(rec, "/label"),
            s(rec, "/node"),
            s(rec, "/by")
        ),
        _ => r.to_string(),
    };
    println!("{} {:<7} {}", time(id), kind, what);
}

pub fn print(kind: &str, v: &Value) {
    match kind {
        "node" => println!("{}", node_line(v)),
        "nodes" => {
            for n in v.as_array().into_iter().flatten() {
                println!("{}", node_line(n));
            }
        }
        "records" => {
            for r in v.as_array().into_iter().flatten() {
                record_line(r);
            }
        }
        "show" => {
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
        "history" => {
            for e in v.as_array().into_iter().flatten() {
                record_line(&serde_json::json!({"kind": "entry", "rec": e}));
            }
        }
        "stops" => {
            for st in v.as_array().into_iter().flatten() {
                println!(
                    "{}  {}  node {}  exit {}  calls {}  usd {}  entries {}{}",
                    s(st, "/session"),
                    s(st, "/reason"),
                    s(st, "/node"),
                    st["exit_code"],
                    st["calls"],
                    st.pointer("/usd/model")
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                    st["entries"],
                    st.get("error")
                        .filter(|e| !e.is_null())
                        .map(|e| format!("  error {e}"))
                        .unwrap_or_default(),
                );
            }
        }
        "notes" => {
            for n in v.as_array().into_iter().flatten() {
                if n.get("error").is_some() && n.get("id").is_none() {
                    println!("error: {}", n["error"]);
                } else {
                    record_line(&serde_json::json!({"kind": "note", "rec": n}));
                }
            }
        }
        "sessions" => {
            for x in v.as_array().into_iter().flatten() {
                println!(
                    "{} {:<9} from {}  node {}",
                    s(x, "/start/id"),
                    s(x, "/status"),
                    s(x, "/start/from"),
                    s(x, "/stop/node")
                );
            }
        }
        "labels" => {
            for (k, n) in v.as_object().into_iter().flatten() {
                println!("{k:<16} {}", n.as_str().unwrap_or("-"));
            }
        }
        "label" => record_line(&serde_json::json!({"kind": "label", "rec": v})),
        _ => println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()),
    }
}
