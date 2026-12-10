//! ooz-bridge: the agent's way out of the machine to the ooz core. Only agent tools, nothing an orchestrator does.
//!
//! Reads its session from /run/ooz/session.json (current after a wake or a fork) or the environment (OOZ_URL,
//! OOZ_SESSION_TOKEN). The token can only reach the bridge part of the daemon API and dies with the session.

mod deliver;
mod help;
mod relay;

use ooz_types::ErrorKind;
use serde_json::{Value, json};
use std::time::Duration;

/// An error with a kind and its fixed exit code, shared with `ooz` (`ooz help errors`).
struct Fail {
    kind: ErrorKind,
    msg: String,
}

fn fail(kind: ErrorKind, msg: impl Into<String>) -> Fail {
    Fail {
        kind,
        msg: msg.into(),
    }
}

impl From<String> for Fail {
    fn from(msg: String) -> Fail {
        fail(ErrorKind::Error, msg)
    }
}

impl From<&str> for Fail {
    fn from(msg: &str) -> Fail {
        fail(ErrorKind::Error, msg)
    }
}

const CURSORS: &str = "/var/lib/ooz/cursors.json";
/// How long `ooz-bridge exited` waits for the daemon, name lookup and connection included.
const EXITED_TIMEOUT: Duration = Duration::from_secs(5);

struct Ctx {
    url: String,
    token: String,
    agent: ureq::Agent,
    json: bool,
}

/// The daemon's address and this session's token. `/run/ooz/session.json` first: the daemon rewrites it at every wake
/// and in every copy of a forked machine, while a process that started before keeps the environment of its first
/// session, whose token died with it. The environment is the fallback (worlds without that file).
fn session() -> Result<(String, String), Fail> {
    if let Ok(text) = std::fs::read_to_string(relay::SESSION_FILE) {
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| fail(ErrorKind::Invalid, format!("bad session.json: {e}")))?;
        if let (Some(u), Some(t)) = (v["daemon_url"].as_str(), v["session_token"].as_str()) {
            return Ok((u.to_string(), t.to_string()));
        }
    }
    match (std::env::var("OOZ_URL"), std::env::var("OOZ_SESSION_TOKEN")) {
        (Ok(u), Ok(t)) if !u.is_empty() && !t.is_empty() => Ok((u, t)),
        _ => Err(fail(
            ErrorKind::NotConfigured,
            "no ooz session here (/run/ooz/session.json missing, OOZ_URL/OOZ_SESSION_TOKEN unset)",
        )),
    }
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl Ctx {
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Fail> {
        // The session file as it is now: a fork of this machine gives the original a new token while a command (the
        // fork itself) waits.
        let (base, token) = session().unwrap_or_else(|_| (self.url.clone(), self.token.clone()));
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let auth = format!("Bearer {token}");
        let res = match body {
            Some(b) => self
                .agent
                .post(&url)
                .header("Authorization", &auth)
                .header("Content-Type", "application/json")
                .send(b.to_string()),
            None if method == "GET" => self.agent.get(&url).header("Authorization", &auth).call(),
            None if method == "DELETE" => self
                .agent
                .delete(&url)
                .header("Authorization", &auth)
                .call(),
            None => return Err("bad call".into()),
        };
        let mut resp =
            res.map_err(|e| fail(ErrorKind::DaemonDown, format!("cannot reach ooz: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if status >= 400 {
            let msg = v
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            let kind = v
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map_or(ErrorKind::Error, ErrorKind::from_api);
            return Err(fail(kind, format!("{status}: {msg}")));
        }
        Ok(v)
    }
}

fn cursor_get(to: &str) -> Option<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(CURSORS).ok()?).ok()?;
    v.get(to).and_then(Value::as_str).map(String::from)
}

/// Move the place in `to` up to `id`, never back (see `moves_to`).
fn cursor_set(to: &str, id: &str) {
    let mut v: Value = std::fs::read_to_string(CURSORS)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(json!({}));
    if !moves_to(v[to].as_str(), id) {
        return;
    }
    v[to] = json!(id);
    let _ = std::fs::create_dir_all("/var/lib/ooz");
    let _ = std::fs::write(CURSORS, v.to_string());
}

/// Whether a place at `at` moves to the note `id` just read: only forward, so `--all` reads from the start without
/// losing the place. IDs are ULIDs: a later note's sorts after an earlier one's.
fn moves_to(at: Option<&str>, id: &str) -> bool {
    at.is_none_or(|at| id > at)
}

fn print_msgs(msgs: &Value) {
    let a = msgs.as_array().cloned().unwrap_or_default();
    if a.is_empty() {
        println!("(no new notes)");
    }
    for m in a {
        let re = m["re"]
            .as_str()
            .map(|r| format!(" (re {r})"))
            .unwrap_or_default();
        println!(
            "[{}] {} → {}{}: {}",
            m["id"].as_str().unwrap_or(""),
            m["by"].as_str().unwrap_or(""),
            m["to"].as_str().unwrap_or(""),
            re,
            m["text"].as_str().unwrap_or("")
        );
    }
}

fn flag(args: &mut Vec<String>, name: &str) -> bool {
    if let Some(i) = args.iter().position(|a| a == name) {
        args.remove(i);
        true
    } else {
        false
    }
}

fn opt(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    if i + 1 < args.len() {
        let v = args.remove(i + 1);
        args.remove(i);
        Some(v)
    } else {
        args.remove(i);
        None
    }
}

/// An unknown command, with the closest one.
fn unknown(name: &str) -> Fail {
    let near = help::closest(name)
        .map(|c| format!("; did you mean `{c}`?"))
        .unwrap_or_default();
    fail(
        ErrorKind::Usage,
        format!("unknown command {name:?}{near}\n→ ooz-bridge --help"),
    )
}

fn run(mut args: Vec<String>) -> Result<(), Fail> {
    let json_out = flag(&mut args, "--json");
    if flag(&mut args, "--skill") {
        print!("{}", help::SKILL);
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--version" || a == "-V") {
        println!("ooz-bridge {}", env!("OOZ_VERSION"));
        return Ok(());
    }
    // The model relay the daemon starts before a harness (not an agent's tool, so not in --help).
    if args.first().is_some_and(|a| a == "relay") {
        let port = opt(&mut args, "--port")
            .map(|p| p.parse::<u16>())
            .transpose()
            .map_err(|e| fail(ErrorKind::Invalid, format!("--port: {e}")))?
            .unwrap_or(relay::PORT);
        let file = opt(&mut args, "--session-file").unwrap_or_else(|| relay::SESSION_FILE.into());
        if flag(&mut args, "--wait") {
            let secs = opt(&mut args, "--timeout")
                .and_then(|t| t.parse::<u64>().ok())
                .unwrap_or(10);
            return relay::wait(port, std::time::Duration::from_secs(secs))
                .map_err(|e| fail(ErrorKind::Failed, e));
        }
        return relay::serve(port, &file).map_err(|e| fail(ErrorKind::Failed, e));
    }
    // Messages handed to the harness's channel, started by the daemon (not an agent's tool, so not in --help).
    if args.first().is_some_and(|a| a == "deliver") {
        let ids: Vec<String> = args[1..].to_vec();
        if ids.is_empty() || ids.iter().any(|a| a.starts_with('-')) {
            return Err(fail(ErrorKind::Usage, "usage: ooz-bridge deliver NOTE_ID…"));
        }
        let (url, token) = session()?;
        let ctx = Ctx {
            url,
            token,
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .into(),
            json: json_out,
        };
        return deliver::run(&ctx, &ids);
    }
    // The end of the harness, told to the daemon: the daemon runs `ooz-bridge exited CODE` after the harness's command
    // (not an agent's tool, so not in --help). The name is Docker's container state `exited`; `--dry-run` as in git
    // and cargo.
    if args.first().is_some_and(|a| a == "exited") {
        let dry_run = flag(&mut args, "--dry-run");
        let code = match &args[1..] {
            [code] => code.parse::<i64>().ok(),
            _ => None,
        };
        let Some(code) = code else {
            return Err(fail(
                ErrorKind::Usage,
                "usage: ooz-bridge exited CODE [--dry-run]",
            ));
        };
        // The daemon's check that this bridge knows the command: nothing is sent.
        if dry_run {
            return Ok(());
        }
        let (url, token) = session()?;
        // The machine waits for this call before the harness's command ends, so it gives up soon: the daemon finds
        // the end by itself a little later.
        let ctx = Ctx {
            url,
            token,
            agent: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(EXITED_TIMEOUT))
                .build()
                .into(),
            json: json_out,
        };
        ctx.call(
            "POST",
            "/v1/bridge/exited",
            Some(json!({"exit_code": code})),
        )?;
        return Ok(());
    }
    // The older spelling `msg post` / `msg read` still works.
    if args.first().is_some_and(|a| a == "msg")
        && matches!(args.get(1).map(String::as_str), Some("post" | "read"))
    {
        args.remove(0);
    }
    match args.first().map(String::as_str) {
        None | Some("--help" | "-h") => {
            print!("{}", help::overview());
            return Ok(());
        }
        Some("help") => {
            match args.get(1) {
                None => print!("{}", help::overview()),
                Some(c) => print!("{}", help::full(help::find(c).ok_or_else(|| unknown(c))?)),
            }
            return Ok(());
        }
        _ => {}
    }
    let c = help::find(&args[0]).ok_or_else(|| unknown(&args[0]))?;
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", help::full(c));
        return Ok(());
    }
    // A post's text may contain words that look like flags; the other commands take only their own.
    if c.name != "post"
        && let Some(f) = args[1..]
            .iter()
            .find(|a| a.starts_with("--") && !c.flags.contains(&a.as_str()))
    {
        return Err(fail(
            ErrorKind::Usage,
            format!(
                "{} has no flag {f}; usage: {}\n→ ooz-bridge help {}",
                c.name, c.usage, c.name
            ),
        ));
    }
    // Missing arguments are a usage error even where there is no session.
    let positional = {
        let mut rest: Vec<String> = args[1..].to_vec();
        opt(&mut rest, "--re");
        opt(&mut rest, "--limit");
        opt(&mut rest, "--expires");
        opt(&mut rest, "--label");
        opt(&mut rest, "-n");
        opt(&mut rest, "--limit");
        rest.retain(|a| !a.starts_with("--"));
        rest.len()
    };
    if c.name == "sleep" && args.iter().any(|a| a == "--until") && {
        let mut rest = args[1..].to_vec();
        opt(&mut rest, "--until").is_none()
    } {
        return Err(fail(
            ErrorKind::Usage,
            format!(
                "--until needs a time or a duration; usage: {}\n→ ooz-bridge help sleep",
                c.usage
            ),
        ));
    }
    if c.name == "webhook"
        && args
            .get(1)
            .is_some_and(|a| !matches!(a.as_str(), "create" | "ls" | "rm"))
    {
        return Err(fail(
            ErrorKind::Usage,
            format!(
                "webhook takes create, ls or rm; usage: {}\n→ ooz-bridge help webhook",
                c.usage
            ),
        ));
    }
    let needed = match (c.name, args.get(1).map(String::as_str)) {
        ("cat", _) => 1,
        ("webhook", Some("create" | "rm")) => 2,
        ("webhook", _) => 1,
        ("post", _) => 2,
        ("read", _) => 1,
        _ => 0,
    };
    if positional < needed {
        return Err(fail(
            ErrorKind::Usage,
            format!("usage: {}\n→ ooz-bridge help {}", c.usage, c.name),
        ));
    }
    let (url, token) = session()?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    let ctx = Ctx {
        url,
        token,
        agent,
        json: json_out,
    };
    let cmd: Vec<&str> = args.iter().map(String::as_str).collect();
    match cmd.as_slice() {
        ["whoami"] => {
            let v = ctx.call("GET", "/v1/bridge/whoami", None)?;
            println!(
                "{}",
                if ctx.json {
                    v.to_string()
                } else {
                    serde_json::to_string_pretty(&v).unwrap_or_default()
                }
            );
        }
        ["channels"] => {
            let v = ctx.call("GET", "/v1/bridge/channels", None)?;
            if ctx.json {
                println!("{v}");
            } else {
                for c in v.as_array().into_iter().flatten() {
                    println!(
                        "{}  {} notes",
                        c["channel"].as_str().unwrap_or(""),
                        c["messages"]
                    );
                }
            }
        }
        ["msg", "post", ..] | ["post", ..] => {
            let mut rest: Vec<String> = args
                .iter()
                .skip(if cmd[0] == "msg" { 2 } else { 1 })
                .cloned()
                .collect();
            let re = opt(&mut rest, "--re");
            if rest.len() < 2 {
                return Err(fail(
                    ErrorKind::Usage,
                    format!("usage: {}\n→ ooz-bridge help post", c.usage),
                ));
            }
            let to = rest.remove(0);
            let text = rest.join(" ");
            let v = ctx.call(
                "POST",
                "/v1/bridge/post",
                Some(json!({"to": to, "text": text, "re": re, "via": "cli"})),
            )?;
            if ctx.json {
                println!("{v}");
            } else {
                println!("posted {} to {}", v["id"].as_str().unwrap_or(""), to);
            }
        }
        ["msg", "read", ..] | ["read", ..] => {
            let mut rest: Vec<String> = args
                .iter()
                .skip(if cmd[0] == "msg" { 2 } else { 1 })
                .cloned()
                .collect();
            let all = flag(&mut rest, "--all");
            let limit = opt(&mut rest, "--limit").unwrap_or_else(|| "50".into());
            let to = rest.first().cloned().ok_or_else(|| {
                fail(
                    ErrorKind::Usage,
                    format!("usage: {}\n→ ooz-bridge help read", c.usage),
                )
            })?;
            let after = if all { None } else { cursor_get(&to) };
            let path = format!(
                "/v1/bridge/read?to={}&limit={}{}",
                enc(&to),
                enc(&limit),
                after
                    .as_deref()
                    .map(|a| format!("&after={}", enc(a)))
                    .unwrap_or_default()
            );
            let v = ctx.call("GET", &path, None)?;
            if let Some(last) = v
                .as_array()
                .and_then(|a| a.last())
                .and_then(|m| m["id"].as_str())
            {
                cursor_set(&to, last);
            }
            if ctx.json {
                println!("{v}")
            } else {
                print_msgs(&v)
            }
        }
        ["inbox", ..] => {
            let all = args.iter().any(|a| a == "--all");
            let after = if all { None } else { cursor_get("@inbox") };
            let path = format!(
                "/v1/bridge/inbox{}",
                after
                    .as_deref()
                    .map(|a| format!("?after={}", enc(a)))
                    .unwrap_or_default()
            );
            let v = ctx.call("GET", &path, None)?;
            if let Some(last) = v
                .as_array()
                .and_then(|a| a.last())
                .and_then(|m| m["id"].as_str())
            {
                cursor_set("@inbox", last);
            }
            if ctx.json {
                println!("{v}")
            } else {
                print_msgs(&v)
            }
        }
        ["lineage", ..] | ["children", ..] => {
            let node = args.get(1).filter(|a| !a.starts_with("--"));
            let path = format!(
                "/v1/bridge/{}{}",
                cmd[0],
                node.map(|n| format!("?node={}", enc(n)))
                    .unwrap_or_default()
            );
            let v = ctx.call("GET", &path, None)?;
            if ctx.json {
                println!("{v}");
            } else {
                let rows = v.as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    println!("(nothing made from it yet)");
                }
                for r in rows {
                    print_step(&r);
                }
            }
        }
        ["leaves", ..] => {
            let mut rest: Vec<String> = args[1..].to_vec();
            let limit = opt(&mut rest, "--limit").unwrap_or_else(|| "20".into());
            let v = ctx.call(
                "GET",
                &format!("/v1/bridge/leaves?limit={}", enc(&limit)),
                None,
            )?;
            if ctx.json {
                println!("{v}");
            } else {
                for r in v.as_array().into_iter().flatten() {
                    print_step(r);
                }
            }
        }
        ["verdict", ..] => {
            // No NODE: the node this session started from (your parent's work).
            let node = args.get(1).filter(|a| !a.starts_with("--"));
            let path = format!(
                "/v1/bridge/verdict{}",
                node.map(|n| format!("?node={}", enc(n)))
                    .unwrap_or_default()
            );
            let v = ctx.call("GET", &path, None)?;
            if ctx.json {
                println!("{v}");
            } else {
                let rows = v.as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    println!(
                        "(no verdict on {} yet)",
                        node.map(String::as_str)
                            .unwrap_or("the node you started from")
                    );
                }
                for r in rows {
                    let fields = r["result"].as_object().cloned().unwrap_or_default();
                    let extra: Vec<String> = fields
                        .iter()
                        .filter(|(k, v)| *k != "score" && !v.is_array() && !v.is_object())
                        .map(|(k, v)| format!("{k} {v}"))
                        .collect();
                    println!(
                        "{}: score {}{}{}",
                        r["judge"].as_str().unwrap_or("judge"),
                        r["score"],
                        if extra.is_empty() {
                            String::new()
                        } else {
                            format!("  ({})", extra.join(", "))
                        },
                        r["error"]
                            .as_str()
                            .map(|e| format!("  error: {e}"))
                            .unwrap_or_default()
                    );
                    // Lists the judge reported (e.g. the games it lost): one item per line.
                    for (k, v) in fields.iter().filter(|(_, v)| v.is_array()) {
                        println!("  {k}:");
                        for item in v.as_array().into_iter().flatten() {
                            println!(
                                "    {}",
                                item.as_str()
                                    .map(String::from)
                                    .unwrap_or_else(|| item.to_string())
                            );
                        }
                    }
                }
            }
        }
        ["cat", spec, ..] => {
            let (node, path) = spec.split_once(':').ok_or_else(|| {
                fail(
                    ErrorKind::Usage,
                    format!("cat wants NODE:PATH, got {spec:?}\n→ ooz-bridge help cat"),
                )
            })?;
            let v = ctx.call(
                "GET",
                &format!("/v1/bridge/cat?node={}&path={}", enc(node), enc(path)),
                None,
            )?;
            if ctx.json {
                println!("{v}");
            } else {
                print!("{}", v["text"].as_str().unwrap_or(""));
            }
        }
        ["fork", ..] => {
            let mut rest: Vec<String> = args[1..].to_vec();
            let n = opt(&mut rest, "-n")
                .map(|v| v.parse::<usize>())
                .transpose()
                .map_err(|_| fail(ErrorKind::Usage, "-n wants a number of copies"))?;
            let label = opt(&mut rest, "--label");
            let before = session_file();
            let v = ctx.call(
                "POST",
                "/v1/bridge/fork",
                Some(json!({"n": n, "label": label})),
            )?;
            let id = v["fork"].as_str().unwrap_or("").to_string();
            let count = v["n"].as_u64().unwrap_or(1);
            eprintln!("forking into {count} copies; this command returns here and in each copy");
            // In a copy the daemon rewrites the session file: a new session, and which copy this is.
            let copied = |now: &Option<Value>| match (&before, now) {
                (Some(b), Some(n)) if b["session_id"] != n["session_id"] => Some(n.clone()),
                _ => None,
            };
            let t0 = std::time::Instant::now();
            let state = loop {
                std::thread::sleep(Duration::from_secs(1));
                if let Some(me) = copied(&session_file()) {
                    break Err(me);
                }
                // The freeze cuts this connection once: ask again.
                if let Ok(s) = ctx.call("GET", &format!("/v1/bridge/fork/{}", enc(&id)), None) {
                    match s["status"].as_str() {
                        // Every copy's session file is written before "done": look once more.
                        Some("done") => match copied(&session_file()) {
                            Some(me) => break Err(me),
                            None => break Ok(s),
                        },
                        Some("failed") => {
                            return Err(fail(
                                ErrorKind::Failed,
                                format!("fork failed: {}", s["error"].as_str().unwrap_or("?")),
                            ));
                        }
                        _ => {}
                    }
                }
                if t0.elapsed() > Duration::from_secs(600) {
                    return Err(fail(
                        ErrorKind::Failed,
                        "the fork did not finish in 10 minutes",
                    ));
                }
            };
            match state {
                Err(me) => {
                    let t = &me["trigger"];
                    let (k, of) = (
                        t["index"].as_u64().unwrap_or(0),
                        t["of"].as_u64().unwrap_or(0),
                    );
                    let session = me["session_id"].as_str().unwrap_or("");
                    if ctx.json {
                        println!(
                            "{}",
                            json!({"copy": k, "of": of, "session": session, "agent": me["agent"], "parent": t["parent"]})
                        );
                    } else {
                        println!(
                            "copy {k} of {of}: session {session}{} (forked from session {})",
                            me["agent"]
                                .as_str()
                                .map(|a| format!(", agent @{a}"))
                                .unwrap_or_default(),
                            t["parent"].as_str().unwrap_or("?")
                        );
                    }
                }
                Ok(s) => {
                    if ctx.json {
                        println!(
                            "{}",
                            json!({"copies": s["copies"], "node": s["node"], "errors": s["errors"]})
                        );
                    } else {
                        let list: Vec<String> = s["copies"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| match c["label"].as_str() {
                                Some(l) => format!(
                                    "@{l} (session {})",
                                    c["session"].as_str().unwrap_or("")
                                ),
                                None => format!("session {}", c["session"].as_str().unwrap_or("")),
                            })
                            .collect();
                        println!("the original; copies: {}", list.join(", "));
                    }
                    // Some copies could not start; the ones above run (do not fork again for them).
                    if let Some(errors) = s["errors"].as_array().filter(|e| !e.is_empty()) {
                        return Err(fail(
                            ErrorKind::Failed,
                            format!(
                                "{} of {} copies did not start ({}); the copies listed run",
                                errors.len(),
                                errors.len() + s["copies"].as_array().map_or(0, Vec::len),
                                errors[0].as_str().unwrap_or("?")
                            ),
                        ));
                    }
                }
            }
        }
        ["webhook", "create", ..] => {
            let mut rest: Vec<String> = args[2..].to_vec();
            let expires = opt(&mut rest, "--expires");
            let name = rest.first().cloned().unwrap_or_default();
            let v = ctx.call(
                "POST",
                "/v1/bridge/webhooks",
                Some(json!({"name": name, "expires": expires})),
            )?;
            if ctx.json {
                println!("{v}");
            } else {
                println!(
                    "webhook {} rings {}{}\n{}\nShown only now: give it to the listener that calls it (curl -d 'message' URL).",
                    v["name"].as_str().unwrap_or(""),
                    v["agent"].as_str().unwrap_or(""),
                    v["expires"]
                        .as_str()
                        .map(|e| format!(" until {e}"))
                        .unwrap_or_default(),
                    v["url"].as_str().unwrap_or("")
                );
                if v["public"] != true {
                    println!(
                        "(this address works only on the daemon's computer: ooz has no public address)"
                    );
                }
            }
        }
        ["webhook", "ls"] => {
            let v = ctx.call("GET", "/v1/bridge/webhooks", None)?;
            if ctx.json {
                println!("{v}");
            } else {
                let rows = v.as_array().cloned().unwrap_or_default();
                if rows.is_empty() {
                    println!("(no webhooks)");
                }
                for r in rows {
                    println!(
                        "{}  by {}  expires {}",
                        r["name"].as_str().unwrap_or(""),
                        r["by"].as_str().unwrap_or(""),
                        r["expires"].as_str().unwrap_or("never")
                    );
                }
            }
        }
        ["webhook", "rm", name, ..] => {
            let v = ctx.call(
                "DELETE",
                &format!("/v1/bridge/webhooks/{}", enc(name)),
                None,
            )?;
            if ctx.json {
                println!("{v}");
            } else {
                println!("removed webhook {}", v["name"].as_str().unwrap_or(""));
            }
        }
        ["sleep", ..] => {
            let mut rest: Vec<String> = args[1..].to_vec();
            let until = opt(&mut rest, "--until");
            let before = session_file();
            let v = ctx.call("POST", "/v1/bridge/sleep", Some(json!({"until": until})))?;
            eprintln!(
                "going to sleep{}; this command returns when you wake",
                v["until"]
                    .as_str()
                    .map(|u| format!(" until {u} at the latest"))
                    .unwrap_or_default()
            );
            let t0 = std::time::SystemTime::now();
            // The daemon rewrites the session file at the wake: a new session, and why.
            let woke = loop {
                std::thread::sleep(Duration::from_secs(1));
                let now = session_file();
                match (&before, &now) {
                    (Some(b), Some(n)) if b["session_id"] != n["session_id"] => break now,
                    (None, _) => {
                        // No session file to watch: wait for the time, if there is one.
                        let due = v["until_unix"].as_u64().unwrap_or(0);
                        if unix_now() >= due {
                            break None;
                        }
                    }
                    _ => {}
                }
            };
            let slept = t0.elapsed().map(|d| d.as_secs()).unwrap_or(0);
            let why = woke
                .as_ref()
                .and_then(|w| w.get("trigger"))
                .map(|t| match t["kind"].as_str() {
                    Some("alarm") => format!("alarm: {}", t["why"].as_str().unwrap_or("")),
                    Some(k) => k.to_string(),
                    None => "-".into(),
                })
                .unwrap_or_else(|| "-".into());
            let session = woke
                .as_ref()
                .and_then(|w| w["session_id"].as_str())
                .unwrap_or("-")
                .to_string();
            if ctx.json {
                println!(
                    "{}",
                    json!({"woke": true, "session": session, "why": why, "slept_s": slept})
                );
            } else {
                println!("awake after {slept}s: session {session} ({why})");
            }
        }
        _ => {
            return Err(fail(
                ErrorKind::Usage,
                format!("usage: {}\n→ ooz-bridge help {}", c.usage, c.name),
            ));
        }
    }
    Ok(())
}

/// One node (or running session) as `lineage`, `children` and `leaves` print it: one line of facts, then why or
/// the task, then what its agent said last.
fn print_step(r: &Value) {
    let s = |k: &str| r[k].as_str().unwrap_or("");
    let at = r["at"].as_str().and_then(|t| t.get(11..16)).unwrap_or("");
    let mut line = match r["node"].as_str() {
        Some(n) => format!("{n} {:<6} {at}", s("op")),
        None => format!("{} running {at}", s("session")),
    };
    if !s("harness").is_empty() {
        line.push_str(&format!("  {}, {}", s("harness"), s("model")));
    }
    if let Some(c) = r["calls"].as_u64() {
        line.push_str(&format!(
            "  {c} calls ${}",
            r["usd"].as_f64().unwrap_or(0.0)
        ));
    }
    if let Some(reason) = r["reason"].as_str() {
        line.push_str(&format!("  {reason}"));
    }
    if let Some(score) = r.pointer("/verdict/score").filter(|v| !v.is_null()) {
        line.push_str(&format!(
            "  score {score}{}",
            r.pointer("/verdict/judge")
                .and_then(Value::as_str)
                .map(|j| format!(" ({j})"))
                .unwrap_or_default()
        ));
    }
    let labels: Vec<String> = r["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l.as_str().map(|l| format!("@{l}")))
        .collect();
    if !labels.is_empty() {
        line.push_str(&format!("  {}", labels.join(" ")));
    }
    println!("{line}");
    let cut = |t: &str| -> String {
        let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.chars().count() > 200 {
            format!("{} …", one.chars().take(200).collect::<String>())
        } else {
            one
        }
    };
    if let Some(w) = r["why"].as_str().filter(|w| !w.is_empty()) {
        println!("    why: {}", cut(w));
    } else if let Some(t) = r["task"].as_str().filter(|t| !t.is_empty()) {
        println!("    task: {}", cut(t));
    }
    if let Some(w) = r["last_words"].as_str() {
        println!("    said: {w}");
    }
}

fn session_file() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(relay::SESSION_FILE).ok()?).ok()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    if let Err(e) = run(args) {
        if json {
            eprintln!("{}", ooz_types::errors::error_json(e.kind, &e.msg));
        } else {
            eprintln!("ooz-bridge: {}", e.msg);
        }
        std::process::exit(e.kind.exit_code());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_in_an_address_only_moves_forward() {
        let (early, late) = (ooz_types::new_id(), ooz_types::new_id());
        assert!(moves_to(None, &early), "the first read sets it");
        assert!(moves_to(Some(&early), &late));
        assert!(
            !moves_to(Some(&late), &early),
            "--all's last note is behind the place"
        );
        assert!(!moves_to(Some(&late), &late));
    }
}
