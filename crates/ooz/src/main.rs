//! ooz: command line client of oozd. JSON on stdout by default (for agents and scripts), `--pretty` for people.

mod pretty;
mod viz;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Parser)]
#[command(name = "ooz", about = "freeze, fork, judge and remember agents")]
struct Cli {
    /// Human-readable output instead of JSON.
    #[arg(long, global = true)]
    pretty: bool,
    /// oozd address (default: $OOZ_URL, else the address oozd wrote into the project store).
    #[arg(long, global = true)]
    url: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Build a world from a recipe, install the harness, freeze it: a `create` node.
    Create {
        #[arg(long)]
        recipe: PathBuf,
        #[arg(long)]
        harness: PathBuf,
        /// Model alias from models.toml, or a TOML file with one route.
        #[arg(long)]
        model: String,
        #[arg(long)]
        models: Option<PathBuf>,
        /// Override the recipe's backend (docker, e2b).
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        label: Option<String>,
        #[arg(long)]
        why: Option<String>,
    },
    /// Start one session from a node and wait for its node.
    Run {
        node: String,
        #[command(flatten)]
        s: SessionArgs,
        /// Move this agent label to the new node when the session ends.
        #[arg(long)]
        label: Option<String>,
    },
    /// Start n sessions from a node, optionally with another model or harness (writes a `fork` node first).
    Fork {
        node: String,
        #[arg(short, default_value_t = 1)]
        n: usize,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        models: Option<PathBuf>,
        #[arg(long)]
        harness: Option<PathBuf>,
        #[arg(long)]
        why: Option<String>,
        #[command(flatten)]
        s: SessionArgs,
    },
    /// Run a judge (no AI) on each node in a fresh copy of its world; writes `verdict` notes.
    Judge {
        nodes: Vec<String>,
        #[arg(long = "with")]
        with: PathBuf,
    },
    /// Move a label to a node (`--rm` removes it).
    Label {
        name: String,
        node: Option<String>,
        #[arg(long)]
        rm: bool,
    },
    Labels,
    /// A record with what hangs on it (node: children, notes, labels, sessions). Takes IDs and labels.
    Show {
        id: String,
    },
    /// Records in order, filtered.
    Log {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        by: Option<String>,
        #[arg(long)]
        after: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    Leaves {
        #[arg(long)]
        under: Option<String>,
    },
    Lineage {
        node: String,
    },
    Children {
        node: String,
    },
    /// A node's conversation (`--conv` picks one of several; `--openai` prints a plain messages list).
    History {
        node: String,
        #[arg(long, default_value_t = 0)]
        conv: usize,
        #[arg(long)]
        openai: bool,
    },
    Sessions {
        #[arg(long)]
        live: bool,
    },
    /// Wait until sessions stop.
    Wait {
        sessions: Vec<String>,
    },
    Stop {
        session: String,
    },
    /// Follow new records live.
    Tail {
        #[arg(long)]
        after: Option<String>,
    },
    /// Pin a note (kind + JSON data) to a node, or a loose note without --node.
    Note {
        #[arg(long)]
        node: Option<String>,
        #[arg(long)]
        kind: String,
        #[arg(long, default_value = "{}")]
        data: String,
    },
    /// Post a message as the user (#channel, @agent, session:<id>).
    Post {
        to: String,
        text: String,
    },
    /// Print a blob's bytes.
    Blob {
        sha: String,
    },
    /// Write the explorer page for the whole store and print its path.
    Viz {
        #[arg(short, long, default_value = "ooz-viz.html")]
        out: PathBuf,
        #[arg(long)]
        open: bool,
    },
}

#[derive(clap::Args, Clone)]
struct SessionArgs {
    /// Task text for the harness ($OOZ_TASK in the machine).
    #[arg(long)]
    task: Option<String>,
    /// Extra environment, K=V.
    #[arg(long = "env")]
    env: Vec<String>,
    /// Model budget per session in USD.
    #[arg(long)]
    usd: Option<f64>,
    /// Wall time limit per session in seconds.
    #[arg(long)]
    wall: Option<u64>,
    /// Return right after the sessions start.
    #[arg(long)]
    no_wait: bool,
}

struct Client {
    http: reqwest::Client,
    url: String,
    key: String,
}

impl Client {
    fn new(url: Option<String>) -> Result<Client> {
        let store = ooz_types::local::find_store();
        let url = url
            .or_else(|| std::env::var("OOZ_URL").ok())
            .or_else(|| store.as_deref().and_then(ooz_types::local::read_addr))
            .ok_or_else(|| {
                anyhow!("no oozd address: start oozd in this project, or set OOZ_URL")
            })?;
        let key = std::env::var("OOZ_KEY")
            .ok()
            .or_else(|| store.as_deref().and_then(|s| ooz_types::local::read_key(s, "project")))
            .ok_or_else(|| anyhow!("no project key: set OOZ_KEY or run inside the project (its .ooz/keys/project.key)"))?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3600))
            .build()?;
        Ok(Client {
            http,
            url: url.trim_end_matches('/').to_string(),
            key,
        })
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let resp = req
            .bearer_auth(&self.key)
            .send()
            .await
            .context("oozd unreachable")?;
        let status = resp.status();
        let text = resp.text().await?;
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if !status.is_success() {
            let msg = v
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            let code = v
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("error");
            bail!("{code}: {msg}");
        }
        Ok(v)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.send(self.http.get(format!("{}{path}", self.url)))
            .await
    }
    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.http.post(format!("{}{path}", self.url)).json(&body))
            .await
    }
    async fn put(&self, path: &str, body: Value) -> Result<Value> {
        self.send(self.http.put(format!("{}{path}", self.url)).json(&body))
            .await
    }

    /// A node ID from an ID or a label name.
    async fn resolve(&self, id: &str) -> Result<String> {
        let v = self.get(&format!("/v1/show/{}", enc(id))).await?;
        v.pointer("/record/rec/id")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| anyhow!("{id}: no such record"))
    }
}

fn enc(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.~".contains(c) {
                c.to_string()
            } else {
                format!("%{:02X}", c as u32)
            }
        })
        .collect()
}

// ---------- spec files ----------

/// Upload the contents of every `files` entry (`{text}` or `{b64}`) as a blob and keep only the reference, so a node
/// record carries `{"blob": "blob:sha256:…"}` and the same file is stored once however many nodes use it.
async fn blobify(c: &Client, v: &mut Value) -> Result<()> {
    fn collect(v: &Value, path: String, out: &mut Vec<String>) {
        if let Value::Object(o) = v {
            for (k, child) in o {
                let esc = k.replace('~', "~0").replace('/', "~1");
                if k == "files"
                    && let Value::Object(files) = child
                {
                    for (fk, f) in files {
                        if f.get("text").is_some() || f.get("b64").is_some() {
                            out.push(format!(
                                "{path}/{esc}/{}",
                                fk.replace('~', "~0").replace('/', "~1")
                            ));
                        }
                    }
                } else {
                    collect(child, format!("{path}/{esc}"), out);
                }
            }
        }
    }
    let mut ptrs = Vec::new();
    collect(v, String::new(), &mut ptrs);
    for ptr in ptrs {
        let Some(f) = v.pointer_mut(&ptr) else {
            continue;
        };
        let bytes = match (
            f.get("text").and_then(Value::as_str),
            f.get("b64").and_then(Value::as_str),
        ) {
            (Some(t), _) => t.as_bytes().to_vec(),
            (None, Some(b)) => base64::engine::general_purpose::STANDARD.decode(b)?,
            _ => continue,
        };
        let r = c
            .send(c.http.put(format!("{}/v1/blobs", c.url)).body(bytes))
            .await?;
        let sha = r["sha256"]
            .as_str()
            .ok_or_else(|| anyhow!("blob upload gave no sha256"))?;
        let mut out = Map::new();
        out.insert("blob".into(), Value::String(format!("blob:sha256:{sha}")));
        if let Some(m) = f.get("mode") {
            out.insert("mode".into(), m.clone());
        }
        *f = Value::Object(out);
    }
    Ok(())
}

fn toml_file(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let v: toml::Value =
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    let mut v = serde_json::to_value(v)?;
    let base = path.parent().unwrap_or(Path::new("."));
    load_files(&mut v, base)?;
    Ok(v)
}

/// Inside any `files` table, `{path = "x"}` becomes the file's content (`text`, or `b64` for binary).
fn load_files(v: &mut Value, base: &Path) -> Result<()> {
    if let Value::Object(o) = v {
        for (k, child) in o.iter_mut() {
            if k == "files"
                && let Value::Object(files) = child
            {
                for f in files.values_mut() {
                    if let Some(p) = f.get("path").and_then(Value::as_str) {
                        let bytes =
                            std::fs::read(base.join(p)).with_context(|| format!("read {p}"))?;
                        let mode = f.get("mode").cloned();
                        let mut out = Map::new();
                        match String::from_utf8(bytes) {
                            Ok(t) => out.insert("text".into(), Value::String(t)),
                            Err(e) => out.insert(
                                "b64".into(),
                                Value::String(
                                    base64::engine::general_purpose::STANDARD
                                        .encode(e.into_bytes()),
                                ),
                            ),
                        };
                        if let Some(m) = mode {
                            out.insert("mode".into(), m);
                        }
                        *f = Value::Object(out);
                    }
                }
            } else {
                load_files(child, base)?;
            }
        }
    }
    Ok(())
}

fn model_route(name: &str, models: Option<&Path>) -> Result<Value> {
    if name.ends_with(".toml") {
        return toml_file(Path::new(name));
    }
    let candidates: Vec<PathBuf> = match models {
        Some(p) => vec![p.to_path_buf()],
        None => vec![
            PathBuf::from("models.toml"),
            PathBuf::from("examples/models.toml"),
        ],
    };
    for c in candidates {
        if c.exists() {
            let all = toml_file(&c)?;
            return all
                .get(name)
                .cloned()
                .ok_or_else(|| anyhow!("model {name} not in {}", c.display()));
        }
    }
    bail!("no models.toml found (use --models)")
}

fn session_body(s: &SessionArgs) -> Result<Map<String, Value>> {
    let mut env = Map::new();
    for kv in &s.env {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| anyhow!("--env wants K=V"))?;
        env.insert(k.into(), Value::String(v.into()));
    }
    if let Some(t) = &s.task {
        env.insert("OOZ_TASK".into(), Value::String(t.clone()));
    }
    let mut b = Map::new();
    b.insert("env".into(), Value::Object(env));
    if s.usd.is_some() || s.wall.is_some() {
        let mut l = Map::new();
        if let Some(u) = s.usd {
            l.insert("usd".into(), json!(u));
        }
        if let Some(w) = s.wall {
            l.insert("wall_s".into(), json!(w));
        }
        b.insert("limits".into(), Value::Object(l));
    }
    Ok(b)
}

async fn wait_sessions(c: &Client, ids: &[String]) -> Result<Value> {
    let mut done: Vec<Option<Value>> = vec![None; ids.len()];
    let mut last_line = String::new();
    loop {
        let mut status = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            if done[i].is_some() {
                continue;
            }
            let s = c.get(&format!("/v1/sessions/{id}")).await?;
            if s.get("stop").is_some_and(|v| !v.is_null()) {
                done[i] = Some(s);
            } else {
                let calls = s.get("calls").and_then(Value::as_u64).unwrap_or(0);
                let usd = s.get("spent_usd").and_then(Value::as_f64).unwrap_or(0.0);
                status.push(format!(
                    "{}…{} {} calls {calls} ${usd:.4}",
                    &id[..4],
                    &id[id.len() - 4..],
                    s["status"].as_str().unwrap_or("?")
                ));
            }
        }
        if done.iter().all(Option::is_some) {
            break;
        }
        let line = status.join(" | ");
        if line != last_line {
            eprintln!("{line}");
            last_line = line;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(Value::Array(
        done.into_iter()
            .flatten()
            .map(|s| {
                let stop = &s["stop"];
                json!({
                    "session": stop["session"], "reason": stop["reason"], "node": stop["node"],
                    "exit_code": stop["data"]["exit_code"], "calls": stop["data"]["calls"], "usd": stop["data"]["usd"],
                    "entries": s["entries"], "error": stop["data"].get("error"),
                })
            })
            .collect(),
    ))
}

fn print(v: &Value, pretty: bool, kind: &str) {
    if pretty {
        pretty::print(kind, v);
    } else {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
    }
}

#[tokio::main]
async fn main() {
    // Behave like other Unix tools when piped into head: exit quietly instead of panicking.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    if let Err(e) = run().await {
        eprintln!("ooz: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let p = cli.pretty;
    let c = Client::new(cli.url.clone())?;
    match cli.cmd {
        Cmd::Create {
            recipe,
            harness,
            model,
            models,
            backend,
            label,
            why,
        } => {
            let mut world = toml_file(&recipe)?;
            if let Some(b) = backend {
                world["backend"] = json!(b);
            }
            if world.get("backend").is_none() {
                bail!("recipe needs backend (or --backend)");
            }
            let mut harness = toml_file(&harness)?;
            blobify(&c, &mut world).await?;
            blobify(&c, &mut harness).await?;
            let body = json!({
                "world": world,
                "harness": harness,
                "model": model_route(&model, models.as_deref())?,
                "label": label,
                "why": why,
            });
            eprintln!("creating (setup runs in the machine, can take a minute)…");
            print(&c.post("/v1/nodes", body).await?, p, "node");
        }
        Cmd::Run { node, s, label } => {
            let id = c.resolve(&node).await?;
            let mut b = session_body(&s)?;
            b.insert("n".into(), json!(1));
            if let Some(l) = label {
                b.insert("advance".into(), json!(l));
            }
            let r = c
                .post(&format!("/v1/nodes/{id}/fork"), Value::Object(b))
                .await?;
            finish_sessions(&c, r, s.no_wait, p).await?;
        }
        Cmd::Fork {
            node,
            n,
            model,
            models,
            harness,
            why,
            s,
        } => {
            let id = c.resolve(&node).await?;
            let mut b = session_body(&s)?;
            b.insert("n".into(), json!(n));
            b.insert("why".into(), json!(why));
            let mut o = Map::new();
            if let Some(m) = model {
                o.insert("model".into(), model_route(&m, models.as_deref())?);
            }
            if let Some(h) = harness {
                let mut h = toml_file(&h)?;
                blobify(&c, &mut h).await?;
                o.insert("harness".into(), h);
            }
            if !o.is_empty() {
                b.insert("overrides".into(), Value::Object(o));
            }
            let r = c
                .post(&format!("/v1/nodes/{id}/fork"), Value::Object(b))
                .await?;
            finish_sessions(&c, r, s.no_wait, p).await?;
        }
        Cmd::Judge { nodes, with } => {
            let spec = toml_file(&with)?;
            let mut files = Map::new();
            let mut hasher = Sha256::new();
            let base = with.parent().unwrap_or(Path::new("."));
            for f in spec
                .get("files")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let name = f
                    .as_str()
                    .ok_or_else(|| anyhow!("judge files must be names"))?;
                let bytes =
                    std::fs::read(base.join(name)).with_context(|| format!("read {name}"))?;
                hasher.update(name.as_bytes());
                hasher.update(&bytes);
                let fname = Path::new(name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(name);
                files.insert(
                    fname.into(),
                    json!({"b64": base64::engine::general_purpose::STANDARD.encode(&bytes)}),
                );
            }
            hasher.update(
                spec.get("run")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .as_bytes(),
            );
            let mut judge = json!({
                "name": spec.get("name").and_then(Value::as_str).unwrap_or("judge"),
                "source": with.display().to_string(),
                "version": hex::encode(&hasher.finalize()[..6]),
                "run": spec.get("run").ok_or_else(|| anyhow!("judge needs run"))?,
                "files": files,
                "timeout_s": spec.get("timeout_s").cloned().unwrap_or(json!(600)),
            });
            blobify(&c, &mut judge).await?;
            let mut handles = Vec::new();
            for n in nodes {
                let id = c.resolve(&n).await?;
                let body = json!({"judge": judge});
                let http = c.http.clone();
                let url = format!("{}/v1/nodes/{id}/judge", c.url);
                let key = c.key.clone();
                handles.push(tokio::spawn(async move {
                    let cl = Client {
                        http,
                        url: String::new(),
                        key,
                    };
                    cl.send(cl.http.post(url).json(&body)).await
                }));
            }
            let mut out = Vec::new();
            for h in handles {
                out.push(match h.await? {
                    Ok(v) => v,
                    Err(e) => json!({"error": e.to_string()}),
                });
            }
            print(&Value::Array(out), p, "notes");
        }
        Cmd::Label { name, node, rm } => {
            let node = match (rm, node) {
                (true, _) => Value::Null,
                (false, Some(n)) => json!(c.resolve(&n).await?),
                (false, None) => bail!("label needs a node (or --rm)"),
            };
            print(
                &c.put(&format!("/v1/labels/{}", enc(&name)), json!({"node": node}))
                    .await?,
                p,
                "label",
            );
        }
        Cmd::Labels => print(&c.get("/v1/labels").await?, p, "labels"),
        Cmd::Show { id } => print(&c.get(&format!("/v1/show/{}", enc(&id))).await?, p, "show"),
        Cmd::Log {
            kind,
            by,
            after,
            limit,
        } => {
            let mut q = Vec::new();
            if let Some(k) = kind {
                q.push(format!("kind={}", enc(&k)));
            }
            if let Some(b) = by {
                q.push(format!("by={}", enc(&b)));
            }
            if let Some(a) = after {
                q.push(format!("after={}", enc(&a)));
            }
            if let Some(l) = limit {
                q.push(format!("limit={l}"));
            }
            print(
                &c.get(&format!("/v1/records?{}", q.join("&"))).await?,
                p,
                "records",
            );
        }
        Cmd::Leaves { under } => {
            let q = match under {
                Some(u) => format!("?under={}", c.resolve(&u).await?),
                None => String::new(),
            };
            print(&c.get(&format!("/v1/leaves{q}")).await?, p, "nodes");
        }
        Cmd::Lineage { node } => {
            let id = c.resolve(&node).await?;
            print(
                &c.get(&format!("/v1/nodes/{id}/lineage")).await?,
                p,
                "nodes",
            );
        }
        Cmd::Children { node } => {
            let id = c.resolve(&node).await?;
            print(
                &c.get(&format!("/v1/nodes/{id}/children")).await?,
                p,
                "nodes",
            );
        }
        Cmd::History { node, conv, openai } => {
            let id = c.resolve(&node).await?;
            let fmt = if openai { "&format=openai" } else { "" };
            let v = c
                .get(&format!("/v1/nodes/{id}/history?conv={conv}{fmt}"))
                .await?;
            print(&v, p && !openai, "history");
        }
        Cmd::Sessions { live } => print(
            &c.get(if live {
                "/v1/sessions?live=1"
            } else {
                "/v1/sessions"
            })
            .await?,
            p,
            "sessions",
        ),
        Cmd::Wait { sessions } => print(&wait_sessions(&c, &sessions).await?, p, "stops"),
        Cmd::Stop { session } => print(
            &c.post(&format!("/v1/sessions/{session}/stop"), json!({}))
                .await?,
            p,
            "raw",
        ),
        Cmd::Tail { after } => {
            let q = after
                .map(|a| format!("?after={}", enc(&a)))
                .unwrap_or_default();
            let resp = c
                .http
                .get(format!("{}/v1/stream{q}", c.url))
                .bearer_auth(&c.key)
                .timeout(Duration::from_secs(365 * 24 * 3600))
                .send()
                .await?;
            if !resp.status().is_success() {
                bail!("stream: {}", resp.status());
            }
            let mut buf = String::new();
            let mut s = resp.bytes_stream();
            while let Some(chunk) = s.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk?));
                while let Some(i) = buf.find('\n') {
                    let line = buf[..i].trim_end_matches('\r').to_string();
                    buf.drain(..=i);
                    if let Some(d) = line.strip_prefix("data:") {
                        let v: Value = serde_json::from_str(d.trim()).unwrap_or(Value::Null);
                        if p {
                            pretty::record_line(&v);
                        } else {
                            println!("{}", serde_json::to_string(&v)?);
                        }
                    }
                }
            }
        }
        Cmd::Note { node, kind, data } => {
            let node = match node {
                Some(n) => json!(c.resolve(&n).await?),
                None => Value::Null,
            };
            let data: Value = serde_json::from_str(&data).context("--data must be JSON")?;
            print(
                &c.post(
                    "/v1/notes",
                    json!({"node": node, "kind": kind, "data": data}),
                )
                .await?,
                p,
                "raw",
            );
        }
        Cmd::Post { to, text } => {
            print(&c.post("/v1/notes", json!({"node": null, "kind": "msg", "data": {"to": to, "text": text, "via": "cli"}})).await?, p, "raw");
        }
        Cmd::Blob { sha } => {
            let sha = sha.strip_prefix("blob:sha256:").unwrap_or(&sha).to_string();
            if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                bail!(
                    "not a blob reference: {sha:?} (want 64 hex characters or blob:sha256:<hex>; \"null\" usually means the field is missing in the record you read)"
                );
            }
            let resp = c
                .http
                .get(format!("{}/v1/blobs/{sha}", c.url))
                .bearer_auth(&c.key)
                .send()
                .await?;
            if !resp.status().is_success() {
                bail!("blob: {}", resp.status());
            }
            use std::io::Write;
            std::io::stdout().write_all(&resp.bytes().await?)?;
        }
        Cmd::Viz { out, open } => {
            let path = viz::write(&c, &out).await?;
            println!("{}", path.display());
            if open {
                let _ = std::process::Command::new("open").arg(&path).status();
            }
        }
    }
    Ok(())
}

async fn finish_sessions(c: &Client, started: Value, no_wait: bool, p: bool) -> Result<()> {
    let ids: Vec<String> = started["sessions"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if let Some(f) = started["fork_node"].as_str() {
        eprintln!("fork node {f}");
    }
    eprintln!("sessions: {}", ids.join(" "));
    if no_wait {
        print(&started, p, "raw");
        return Ok(());
    }
    print(&wait_sessions(c, &ids).await?, p, "stops");
    Ok(())
}
