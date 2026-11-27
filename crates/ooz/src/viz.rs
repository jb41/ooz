//! `ooz viz`: the explorer page built from the real store. One self-contained HTML file: every record, blob previews,
//! steps grouped from the record order, a git-graph style layout of nodes.

use crate::Client;
use anyhow::Result;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const TEMPLATE: &str = include_str!("viz.html");
const PREVIEW: usize = 6000;

struct Ctx {
    alias: HashMap<String, String>,
}

impl Ctx {
    fn a(&self, id: &str) -> String {
        self.alias
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.chars().take(8).collect())
    }
    fn by(&self, by: &str) -> String {
        match by.strip_prefix("session:") {
            Some(s) => self.a(s),
            None => by.to_string(),
        }
    }
}

fn s<'a>(v: &'a Value, p: &str) -> &'a str {
    v.pointer(p).and_then(Value::as_str).unwrap_or("")
}

fn short(t: &str, n: usize) -> String {
    let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > n {
        format!("{}…", one.chars().take(n).collect::<String>())
    } else {
        one
    }
}

/// Every `blob:sha256:<hex>` string inside a value: 64 hex characters, as `ooz cat` wants (other text that starts the
/// same, e.g. in an agent's message, is not a blob).
fn blob_refs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(x) => {
            if let Some(h) = x.strip_prefix("blob:sha256:")
                && crate::is_sha256(h)
            {
                out.push(h.to_string());
            }
        }
        Value::Array(a) => a.iter().for_each(|x| blob_refs(x, out)),
        Value::Object(o) => o.values().for_each(|x| blob_refs(x, out)),
        _ => {}
    }
}

fn describe(c: &Ctx, kind: &str, rec: &Value) -> String {
    match kind {
        "node" => match s(rec, "/op") {
            "create" => format!(
                "{} builds a world from the recipe ({}: {}) and installs harness {}; the frozen disk is node {}.",
                s(rec, "/by"),
                s(rec, "/world/backend"),
                rec.pointer("/world/recipe/image")
                    .or(rec.pointer("/world/recipe/template"))
                    .and_then(Value::as_str)
                    .unwrap_or("?"),
                s(rec, "/harness/source"),
                c.a(s(rec, "/id"))
            ),
            "fork" => format!(
                "Fork of {} with {} swapped (model {}): new node {}, nothing ran.",
                c.a(s(rec, "/parents/0")),
                rec.pointer("/data/changed")
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                s(rec, "/model/name"),
                c.a(s(rec, "/id"))
            ),
            _ if rec.pointer("/data/live_fork") == Some(&Value::Bool(true)) => format!(
                "Session {} copies itself while it runs on: node {} holds its disk and memory at that moment.",
                c.by(s(rec, "/by")),
                c.a(s(rec, "/id"))
            ),
            _ if rec
                .pointer("/world/holds")
                .and_then(Value::as_array)
                .is_some_and(|h| h.iter().any(|x| x == "ram")) =>
            {
                format!(
                    "Session {} goes to sleep: node {} holds its disk and memory, the harness process stopped where it was.",
                    c.by(s(rec, "/by")),
                    c.a(s(rec, "/id"))
                )
            }
            _ => format!(
                "Session {} writes node {}: the disk snapshot taken after the harness exited.",
                c.by(s(rec, "/by")),
                c.a(s(rec, "/id"))
            ),
        },
        "session" if s(rec, "/kind") == "start" => {
            let t = &rec["data"]["trigger"];
            let how = match t["kind"].as_str() {
                Some("alarm") => format!(
                    " Woken by its alarm ({}).",
                    short(t["why"].as_str().unwrap_or(""), 100)
                ),
                Some("msg") => format!(
                    " Woken by {} message(s).",
                    t["notes"].as_array().map(Vec::len).unwrap_or(0)
                ),
                Some("fork") => format!(
                    " Copy {} of {} of session {}, the same process.",
                    t["index"],
                    t["of"],
                    c.a(t["parent"].as_str().unwrap_or(""))
                ),
                Some(_) if rec["data"]["resume"] == true => {
                    " The harness process goes on where it stopped.".into()
                }
                _ => String::new(),
            };
            format!(
                "Session {} starts from node {}: machine {} restored from the snapshot, with a session token.{how}",
                c.a(s(rec, "/id")),
                c.a(s(rec, "/from")),
                short(s(rec, "/sandbox"), 14)
            )
        }
        "session" => {
            let d = &rec["data"];
            let mut t = format!(
                "Session {} ends: {} (exit {}, {} model calls, ${}).",
                c.a(s(rec, "/session")),
                s(rec, "/reason"),
                d["exit_code"],
                d["calls"],
                d.pointer("/usd/model")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            );
            if let Some(e) = d.get("error").and_then(Value::as_str) {
                t.push_str(&format!(" Error: {}.", short(e, 120)));
            }
            t
        }
        "note" => match s(rec, "/kind") {
            "verdict" => format!(
                "Judge {} scores {}: {}.",
                s(rec, "/data/judge/name"),
                c.a(s(rec, "/node")),
                rec.pointer("/data/score")
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            ),
            "msg" if s(rec, "/data/via") == "channel" => format!(
                "{} answers {} through its harness's channel: \"{}\".",
                c.by(s(rec, "/by")),
                s(rec, "/data/to"),
                short(s(rec, "/data/text"), 160)
            ),
            "msg" => format!(
                "{} writes to {}: \"{}\".",
                c.by(s(rec, "/by")),
                s(rec, "/data/to"),
                short(s(rec, "/data/text"), 160)
            ),
            "wake" => format!(
                "The daemon sets an alarm for sleeping node {} at {} ({}).",
                c.a(s(rec, "/node")),
                s(rec, "/data/at"),
                short(s(rec, "/data/why"), 100)
            ),
            "webhook" => format!(
                "{} makes webhook {}, a URL that rings @{}.",
                c.by(s(rec, "/by")),
                s(rec, "/data/name"),
                s(rec, "/data/agent")
            ),
            "webhook_rm" => format!(
                "{} removes webhook {}.",
                c.by(s(rec, "/by")),
                s(rec, "/data/name")
            ),
            k => format!("{} adds a {k} note.", c.by(s(rec, "/by"))),
        },
        "label" => format!(
            "{} moves label {} to {}.",
            c.by(s(rec, "/by")),
            s(rec, "/label"),
            c.a(s(rec, "/node"))
        ),
        _ => String::new(),
    }
}

pub async fn write(c: &Client, out: &Path) -> Result<PathBuf> {
    let records = c.get("/v1/records").await?;
    let records = records.as_array().cloned().unwrap_or_default();
    // Aliases in record order.
    let mut alias = HashMap::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut hues: Map<String, Value> = Map::new();
    for r in &records {
        let kind = s(r, "/kind");
        let rec = &r["rec"];
        let id = s(rec, "/id").to_string();
        let (prefix, start) = match kind {
            "node" => ("N", 0),
            "entry" => ("e", 1),
            "note" => ("n", 1),
            "label" => ("l", 1),
            "session" if s(rec, "/kind") == "start" => ("S", 1),
            "session" => {
                let sa = alias
                    .get(s(rec, "/session"))
                    .cloned()
                    .unwrap_or_else(|| "S?".into());
                alias.insert(id, format!("{sa}·stop"));
                continue;
            }
            _ => continue,
        };
        let n = counts.entry(prefix).or_insert(start);
        let a = format!("{prefix}{n}");
        if prefix == "S" {
            hues.insert(a.clone(), json!((*n as u64 * 67 + 28) % 360));
        }
        *n += 1;
        alias.insert(id, a);
    }
    let ctx = Ctx { alias };

    // Steps: each non-entry record opens a step, except a stop that follows its session's node (one moment) and
    // a label moved by that session right after; consecutive entries of one session form one step.
    let mut recs: Vec<Value> = Vec::new();
    let mut steps: Vec<Value> = Vec::new();
    let mut last: Option<(String, String)> = None; // (kind of step, by)
    let mut entry_count = 0usize;
    for r in &records {
        let kind = s(r, "/kind");
        let rec = &r["rec"];
        let by = match kind {
            "session" => s(rec, "/by").to_string(),
            _ => s(rec, "/by").to_string(),
        };
        let joins = match (kind, last.as_ref()) {
            ("entry", Some((k, b))) => k == "entries" && *b == by,
            ("session", Some((k, b))) if s(rec, "/kind") == "stop" => {
                k == "play" && *b == format!("session:{}", s(rec, "/session"))
            }
            ("label", Some((k, b))) => k == "play" && *b == by,
            _ => false,
        };
        if !joins {
            let text = if kind == "entry" {
                String::new()
            } else {
                describe(&ctx, kind, rec)
            };
            steps.push(json!({"actor": by, "text": text}));
            entry_count = 0;
            let step_kind = match kind {
                "entry" => "entries",
                "node" if s(rec, "/op") == "play" => "play",
                _ => kind,
            };
            last = Some((step_kind.to_string(), by.clone()));
        }
        if kind == "entry" {
            entry_count += 1;
            let st = steps.last_mut().expect("step");
            st["text"] = json!(format!(
                "{} talks to the model through ooz-proxy: {} {} in the store.",
                ctx.by(&by),
                entry_count,
                if entry_count == 1 {
                    "new entry"
                } else {
                    "new entries"
                }
            ));
        } else if joins {
            let st = steps.last_mut().expect("step");
            let extra = describe(&ctx, kind, rec);
            let t = format!("{} {}", st["text"].as_str().unwrap_or(""), extra);
            st["text"] = json!(t);
        }
        recs.push(
            json!({"type": kind, "alias": ctx.a(s(rec, "/id")), "step": steps.len(), "rec": rec}),
        );
    }

    // Blobs referenced by records, with previews of text content.
    let mut seen: Vec<String> = Vec::new();
    let mut blob_step: HashMap<String, (usize, String)> = HashMap::new();
    for r in &recs {
        let mut refs = Vec::new();
        blob_refs(&r["rec"], &mut refs);
        for h in refs {
            if !blob_step.contains_key(&h) {
                let title = blob_title(&ctx, r, &h);
                blob_step.insert(h.clone(), (r["step"].as_u64().unwrap_or(1) as usize, title));
                seen.push(h);
            }
        }
    }
    let mut shown = 0;
    for h in &seen {
        let resp = c
            .http
            .get(format!("{}/v1/blobs/{h}", c.url))
            .bearer_auth(&c.key)
            .send()
            .await?;
        // A blob the store does not have is left out, not shown with the daemon's error as its content.
        if !resp.status().is_success() {
            continue;
        }
        let bytes = resp.bytes().await?;
        shown += 1;
        let (step, title) = blob_step[h].clone();
        let (text, typ) = match std::str::from_utf8(&bytes) {
            Ok(t) => {
                let typ = if t.trim_start().starts_with(['{', '[']) {
                    "application/json"
                } else {
                    "text/plain"
                };
                let mut p: String = t.chars().take(PREVIEW).collect();
                if t.len() > p.len() {
                    p.push_str(&format!("\n… ({} more bytes)", t.len() - p.len()));
                }
                (Some(p), typ)
            }
            Err(_) => (None, "application/octet-stream"),
        };
        recs.push(json!({
            "type": "blob", "alias": format!("b{shown}"), "step": step, "title": title, "text": text,
            "rec": {"sha256": h, "path": format!("blobs/{}/{h}", &h[..2]), "size": bytes.len(), "type": typ},
        }));
    }

    // Layout: depth = column; leaves take rows in order, a parent sits on its first child's row.
    let nodes: Vec<&Value> = recs.iter().filter(|r| r["type"] == "node").collect();
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots = Vec::new();
    for n in &nodes {
        let id = s(&n["rec"], "/id").to_string();
        match n["rec"]["parents"].get(0).and_then(Value::as_str) {
            Some(p) => children.entry(p.to_string()).or_default().push(id),
            None => roots.push(id),
        }
    }
    let mut pos: HashMap<String, (usize, usize)> = HashMap::new();
    let mut next_row = 0usize;
    fn place(
        id: &str,
        depth: usize,
        children: &HashMap<String, Vec<String>>,
        pos: &mut HashMap<String, (usize, usize)>,
        next_row: &mut usize,
    ) -> usize {
        let kids = children.get(id).cloned().unwrap_or_default();
        let row = if kids.is_empty() {
            let r = *next_row;
            *next_row += 1;
            r
        } else {
            let mut first = None;
            for k in &kids {
                let r = place(k, depth + 1, children, pos, next_row);
                first.get_or_insert(r);
            }
            first.unwrap_or(0)
        };
        pos.insert(id.to_string(), (depth, row));
        row
    }
    for r in &roots {
        place(r, 0, &children, &mut pos, &mut next_row);
    }
    let mut pos_alias = Map::new();
    let (mut max_col, mut max_row) = (0, 0);
    for (id, (x, y)) in &pos {
        pos_alias.insert(ctx.a(id), json!([x, y]));
        max_col = max_col.max(*x);
        max_row = max_row.max(*y);
    }

    let counts_txt: Vec<String> = [
        ("node", "nodes"),
        ("entry", "entries"),
        ("session", "session records"),
        ("note", "notes"),
        ("label", "label moves"),
        ("blob", "blobs"),
    ]
    .iter()
    .map(|(k, pl)| format!("{} {pl}", recs.iter().filter(|r| r["type"] == *k).count()))
    .collect();
    let store = ooz_types::local::find_store()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let data = json!({
        "recs": recs, "steps": steps, "pos": pos_alias, "lanes": [], "hues": hues,
        "maxCol": max_col, "maxRow": max_row,
        "meta": {
            "summary": format!("{}. Steps follow the record order; click nodes, entries and any ID.", counts_txt.join(", ")),
            "footer": format!("Generated by ooz viz from {} ({}). Blob previews are cut at {} characters.", store, c.url, PREVIEW),
        },
    });
    let html = TEMPLATE.replace(
        "__DATA__",
        &serde_json::to_string(&data)?.replace("</", "<\\/"),
    );
    std::fs::write(out, html)?;
    Ok(out.canonicalize()?)
}

fn blob_title(c: &Ctx, r: &Value, h: &str) -> String {
    let rec = &r["rec"];
    let target = format!("blob:sha256:{h}");
    let field = |v: &Value| -> Option<String> {
        v.as_object().and_then(|o| {
            o.iter()
                .find(|(_, x)| x.as_str() == Some(target.as_str()))
                .map(|(k, _)| k.clone())
        })
    };
    let alias = r["alias"].as_str().unwrap_or("");
    match r["type"].as_str().unwrap_or("") {
        "session" => format!(
            "{} of session {}",
            field(&rec["data"]).unwrap_or_else(|| "file".into()),
            c.a(s(rec, "/session"))
        ),
        "node" => format!("world setup log of {alias}"),
        "entry" => "tool definitions from the request".to_string(),
        "note" => format!("judge output ({alias})"),
        _ => alias.to_string(),
    }
}
