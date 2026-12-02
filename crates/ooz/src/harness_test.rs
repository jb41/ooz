//! `ooz harness test NAME`: real sessions with one harness, step by step, like `ooz provider test` for a model and
//! `ooz backend test` for a backend. It runs the ooz commands a person would run (create, run, post, sleep, fork), so
//! it checks the harness and everything around it together: the install, the model calls through the proxy (and the
//! relay), `ooz-bridge` from inside, no approvals, and for a harness that keeps running its channel, sleep, wake and
//! copies. Every step prints as it ends; the exit code is 1 when one failed.

use anyhow::Result;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

pub struct Opts {
    pub name: String,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub image: Option<String>,
    pub no_budget: bool,
    pub json: bool,
}

/// The file the task writes, under root's home: it exists in every image, whatever the recipe's workdir.
const FILE: &str = "/root/ooz-harness-test.txt";
const CHANNEL: &str = "#harness-test";

struct T {
    exe: PathBuf,
    root: PathBuf,
    opts: Opts,
    steps: Vec<Value>,
}

impl T {
    /// Run `ooz ARGS` in the project; (exit code, stdout, stderr).
    fn ooz(&self, args: &[&str]) -> (i32, String, String) {
        match Command::new(&self.exe)
            .args(args)
            .current_dir(&self.root)
            .env("NO_COLOR", "1")
            .output()
        {
            Ok(o) => (
                o.status.code().unwrap_or(1),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            ),
            Err(e) => (1, String::new(), e.to_string()),
        }
    }

    /// `ooz ARGS --json`, parsed; an error carries ooz's own message.
    fn json(&self, args: &[&str]) -> Result<Value, String> {
        let mut a = args.to_vec();
        a.push("--json");
        let (code, out, err) = self.ooz(&a);
        if code != 0 {
            let msg = serde_json::from_str::<Value>(err.trim())
                .ok()
                .and_then(|v| {
                    v.pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_else(|| err.trim().lines().last().unwrap_or("").to_string());
            return Err(format!(
                "`ooz {}` failed (exit {code}): {msg}",
                args.join(" ")
            ));
        }
        serde_json::from_str(&out).map_err(|e| format!("`ooz {}`: {e}", args.join(" ")))
    }

    /// The flags a session takes from the test's options.
    fn session_flags(&self) -> Vec<&str> {
        let mut f = vec!["--timeout", "15m"];
        if self.opts.no_budget {
            f.push("--no-budget");
        } else {
            f.extend(["--budget", "0.50"]);
        }
        f
    }

    /// Run one step, record and print it.
    fn step(&mut self, name: &str, f: impl FnOnce(&mut T) -> Result<String, String>) -> bool {
        let t0 = Instant::now();
        let r = f(self);
        let secs = t0.elapsed().as_secs();
        let (ok, detail) = match r {
            Ok(d) => (true, d),
            Err(d) => (false, d),
        };
        if !self.opts.json {
            println!(
                "  {} {name:<9} {secs:>4} s  {detail}",
                crate::color::mark(Some(ok))
            );
        }
        self.steps
            .push(json!({"step": name, "ok": ok, "seconds": secs, "detail": detail}));
        ok
    }

    fn skip(&mut self, name: &str, why: &str) {
        if !self.opts.json {
            println!(
                "  {} {name:<9} {:>6}  {why}",
                crate::color::mark(None),
                "skip"
            );
        }
        self.steps
            .push(json!({"step": name, "ok": null, "detail": why}));
    }

    /// The file the task wrote, read from what changed between the start node and NODE.
    fn check_file(&self, start: &str, node: &str, tok: &str) -> Result<String, String> {
        let (code, out, err) = self.ooz(&["diff", start, node, FILE]);
        if code != 0 {
            return Err(format!("ooz diff: {}", err.trim()));
        }
        if out.lines().any(|l| l.starts_with('+') && l.contains(tok)) {
            Ok(format!(
                "{FILE} holds the token: the agent ran a command and wrote a file without approval"
            ))
        } else {
            Err(format!(
                "{FILE} is missing or lacks the token (no shell, or approvals blocked the write)"
            ))
        }
    }

    /// The note the agent posted from inside its machine.
    fn check_note(&self, tok: &str) -> Result<String, String> {
        let notes = self.json(&["log", "--kind", "note"])?;
        let found = notes.as_array().into_iter().flatten().any(|n| {
            n["rec"]["kind"] == "msg"
                && n["rec"]["data"]["to"] == CHANNEL
                && n["rec"]["data"]["text"]
                    .as_str()
                    .is_some_and(|t| t.contains(tok))
        });
        if found {
            Ok(format!(
                "the agent's note reached {CHANNEL}: ooz-bridge works from inside"
            ))
        } else {
            Err(format!(
                "no note with the token in {CHANNEL}: ooz-bridge did not run or could not reach ooz"
            ))
        }
    }
}

fn token() -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("t{:x}", (n as u64) ^ (std::process::id() as u64) << 20)
}

fn task(tok: &str, how: &str) -> String {
    format!(
        "This is a check of the harness that runs you (ooz harness test). Do exactly these steps, then stop:\n\
         1. Run this shell command: echo {tok} > {FILE}\n\
         2. Run: ooz-bridge whoami\n\
         3. Run: ooz-bridge post '{CHANNEL}' 'passed {tok}'\n\
         4. {how} with one line: DONE {tok}"
    )
}

pub fn run(exe: PathBuf, root: PathBuf, opts: Opts) -> Result<bool> {
    let mut t = T {
        exe,
        root,
        opts,
        steps: Vec::new(),
    };
    let name = t.opts.name.clone();
    // `NAME@VERSION` → `harness-test-NAME-VERSION`: an `@` in a label would read as an agent's address.
    let label = format!("harness-test-{}", name.replace('@', "-"));
    if !t.opts.json {
        println!(
            "harness {name}{}{}",
            t.opts
                .model
                .as_deref()
                .map(|m| format!(", model {m}"))
                .unwrap_or_default(),
            t.opts
                .backend
                .as_deref()
                .map(|b| format!(", backend {b}"))
                .unwrap_or_default()
        );
    }
    // The test's own labels from an earlier run point at its old nodes; the nodes stay, the names move to this run.
    let own = [label.clone(), format!("{label}-copy")];
    stop_own(&t, &own);
    for l in &own {
        t.ooz(&["label", "-d", l]);
    }
    let mut start = String::new();
    let mut keeps_running = false;
    let ok = t.step("create", |t| {
        let mut a = vec!["create", "--harness", &name, "--label", &label, "-q"];
        for (flag, v) in [
            ("--model", &t.opts.model),
            ("--backend", &t.opts.backend),
            ("--image", &t.opts.image),
        ] {
            if let Some(v) = v {
                a.extend([flag, v.as_str()]);
            }
        }
        let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let (code, out, err) = t.ooz(&a);
        if code != 0 {
            return Err(format!(
                "ooz create failed (exit {code}): {}",
                err.trim().lines().last().unwrap_or("")
            ));
        }
        start = out.trim().lines().last().unwrap_or("").to_string();
        let show = t.json(&["show", &start])?;
        let h = &show["record"]["rec"]["harness"];
        keeps_running = h.get("deliver").is_some_and(|d| !d.is_null());
        Ok(format!(
            "node {start} ({} {}, {})",
            h["name"].as_str().unwrap_or(""),
            h["version"].as_str().unwrap_or(""),
            if keeps_running {
                "keeps running, has a channel"
            } else {
                "one-shot"
            }
        ))
    });
    if ok && !keeps_running {
        one_shot(&mut t, &start, &label);
    } else if ok {
        keeps_running_steps(&mut t, &start, &label);
        // Leave nothing running, whichever step failed.
        stop_own(&t, &own);
    }
    let failed: Vec<String> = t
        .steps
        .iter()
        .filter(|s| s["ok"] == false)
        .filter_map(|s| s["step"].as_str().map(String::from))
        .collect();
    if t.opts.json {
        let v = json!({"harness": name, "model": t.opts.model, "backend": t.opts.backend, "ok": failed.is_empty(),
                       "steps": t.steps});
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else if failed.is_empty() {
        println!("{} ok", crate::color::mark(Some(true)));
    } else {
        println!(
            "{} failed: {}",
            crate::color::mark(Some(false)),
            failed.join(", ")
        );
    }
    Ok(failed.is_empty())
}

/// A harness that runs one task and exits (mini-swe-agent, claude-code, codex).
fn one_shot(t: &mut T, start: &str, label: &str) {
    let tok = token();
    let mut node = String::new();
    let ran = t.step("task", |t| {
        let task = task(&tok, "Answer");
        let mut a = vec!["run", label, "--task", task.as_str()];
        let flags = t.session_flags();
        a.extend(flags);
        let r = t.json(&a)?;
        let s = &r[0];
        node = s["node"].as_str().unwrap_or("").to_string();
        let calls = s["calls"].as_u64().unwrap_or(0);
        let end = match (s["reason"].as_str(), s["exit_code"].as_i64()) {
            (Some("exit"), Some(c)) => format!("exit {c}"),
            (r, _) => format!("ended: {}", r.unwrap_or("?")),
        };
        let detail = format!(
            "{calls} calls, ${:.4}, {end}",
            s["usd"].as_f64().unwrap_or(0.0)
        );
        if node.is_empty()
            || calls == 0
            || s["reason"] != "exit"
            || s["exit_code"].as_i64().unwrap_or(0) != 0
        {
            return Err(format!(
                "{detail} (want: exit 0 after at least one model call)"
            ));
        }
        Ok(detail)
    });
    if !ran && node.is_empty() {
        return;
    }
    t.step("file", |t| t.check_file(start, &node, &tok));
    t.step("bridge", |t| t.check_note(&tok));
    // The final answer's form is the harness's (mini submits with a command), so the check is that the conversation,
    // the agent's commands with the token among them, was recorded through the proxy.
    t.step("record", |t| {
        let h = t.json(&["history", &node])?;
        let entries = h.as_array().map(Vec::len).unwrap_or(0);
        if entries >= 3 && h.to_string().contains(&tok) {
            Ok(format!("{entries} entries recorded as one conversation, the agent's commands in it"))
        } else {
            Err(format!("{entries} entries recorded, without the agent's command (want the whole conversation)"))
        }
    });
}

/// Stop every running session that advances one of the test's labels, and wait until each has frozen: a session left
/// from an earlier run would take the messages meant for this one's agent.
fn stop_own(t: &T, labels: &[String]) {
    let ids: Vec<String> = labels
        .iter()
        .filter_map(|l| running_session(t, l))
        .collect();
    if ids.is_empty() {
        return;
    }
    let mut a = vec!["stop"];
    a.extend(ids.iter().map(String::as_str));
    t.ooz(&a);
    let mut w = vec!["wait"];
    w.extend(ids.iter().map(String::as_str));
    t.ooz(&w);
}

/// The session ID of the running session that advances LABEL (the agent).
fn running_session(t: &T, label: &str) -> Option<String> {
    let ps = t.json(&["ps"]).ok()?;
    ps.as_array()?
        .iter()
        .find(|s| s.pointer("/start/data/advance").and_then(Value::as_str) == Some(label))
        .and_then(|s| {
            s.pointer("/start/id")
                .and_then(Value::as_str)
                .map(String::from)
        })
}

/// A harness that keeps running and answers messages (hermes): a task as a message, sleep with memory, a wake by a
/// message, a copy of the sleeping agent that answers.
fn keeps_running_steps(t: &mut T, start: &str, label: &str) {
    let tok = token();
    let agent = format!("@{label}");
    let mut session = String::new();
    let started = t.step("start", |t| {
        let mut a = vec!["run", label, "-d", "-q"];
        let flags = t.session_flags();
        a.extend(flags);
        let (code, out, err) = t.ooz(&a);
        if code != 0 {
            return Err(format!(
                "ooz run -d failed: {}",
                err.trim().lines().last().unwrap_or("")
            ));
        }
        session = out.trim().lines().last().unwrap_or("").to_string();
        Ok(format!("session {session}"))
    });
    if !started {
        return;
    }
    let post = |t: &T, to: &str, text: &str, want: &str| -> Result<String, String> {
        let (code, out, err) = t.ooz(&["post", to, text, "--wait", "--wait-timeout", "10m"]);
        if code != 0 {
            return Err(format!(
                "ooz post --wait (exit {code}): {}",
                err.trim().lines().last().unwrap_or("")
            ));
        }
        if out.contains(want) {
            Ok(format!("answered `{want}`"))
        } else {
            Err(format!(
                "the answer lacks `{want}`: {}",
                out.trim().chars().take(160).collect::<String>()
            ))
        }
    };
    t.step("message", |t| {
        post(
            t,
            &agent,
            &task(&tok, "Answer this message"),
            &format!("DONE {tok}"),
        )
    });
    let mut slept = String::new();
    // A backend that keeps only the disk refuses to sleep (exit 9, unsupported): the session stops instead, and the
    // steps that need memory are skipped, since they test the backend, not the harness.
    let (code, _, err) = t.ooz(&["sleep", &session]);
    let memory = code != 9;
    let asleep = if memory {
        t.step("sleep", |t| {
            if code != 0 {
                return Err(format!(
                    "ooz sleep (exit {code}): {}",
                    err.trim().lines().last().unwrap_or("")
                ));
            }
            let r = t.json(&["wait", &session])?;
            slept = r[0]["node"].as_str().unwrap_or("").to_string();
            let holds = t.json(&["show", &slept]).ok().and_then(|v| {
                v.pointer("/record/rec/world/holds")
                    .and_then(Value::as_array)
                    .map(|h| h.iter().any(|x| x == "ram"))
            });
            match (slept.is_empty(), holds) {
                (true, _) => Err(format!("ooz sleep gave no node: {r}")),
                (false, Some(false)) => Err(format!("node {slept} holds no memory")),
                _ => Ok(format!("node {slept} holds disk and memory")),
            }
        })
    } else {
        t.ooz(&["stop", &session]);
        if let Ok(r) = t.json(&["wait", &session]) {
            slept = r[0]["node"].as_str().unwrap_or("").to_string();
        }
        t.skip("sleep", "this backend keeps only the disk (`ooz help backends`); the session was stopped instead");
        false
    };
    if !slept.is_empty() {
        t.step("file", |t| t.check_file(start, &slept, &tok));
        t.step("bridge", |t| t.check_note(&tok));
    }
    if !memory {
        t.skip("wake", "needs a backend that keeps memory");
        t.skip("fork", "needs a backend that keeps memory");
        return;
    }
    if !asleep {
        return;
    }
    let tok2 = token();
    let woke = t.step("wake", |t| {
        post(
            t,
            &agent,
            &format!("Answer with one line: AWAKE {tok2}"),
            &format!("AWAKE {tok2}"),
        )
        .map(|d| format!("a message woke it; {d}"))
    });
    let copy = format!("{label}-copy");
    if woke {
        match running_session(t, label) {
            Some(s) => {
                t.step("fork", |t| {
                    t.json(&["sleep", &s])?;
                    t.json(&["wait", &s])?;
                    let mut a = vec!["fork", label, "--label", copy.as_str(), "-d", "-q"];
                    a.extend(t.session_flags());
                    let (code, _, err) = t.ooz(&a);
                    if code != 0 {
                        return Err(format!(
                            "ooz fork failed: {}",
                            err.trim().lines().last().unwrap_or("")
                        ));
                    }
                    let tok3 = token();
                    post(
                        t,
                        &format!("@{copy}"),
                        &format!("Answer with one line: COPY {tok3}"),
                        &format!("COPY {tok3}"),
                    )
                    .map(|d| format!("a copy of the sleeping agent woke; {d}"))
                });
            }
            None => t.skip("fork", "no running session found after the wake"),
        }
    }
}
