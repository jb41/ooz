//! Daemon flows without Docker, in seconds: the real `ooz` binary (`ooz up -d`, daemon and proxy) against a fake world
//! plugin and a fake model provider, both in this file.
//!
//! - The fake world plugin is this test binary started with `--fake-world`: a machine is a directory, a snapshot is a
//!   copy of it, commands run on the host with `sh` in the machine's directory (`$ROOT` is the machine root).
//! - The fake provider is a small HTTP server: every chat call costs $0.20 and answers "hi from fake" (or streams
//!   "Hello there").
//! - One node runs `sh -c "$OOZ_TASK"`, so each session's task is the behavior under test.
//!
//! Covered: create (setup, install, files) → run (label moves) → fork → judge → label, the stop reasons (exit, budget,
//! wall time, `ooz stop`, harness fails to start), the proxy (streaming and plain calls reach the provider with the
//! real key and the route's model name, entries are recorded, 401 for a missing key, 402 past the budget), many
//! sessions recording calls while `ps`, `show` and `log` poll, and the refusal when the proxy is down.
//!
//! Three tests: `flows` (this, `cargo test -p ooz --test flows`), `up_survives_sigpipe` (a second or two: `ooz up`
//! ignores SIGPIPE) and `docker_smoke` (ignored: it needs Docker, `cargo test -p ooz -- --ignored`). The command line
//! is libtest's (`--exact`, `--skip`, `--list`, `--ignored`, as nextest calls it), from libtest-mimic. A watchdog
//! fails a test that has no result after [`WATCHDOG`] (a deadlock shows up as that).

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const OOZ: &str = env!("CARGO_BIN_EXE_ooz");
const COST: f64 = 0.2;
/// `flows` took about 250 s on GitHub's 2-core runner (and on Ubuntu 26.04 pinned to 2 cores) before `exit_reports`,
/// which adds about 35 s (its lost report waits for the daemon's 30 s question), so 450 s leaves room for a slow
/// runner while a deadlock still fails the run in minutes.
const WATCHDOG: Duration = Duration::from_secs(450);

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--fake-world") {
        fake_world::serve();
        return;
    }
    // One test at a time unless --test-threads says otherwise: each starts a daemon and has its own watchdog.
    let mut args = libtest_mimic::Arguments::from_args();
    args.test_threads = Some(args.test_threads.unwrap_or(1));
    let tests = vec![
        libtest_mimic::Trial::test("flows", || {
            flows();
            Ok(())
        }),
        libtest_mimic::Trial::test("up_survives_sigpipe", || {
            up_survives_sigpipe();
            Ok(())
        }),
        libtest_mimic::Trial::test("docker_smoke", || {
            docker_smoke();
            Ok(())
        })
        .with_ignored_flag(true),
    ];
    libtest_mimic::run(&args, tests).exit();
}

/// The native `ooz-bridge` for the fake world's machines (they run on this computer), built with this test's profile:
/// `cargo test -p ooz` does not build another package's binary, and one left from an older build would test old code.
/// Cargo does nothing when it is up to date.
fn native_bridge() -> PathBuf {
    static BRIDGE: OnceLock<PathBuf> = OnceLock::new();
    BRIDGE
        .get_or_init(|| {
            // CARGO_BIN_EXE_ooz is target/<profile dir>/ooz; the dev profile's directory is called debug.
            let profile = match Path::new(OOZ).parent().and_then(Path::file_name) {
                Some(d) if d != "debug" => d.to_string_lossy().into_owned(),
                _ => "dev".to_string(),
            };
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let o = Command::new(cargo)
                .args(["build", "-p", "ooz-bridge", "--bin", "ooz-bridge"])
                .args(["--profile", &profile, "--message-format", "json"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .output()
                .expect("run cargo");
            assert!(
                o.status.success(),
                "cargo build -p ooz-bridge failed:\n{}",
                String::from_utf8_lossy(&o.stderr)
            );
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .find(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "ooz-bridge")
                .and_then(|m| m["executable"].as_str().map(PathBuf::from))
                .expect("cargo build -p ooz-bridge named no executable")
        })
        .clone()
}

fn flows() {
    let t0 = Instant::now();
    let bridge = native_bridge();
    assert!(bridge.is_file(), "{}", bridge.display());
    let up = Upstream::start();
    let p = Project::new(up.port);
    let _watchdog = watchdog(p.root.clone(), false);
    let guard = Down {
        root: p.root.clone(),
        docker: false,
    };

    p.ok(&["up", "-d"]);
    assert!(
        p.root.join(".ooz/plugins/conformance.py").is_file(),
        "ooz up writes the conformance check next to the plugins"
    );
    // Versions: --version and `ooz version` name the release, the commit and the build; the daemon is this build.
    let v = p.ok(&["--version"]);
    assert!(
        v.starts_with(&format!("ooz {} (", env!("CARGO_PKG_VERSION"))) && v.contains(", built "),
        "{v}"
    );
    let ver = p.json(&["version"]);
    assert_eq!(
        (
            ver["client"]["version"].as_str(),
            ver["daemon"]["up"].as_bool(),
            ver["daemon"]["same_build"].as_bool()
        ),
        (Some(env!("CARGO_PKG_VERSION")), Some(true), Some(true)),
        "{ver}"
    );
    assert_eq!(
        p.json(&["status"])["daemon"]["build"]["line"],
        ver["client"]["line"],
        "ooz status shows the daemon's build"
    );
    // ooz self update only updates an ooz its installer put in place; this one is built from source.
    let o = p.run(&["self", "update"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(7) && err.contains("built from source") && err.contains("git pull"),
        "{err}"
    );
    println!(
        "ok   --version, ooz version, ooz status: the release, commit and build of the CLI and the daemon; self update of a source build refused"
    );
    up_guards(&p, up.port);
    let providers = p.json(&["provider", "ls"]);
    let row = |n: &str| {
        providers
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == n)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(
        (row("up")["source"].as_str(), row("up")["key_set"].as_bool()),
        (Some("ooz.toml"), Some(true))
    );
    assert_eq!(row("nokey")["key_set"], false);
    assert_eq!(row("up")["key_from"], ".env");
    assert_eq!(
        (
            row("groq")["source"].as_str(),
            row("llamacpp")["cost"].as_str()
        ),
        (Some("built in"), Some("free"))
    );
    println!("ok   provider ls: built-in and ooz.toml providers, keys set or missing");
    let t = p.json(&["provider", "test", "up/fake-model"]);
    assert_eq!(
        (t["ok"].as_bool(), t["calls"].as_array().map(Vec::len)),
        (Some(true), Some(2)),
        "{t}"
    );
    assert_eq!(
        (
            t["calls"][0]["tool_calls"].as_u64(),
            t["calls"][0]["cost_from"].as_str()
        ),
        (Some(1), Some("provider")),
        "{t}"
    );
    let t = p.run(&["provider", "test", "far/nocost-x", "--json"]);
    let v: Value = serde_json::from_slice(&t.stdout).unwrap_or_default();
    assert!(
        t.status.success()
            && v["problems"]
                .to_string()
                .contains("budgets are not enforced"),
        "{v}"
    );
    // The text form: a mark per call, a warning (not a failure) for the missing cost, the verdict marked.
    let t = p.ok(&["provider", "test", "far/nocost-x"]);
    assert!(
        t.contains("  ✓ call 1 (streamed tool call)")
            && t.contains("  ✓ call 2 (answer to the tool result)")
            && t.contains("  ! no cost")
            && t.ends_with("✓ ok\n")
            && !t.contains('\x1b'),
        "{t}"
    );
    let t = p.run(&["provider", "test", "late/m"]);
    assert!(
        !t.status.success() && String::from_utf8_lossy(&t.stderr).contains("LATE_KEY is not set")
    );
    println!(
        "ok   provider test: a streamed tool call and the answer to its result; missing cost and key reported"
    );
    up.requests.lock().unwrap().clear();
    let backends = p.json(&["backend", "ls"]);
    let names: Vec<&str> = backends
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert!(
        names.contains(&"fake") && names.contains(&"docker"),
        "{backends}"
    );
    let o = p.run(&["backend", "test", "nosuch"]);
    assert!(
        !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("→ ooz help backends")
    );
    println!("ok   backend ls, backend test with an unknown name");
    let n0 = create(&p);
    stop_reasons_and_proxy(&p, &up, &n0);
    messages_api(&p, &n0);
    responses_api(&p, &n0);
    mcp_endpoint(&p, &n0);
    fork_judge_label(&p);
    watching(&p, &n0);
    error_kinds(&p, &n0);
    fork_partial(&p, &n0);
    restore_config(&p, &n0);
    judge_detached(&p, &n0);
    one_session_per_agent(&p, &n0);
    harness_versions(&p, &n0);
    freeze_failures(&p, &n0);
    snapshots(&p, &n0);
    sleep_and_wake(&p, &n0);
    quiet_sleep(&p, &n0);
    alarm(&p, &n0);
    doorbell(&p);
    exit_reports(&p, &n0);
    webhooks(&p);
    forks(&p);
    graph_reads(&p);
    concurrency(&p, &n0);
    rejected_field(&p, &up, &n0);
    needed_field(&p, &up, &n0);
    prices_and_reload(&p, &up, &n0);
    pin_warning(&p, &n0);
    prune(&p, &n0);
    session_limit(&p, &n0);
    missing_bridge(&p);
    down_and_reattach(&p, &n0);
    proxy_down(&p, &n0);
    drop(guard);
    let _ = std::fs::remove_dir_all(&p.root);
    println!("flows: all passed in {:.1}s", t0.elapsed().as_secs_f64());
}

/// create with setup, install and a file; the label points at the new node.
fn create(p: &Project) -> String {
    let node = p.json(&[
        "create",
        "--image",
        "fake-image",
        "--setup",
        "echo built > built.txt",
        "--install",
        "echo installed > installed.txt",
        "--command",
        "sh -c \"$OOZ_TASK\"",
        "--file",
        "call.sh:/work/call.sh",
        "--label",
        "base",
    ]);
    let n0 = node["id"].as_str().expect("node id").to_string();
    assert_eq!(p.ok(&["show", "base", "-q"]).trim(), n0);
    println!("ok   create: node {n0} with setup, install and files, label base");
    n0
}

/// A harness that speaks Anthropic's Messages API (Claude Code) on an OpenAI Chat route: `/v1/messages` on the proxy
/// turns the call into Chat and the answer back, streamed and not, and the call is recorded like any other.
fn messages_api(p: &Project, n0: &str) {
    let call = |stream: bool| {
        format!(
            r#"curl -sN "$OPENAI_BASE_URL/messages" -H "x-api-key: $OPENAI_API_KEY" -H 'content-type: application/json' -d '{{"model":"claude-x","max_tokens":100,"stream":{stream},"messages":[{{"role":"user","content":"hi"}}]}}'"#
        )
    };
    let task = format!("{}; echo; echo ====; {}", call(false), call(true));
    let r = p.json(&["fork", n0, "--task", &task]);
    assert_eq!(r[0]["calls"], 2, "{r}");
    let node = r[0]["node"].as_str().unwrap().to_string();
    let show = p.json(&["show", &node]);
    let out = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    let (plain, streamed) = out.split_once("====").expect("both answers");
    let v: Value = serde_json::from_str(plain.trim()).unwrap_or_else(|e| panic!("{e}: {plain}"));
    assert!(
        v["type"] == "message"
            && v["model"] == "claude-x"
            && v["content"][0]["text"] == "hi from fake",
        "{v}"
    );
    assert!(
        streamed.contains("event: message_start")
            && streamed.contains("\"text_delta\",\"text\":\" there\"")
            && streamed
                .trim_end()
                .ends_with("data: {\"type\":\"message_stop\"}"),
        "{streamed}"
    );
    let history = p.ok(&["history", &node]);
    assert!(
        history.contains("Hello there"),
        "recorded as an OpenAI Chat conversation: {history}"
    );
    let t = &show["made_by"]["telemetry"];
    assert!(
        t["calls"] == 2
            && t["model_share"]
                .as_f64()
                .is_some_and(|x| (0.0..=1.0).contains(&x))
            && t["latency_ms_median"].is_number()
            && t["tokens"]["in"].as_u64().is_some_and(|n| n > 0),
        "telemetry of the session that made the node: {t}"
    );
    println!(
        "ok   /v1/messages on an OpenAI Chat route: an answer and a stream in Messages' shape, the call recorded"
    );
}

/// The daemon's MCP endpoint: a harness with `mcp = true` gets OOZ_MCP_URL; initialize, tools/list and tools/call run
/// the agent's reads and posts with its session token; a missing token is 401; a harness without `mcp` has no URL.
fn mcp_endpoint(p: &Project, n0: &str) {
    let call = |body: &str| {
        format!(
            r#"curl -s "$OOZ_MCP_URL" -H "Authorization: Bearer $OOZ_SESSION_TOKEN" -H 'content-type: application/json' -H 'accept: application/json, text/event-stream' -d '{body}'"#
        )
    };
    let steps = [
        call(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"flows","version":"1"}}}"#),
        call(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).replace("curl -s", "curl -s -o /dev/null -w '%{http_code}'"),
        call(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#),
        call(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"whoami","arguments":{}}}"#),
        call(r##"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"post","arguments":{"to":"#mcp","text":"hello over mcp"}}}"##),
        call(r##"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"read","arguments":{"to":"#mcp"}}}"##),
        call(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"fork","arguments":{}}}"#),
        r#"curl -s -o /dev/null -w '%{http_code}' "$OOZ_MCP_URL" -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":7,"method":"ping"}'"#.to_string(),
        r#"printf '%s' "$OOZ_MCP_URL""#.to_string(),
    ];
    let task = steps.join("; echo; echo ====; ");
    let r = p.json(&["fork", n0, "--harness", "mcp", "--task", &task]);
    let node = r[0]["node"].as_str().expect("a node").to_string();
    let show = p.json(&["show", &node]);
    let out = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    let parts: Vec<&str> = out.split("====").map(str::trim).collect();
    assert_eq!(parts.len(), steps.len(), "{out}");
    let j = |i: usize| -> Value {
        serde_json::from_str(parts[i]).unwrap_or_else(|e| panic!("{e}: {}", parts[i]))
    };
    let text = |v: &Value| {
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    let init = j(0);
    assert!(
        init["result"]["protocolVersion"] == "2025-06-18"
            && init["result"]["serverInfo"]["name"] == "ooz",
        "{init}"
    );
    assert_eq!(parts[1], "202", "a notification gets 202 and no body");
    assert_eq!(j(2)["result"]["tools"].as_array().map(Vec::len), Some(13));
    let who = j(3);
    assert!(
        who["result"]["isError"] == false && text(&who).contains("\"left_usd\""),
        "{who}"
    );
    let post = j(4);
    assert!(
        post["result"]["isError"] == false && text(&post).contains("hello over mcp"),
        "{post}"
    );
    assert!(text(&j(5)).contains("hello over mcp"), "{}", parts[5]);
    assert_eq!(j(6)["error"]["code"], -32602, "fork is not an MCP tool");
    assert_eq!(parts[7], "401", "no token");
    assert!(parts[8].ends_with("/mcp"), "OOZ_MCP_URL = {}", parts[8]);
    let notes = p.json(&["log", "--kind", "note"]);
    assert!(
        notes
            .as_array()
            .into_iter()
            .flatten()
            .any(|n| n["rec"]["data"]["via"] == "mcp"),
        "the post is recorded with via: mcp"
    );
    // `log -n 0 -f`, like `tail -n 0 -f`: only records written after it started (here labels: other sessions may
    // still write entries).
    let mut follow = Command::new(OOZ)
        .arg("-C")
        .arg(&p.root)
        .args(["log", "-n", "0", "-f", "--kind", "label", "--json"])
        .env_remove("OOZ_URL")
        .env_remove("OOZ_KEY")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    p.ok(&["label", "followed", n0]);
    std::thread::sleep(Duration::from_millis(800));
    let _ = follow.kill();
    let mut seen = String::new();
    follow
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut seen)
        .unwrap();
    let _ = follow.wait();
    // `--json`: the records read first (none with -n 0), then one line per new record.
    let new: Vec<&str> = seen.lines().skip(1).collect();
    assert!(
        seen.starts_with("[]\n") && !new.is_empty() && new.iter().all(|l| l.contains("followed")),
        "{seen}"
    );
    p.ok(&["label", "-d", "followed"]);
    println!("ok   log -n 0 -f: only the records written after it started");
    // `ooz viz` with text that only looks like a blob reference (an agent may write anything) and a reference to a
    // blob the store does not have: the page is written, without the missing blob.
    let missing = "0".repeat(64);
    p.ok(&["note", n0, "blob:sha256:x"]);
    p.ok(&["note", n0, &format!("blob:sha256:{missing}")]);
    let page = p.root.join("viz.html");
    p.ok(&["viz", "-o", page.to_str().unwrap()]);
    let html = std::fs::read_to_string(&page).unwrap();
    assert!(
        html.contains("blob:sha256:x") && !html.contains(&format!("\"sha256\":\"{missing}\"")),
        "the missing blob is left out"
    );
    // run/fork --file keeps an executable executable, like create --file and `docker cp`.
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = p.root.join("exe.sh");
        std::fs::write(&exe, "#!/bin/sh\necho exe-ran\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let r = p.json(&[
        "fork",
        n0,
        "--file",
        "exe.sh:/work/exe.sh",
        "--task",
        "./exe.sh",
    ]);
    assert_eq!(r[0]["exit_code"], 0, "{r}");
    println!(
        "ok   viz: text that looks like a blob reference and a missing blob; fork --file: an executable stays executable"
    );
    let r = p.json(&["fork", n0, "--task", r#"printf '[%s]' "$OOZ_MCP_URL""#]);
    let show = p.json(&["show", r[0]["node"].as_str().unwrap()]);
    let out = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    assert_eq!(out, "[]", "a harness without mcp has no OOZ_MCP_URL");
    println!(
        "ok   MCP: OOZ_MCP_URL only with mcp = true; initialize, tools/list (13), whoami, post (via mcp), read; fork refused; 401 without a token"
    );
}

/// A harness that speaks OpenAI's Responses API (Codex CLI) on an OpenAI Chat route: `/v1/responses` turns the call
/// into Chat and the answer back, streamed and not; a stored conversation (`previous_response_id`) is refused.
fn responses_api(p: &Project, n0: &str) {
    let call = |stream: bool| {
        format!(
            r#"curl -sN "$OPENAI_BASE_URL/responses" -H "Authorization: Bearer $OPENAI_API_KEY" -H 'content-type: application/json' -d '{{"model":"ooz","stream":{stream},"store":false,"input":[{{"type":"message","role":"developer","content":[{{"type":"input_text","text":"Be brief."}}]}},{{"type":"message","role":"user","content":[{{"type":"input_text","text":"hi"}}]}}]}}'"#
        )
    };
    let stored = r#"curl -s -o /dev/null -w '%{http_code}' "$OPENAI_BASE_URL/responses" -H "Authorization: Bearer $OPENAI_API_KEY" -H 'content-type: application/json' -d '{"model":"ooz","previous_response_id":"resp_1","input":"hi"}'"#;
    let task = format!(
        "{}; echo; echo ====; {}; echo ====; {stored}",
        call(false),
        call(true)
    );
    let r = p.json(&["fork", n0, "--task", &task]);
    assert_eq!(r[0]["calls"], 2, "{r}");
    let node = r[0]["node"].as_str().unwrap().to_string();
    let show = p.json(&["show", &node]);
    let out = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    let parts: Vec<&str> = out.split("====").collect();
    assert_eq!(parts.len(), 3, "{out}");
    let v: Value =
        serde_json::from_str(parts[0].trim()).unwrap_or_else(|e| panic!("{e}: {}", parts[0]));
    assert!(
        v["object"] == "response"
            && v["status"] == "completed"
            && v["model"] == "ooz"
            && v["output"][0]["type"] == "message"
            && v["output"][0]["content"][0]["text"] == "hi from fake",
        "{v}"
    );
    let streamed = parts[1];
    assert!(
        streamed.contains("event: response.created")
            && streamed.contains("\"type\":\"response.output_text.delta\"")
            && streamed.contains("event: response.completed")
            && streamed.contains("\"text\":\"Hello there\""),
        "{streamed}"
    );
    assert_eq!(parts[2].trim(), "400", "previous_response_id refused");
    println!(
        "ok   /v1/responses on an OpenAI Chat route: an answer and a stream in the Responses shape; stored conversations refused"
    );
}

fn stop_reasons_and_proxy(p: &Project, up: &Upstream, n0: &str) {
    let start = |args: &[&str]| -> String {
        let mut a = args.to_vec();
        a.extend(["-d", "-q"]);
        p.ok(&a).trim().to_string()
    };
    // Running from the label moves it to the new node when the session ends.
    let s_exit = start(&[
        "run",
        "base",
        "--task",
        "cat ../built.txt ../installed.txt call.sh > seen.txt; echo out; echo err >&2; exit 3",
    ]);
    let s_calls = start(&["fork", n0, "--task", "sh call.sh && sh call.sh stream"]);
    let s_budget = start(&[
        "fork",
        n0,
        "--task",
        "for i in 1 2 3 4 5 6; do sh call.sh; sleep 0.2; done; sleep 30",
    ]);
    let s_call_limit = start(&[
        "fork",
        n0,
        "--calls",
        "2",
        "--budget",
        "5",
        "--task",
        "for i in 1 2 3 4 5 6; do sh call.sh; sleep 0.2; done; sleep 30",
    ]);
    let s_timeout = start(&["fork", n0, "--timeout", "2s", "--task", "sleep 30"]);
    let s_stop = start(&["fork", n0, "--task", "sleep 30"]);
    let s_nokey = start(&[
        "fork",
        n0,
        "--model",
        "nokey/m",
        "--no-budget",
        "--task",
        "sh call.sh",
    ]);
    let s_fail = start(&["fork", n0, "--harness", "broken"]);
    std::thread::sleep(Duration::from_millis(1500));
    // Several IDs, like `docker stop a b`: an ID that is not a live session fails the command at the end, and the
    // ones after it are still stopped.
    let o = p.run(&["stop", "01NOSUCHSESSION", &s_stop, "--json"]);
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(3)
            && rows[0]["error"].is_string()
            && rows[1]["session"] == s_stop.as_str()
            && rows[1].get("error").is_none()
            && err.contains("1 of 2 sessions did not stop"),
        "{rows} {err}"
    );
    let all = [
        &s_exit,
        &s_calls,
        &s_budget,
        &s_call_limit,
        &s_timeout,
        &s_stop,
        &s_nokey,
        &s_fail,
    ];
    let mut args = vec!["wait", "--json"];
    args.extend(all.iter().map(|s| s.as_str()));
    let res = p.json(&args);
    let by: std::collections::HashMap<&str, &Value> = res
        .as_array()
        .expect("wait results")
        .iter()
        .map(|r| (r["session"].as_str().unwrap_or(""), r))
        .collect();
    let r = |s: &str| {
        (*by.get(s)
            .unwrap_or_else(|| panic!("no result for {s}: {res}")))
        .clone()
    };

    let e = r(&s_exit);
    assert_eq!(
        (e["reason"].as_str(), e["exit_code"].as_i64()),
        (Some("exit"), Some(3)),
        "{e}"
    );
    let node = e["node"].as_str().expect("exit froze a node").to_string();
    assert_eq!(
        p.ok(&["show", "base", "-q"]).trim(),
        node,
        "label base moved"
    );
    let show = p.json(&["show", &node]);
    let stdout = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    assert_eq!(stdout, "out\n");
    println!("ok   stop reason exit: exit code 3, stdout kept, label moved to {node}");

    let c = r(&s_calls);
    assert_eq!(
        (c["reason"].as_str(), c["calls"].as_u64()),
        (Some("exit"), Some(2)),
        "{c}"
    );
    // Two calls with different first messages are two conversations: read every entry the session wrote.
    let by = format!("session:{s_calls}");
    let hist = p.ok(&["log", "--kind", "entry", "--by", &by, "--json"]);
    assert!(
        hist.contains("hi from fake"),
        "plain answer recorded: {hist}"
    );
    assert!(
        hist.contains("Hello there"),
        "streamed answer assembled and recorded: {hist}"
    );
    let reqs = up.requests.lock().unwrap().clone();
    assert!(!reqs.is_empty());
    for q in &reqs {
        assert_eq!(
            q["auth"], "Bearer fk-test-123",
            "the proxy sends the real key"
        );
        assert_eq!(
            q["body"]["model"], "fake-model",
            "the route's model name, not the harness's"
        );
        assert!(
            !q["body"].to_string().contains("provider_specific_fields"),
            "the proxy drops provider_specific_fields: {q}"
        );
    }
    println!(
        "ok   proxy: plain and streamed calls reach the provider with the real key, entries recorded"
    );

    let b = r(&s_budget);
    assert_eq!(b["reason"], "limit", "{b}");
    assert!(b["error"].as_str().unwrap_or("").contains("budget"), "{b}");
    assert_eq!(
        b["calls"].as_u64(),
        Some(3),
        "$0.50 budget, $0.20 per call: {b}"
    );
    let shown = p.ok(&["show", &s_budget]);
    assert!(
        shown.contains("limit")
            && shown.contains("spent $0.6000 / $0.50")
            && shown.contains("calls 3 / 300"),
        "{shown}"
    );
    let ps = p.ok(&["ps", "-a"]);
    let row = ps
        .lines()
        .find(|l| l.starts_with(s_budget.as_str()))
        .unwrap_or("");
    assert!(
        ps.starts_with("SESSION ") && ps.contains("SPENT / BUDGET"),
        "{ps}"
    );
    assert!(
        row.contains("$0.6000 / $0.50") && row.contains(" / 1m"),
        "{row}"
    );
    println!(
        "ok   stop reason limit: budget spent after 3 calls; ps -a and show say $0.6000 / $0.50, 3 / 300 calls"
    );

    // `--calls 2` under a budget that would allow 25 calls: the call limit stops it.
    let c = r(&s_call_limit);
    assert_eq!(
        (c["reason"].as_str(), c["calls"].as_u64()),
        (Some("limit"), Some(2)),
        "{c}"
    );
    let shown = p.ok(&["show", &s_call_limit]);
    assert!(
        shown.contains("spent $0.4000 / $5.00") && shown.contains("calls 2 / 2"),
        "{shown}"
    );
    let o = p.run(&["fork", n0, "--calls", "0", "-d"]);
    assert_eq!(o.status.code(), Some(2), "--calls 0 is refused by the CLI");
    println!(
        "ok   stop reason limit: --calls 2 stops a session after 2 calls; --calls 0 is refused"
    );

    let t = r(&s_timeout);
    assert_eq!(t["reason"], "limit", "{t}");
    assert!(
        t["error"].as_str().unwrap_or("").contains("wall time"),
        "{t}"
    );
    assert!(
        t["node"].is_string(),
        "a timed-out session still freezes: {t}"
    );
    println!("ok   stop reason limit: wall time");

    let k = r(&s_stop);
    assert_eq!(k["reason"], "killed", "{k}");
    assert!(k["node"].is_string(), "{k}");
    println!("ok   stop reason killed: ooz stop, still frozen into a node");

    let n = r(&s_nokey);
    let out = p.ok(&[
        "cat",
        p.json(&["show", n["node"].as_str().unwrap_or("")])["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    assert!(
        out.contains("upstream_key_missing") && out.contains("HTTP 401"),
        "{out}"
    );
    println!("ok   proxy: 401 upstream_key_missing when the key is not in .env");

    let f = r(&s_fail);
    assert_eq!(f["reason"], "error", "{f}");
    println!("ok   stop reason error: the harness did not start");
}

fn fork_judge_label(p: &Project) {
    let ids = p.ok(&[
        "fork",
        "base",
        "-n",
        "2",
        "--task",
        "echo child > child.txt; echo more >> seen.txt; mkdir -p __pycache__ ../opt/ooz; echo x > __pycache__/m.pyc; echo x > ../opt/ooz/w.yaml",
        "-d",
        "-q",
    ]);
    let mut args = vec!["wait", "-q"];
    args.extend(ids.split_whitespace());
    p.ok(&args);
    let tips = p.ok(&["ls", "-q", "--under", "base"]);
    let tips: Vec<&str> = tips.split_whitespace().collect();
    assert_eq!(tips.len(), 2, "two forks under base: {tips:?}");
    let mut args = vec!["judge", "--with", "j", "--json"];
    args.extend(&tips);
    let verdicts = p.json(&args);
    for v in verdicts.as_array().expect("verdicts") {
        assert_eq!(v["data"]["score"], 0.75, "{v}");
        assert_eq!(v["data"]["result"]["n"], 4, "{v}");
        let out = p.ok(&["cat", v["data"]["output"].as_str().unwrap_or("")]);
        assert!(
            out.contains("built") && out.contains("child"),
            "the judge sees the node's disk: {out}"
        );
    }
    let overlaps =
        || std::fs::read_to_string(p.root.join(".fake-world/judge.log")).unwrap_or_default();
    assert_eq!(
        overlaps(),
        "",
        "ooz judge runs one verdict at a time by default"
    );
    let pair = p.root.join(".fake-world/judge-pair");
    std::fs::create_dir(&pair).unwrap();
    let mut args = vec!["judge", "--with", "j", "-j", "2", "--json"];
    args.extend(&tips);
    p.json(&args);
    std::fs::remove_dir_all(&pair).unwrap();
    assert!(
        overlaps().contains("overlap"),
        "-j 2 runs two verdicts at once"
    );
    // A verdict request that fails (a judge file the daemon refuses) is a row, and the command fails with its kind.
    std::fs::write(p.root.join(".bad.sh"), "true\n").unwrap();
    let bad = p.root.join("bad-judge.toml");
    std::fs::write(&bad, "files = [\".bad.sh\"]\ncommand = \"true\"\n").unwrap();
    let o = p.run(&[
        "judge",
        "--with",
        bad.to_str().unwrap(),
        tips[0],
        tips[1],
        "--json",
    ]);
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(6)
            && rows.as_array().map(Vec::len) == Some(2)
            && rows[1]["error"]
                .as_str()
                .is_some_and(|e| e.contains("bad judge file name"))
            && err.contains("2 of 2 nodes were not judged"),
        "{rows} {err}"
    );
    p.ok(&["label", "best", tips[0]]);
    assert_eq!(p.json(&["label"])["best"], tips[0]);

    // ooz diff between the parent and a child
    let stat = p.ok(&["diff", "base", tips[0], "--stat"]);
    assert_eq!(
        stat,
        "A  /work/child.txt\nM  /work/seen.txt\n2 files changed: 1 added, 1 modified\n"
    );
    let full = p.ok(&["diff", "base", tips[0]]);
    assert!(
        full.contains("+++ b/work/child.txt") && full.contains("+child"),
        "{full}"
    );
    assert!(
        full.contains("--- a/work/seen.txt") && full.contains("+more"),
        "{full}"
    );
    let code = |args: &[&str]| p.run(args).status.code();
    assert_eq!(code(&["diff", "-q", "base", tips[0]]), Some(1));
    assert_eq!(
        code(&["diff", "-q", "base", tips[0], "seen.txt"]),
        Some(1),
        "relative to the workdir"
    );
    assert_eq!(
        code(&["diff", "-q", "base", tips[0], "/work/call.sh"]),
        Some(0)
    );
    assert_eq!(code(&["diff", "-q", tips[0], tips[0]]), Some(0));
    // Ignore patterns: --ignore and [diff] ignore in ooz.toml, a name anywhere or a directory anywhere.
    let st = p.ok(&["diff", "base", tips[0], "--stat", "--ignore", "child.*"]);
    assert_eq!(st, "M  /work/seen.txt\n1 file changed: 1 modified\n");
    let st = p.ok(&["diff", "base", tips[0], "--stat", "--ignore", "work/", "-q"]);
    assert_eq!(st, "", "a directory pattern matches at any depth");
    let toml = p.root.join("ooz.toml");
    let before = std::fs::read_to_string(&toml).unwrap();
    std::fs::write(
        &toml,
        format!("{before}\n[diff]\nignore = [\"seen.txt\"]\n"),
    )
    .unwrap();
    let st = p.ok(&["diff", "base", tips[0], "--stat", "--ignore", "child.txt"]);
    std::fs::write(&toml, before).unwrap();
    assert!(
        st.starts_with("no changes"),
        "[diff] ignore and --ignore add up: {st}"
    );
    let o = p.run(&["diff", "base", tips[0], "--ignore", "a'b", "--json"]);
    assert_eq!(
        o.status.code(),
        Some(6),
        "a pattern with a quote is invalid"
    );
    // Colors: never into a pipe or with --json; --color always forces them, like git.
    assert!(!full.contains('\x1b'), "no colors into a pipe");
    let colored = p.ok(&["diff", "base", tips[0], "--color", "always"]);
    assert!(colored.contains("\x1b[32m+child\x1b[0m"), "{colored}");
    let st = p.ok(&["diff", "base", tips[0], "--stat", "--color", "always"]);
    assert!(st.contains("\x1b[32mA\x1b[0m  /work/child.txt"), "{st}");
    let o = p.run(&["diff", "base", tips[0], "--color", "always", "--json"]);
    assert!(
        !String::from_utf8_lossy(&o.stdout).contains('\x1b'),
        "--json is never colored"
    );
    let ps = p.ok(&["ps", "-a", "--color", "always"]);
    assert!(ps.contains("\x1b[32mexit 0\x1b[0m"), "{ps}");
    let lineage = p.ok(&["lineage", "best", "-q"]);
    assert!(lineage.lines().count() >= 3, "{lineage}");
    println!(
        "ok   fork -n 2, judge (one at a time, -j 2 at once), label, lineage, diff (--stat, -q, PATH, --ignore, [diff] ignore), --color"
    );
}

/// What `run`, `fork` and `wait` print while they watch: the session IDs go to stderr at the start in every mode,
/// with the `ooz wait` command that follows them, so a watcher that is cut off can find its sessions again.
fn watching(p: &Project, n0: &str) {
    for mode in ["--json", "-q"] {
        let o = p.run(&["fork", n0, "-n", "2", "--task", "true", mode]);
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        let line = err
            .lines()
            .find(|l| l.starts_with("sessions "))
            .unwrap_or_else(|| {
                panic!("fork {mode} prints its session IDs on stderr at the start: {err}")
            });
        let ids: Vec<&str> = line
            .trim_start_matches("sessions ")
            .split("  (")
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        assert!(
            o.status.success()
                && ids.len() == 2
                && line.contains(&format!("ooz wait {}", ids.join(" "))),
            "{err}"
        );
        if mode == "--json" {
            let v: Value = serde_json::from_str(&out).expect("fork --json result");
            assert!(ids.iter().all(|id| v.to_string().contains(id)), "{v}");
        } else {
            assert_eq!(
                out.split_whitespace().count(),
                2,
                "-q: only the two new nodes on stdout: {out}"
            );
        }
    }
    // Ctrl-C stops the watching, not the session: exit 130, what still runs, and the command that watches it again.
    let long = p.ok(&["fork", n0, "--task", "sleep 30", "-d", "-q"]);
    let long = long.trim();
    let child = Command::new(OOZ)
        .arg("-C")
        .arg(&p.root)
        .args(["wait", long])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ooz wait");
    std::thread::sleep(Duration::from_millis(1500));
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill -INT");
    let o = child.wait_with_output().expect("ooz wait output");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(130) && err.contains(&format!("watch them again: ooz wait {long}")),
        "{:?} {err}",
        o.status
    );
    assert_eq!(
        p.json(&["show", long])["status"],
        "running",
        "the session outlives the watcher"
    );
    println!(
        "ok   run/fork --json and -q: session IDs and the ooz wait command on stderr at the start; Ctrl-C leaves the session running"
    );

    // --timeout and --any return early with {ended, running, next}; 124 when the time ran out.
    let quick = p.ok(&["fork", n0, "--task", "true", "-d", "-q"]);
    let quick = quick.trim();
    p.ok(&["wait", "-q", quick]);
    let o = p.run(&["wait", quick, long, "--timeout", "2s", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    assert_eq!(o.status.code(), Some(124), "{v}");
    assert_eq!(
        (
            v["ended"][0]["session"].as_str(),
            v["running"][0]["session"].as_str(),
            v["next"].as_str()
        ),
        (
            Some(quick),
            Some(long),
            Some(format!("ooz wait {long} --timeout 2s").as_str())
        ),
        "{v}"
    );
    let o = p.run(&["wait", quick, long, "--any", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    assert!(
        o.status.success()
            && v["ended"][0]["session"] == quick
            && v["next"] == format!("ooz wait {long} --any"),
        "{v}"
    );
    let o = p.run(&["wait", long, "--timeout", "1", "-q"]);
    assert!(
        o.status.code() == Some(124)
            && o.stdout.is_empty()
            && String::from_utf8_lossy(&o.stderr)
                .contains(&format!("next: ooz wait {long} --timeout 1")),
        "{o:?}"
    );
    let o = p.run(&["wait", long, "--timeout", "1s"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.code() == Some(124)
            && text.contains(&format!("running  session {long}"))
            && text.contains(&format!(
                "time is up (1s); the sessions keep running. Watch the rest: ooz wait {long} --timeout 1s"
            )),
        "{text}"
    );
    let o = p.run(&[
        "run",
        n0,
        "--task",
        "sleep 30",
        "--wait-timeout",
        "1s",
        "--json",
    ]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    let ran = v["running"][0]["session"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(
        o.status.code() == Some(124)
            && !ran.is_empty()
            && String::from_utf8_lossy(&o.stderr).contains(&format!("sessions {ran}")),
        "{v}"
    );
    let o = p.run(&["fork", n0, "-n", "2", "--task", "true", "--any", "--json"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    assert!(
        o.status.success() && !v["ended"].as_array().is_none_or(Vec::is_empty),
        "{v}"
    );
    let o = p.run(&["run", n0, "-d", "--wait-timeout", "1s"]);
    assert_eq!(o.status.code(), Some(2), "-d and --wait-timeout conflict");
    for s in [long, ran.as_str()] {
        p.ok(&["stop", s]);
    }
    p.ok(&["wait", "-q", long, &ran]);
    println!(
        "ok   wait --timeout / --any, run --wait-timeout, fork --any: what ended, what runs, the next command; exit 124 on time"
    );
}

/// Every error has a kind with a fixed exit code; with --json it is one JSON object on stderr (`ooz help errors`).
fn error_kinds(p: &Project, n0: &str) {
    let err = |args: &[&str]| -> (Option<i32>, Value, String) {
        let o = p.run(args);
        let text = String::from_utf8_lossy(&o.stderr).into_owned();
        (
            o.status.code(),
            serde_json::from_str(text.trim()).unwrap_or_default(),
            text,
        )
    };
    let (code, _, text) = err(&["show", "nosuch"]);
    assert!(code == Some(3) && text.starts_with("ooz: nosuch"), "{text}");
    let (code, e, _) = err(&["show", "nosuch", "--json"]);
    assert_eq!(
        (
            code,
            e["error"]["kind"].as_str(),
            e["error"]["exit_code"].as_i64()
        ),
        (Some(3), Some("not_found"), Some(3)),
        "{e}"
    );
    let (code, e, _) = err(&["provider", "test", "late/m", "--json"]);
    assert_eq!(
        (
            code,
            e["error"]["kind"].as_str(),
            e["error"]["hint"].as_str()
        ),
        (Some(4), Some("not_configured"), Some("ooz help providers")),
        "{e}"
    );
    let (code, e, _) = err(&["wait", n0, "--timeout", "soon", "--json"]);
    assert_eq!(
        (code, e["error"]["kind"].as_str()),
        (Some(6), Some("invalid")),
        "{e}"
    );
    let busy = p.ok(&["fork", n0, "--task", "sleep 30", "-d", "-q"]);
    let busy = busy.trim();
    let (code, e, _) = err(&["run", busy, "--json"]);
    assert_eq!(
        (code, e["error"]["kind"].as_str()),
        (Some(7), Some("conflict")),
        "{e}"
    );
    p.ok(&["stop", busy]);
    p.ok(&["wait", "-q", busy]);
    let (code, e, _) = err(&["wait", "--bogus", "--json"]);
    assert_eq!(
        (code, e["error"]["kind"].as_str()),
        (Some(2), Some("usage")),
        "{e}"
    );
    let (code, _, text) = err(&["wait", "--bogus"]);
    assert!(
        code == Some(2) && text.contains("unexpected argument"),
        "{text}"
    );
    println!(
        "ok   error kinds: not_found 3, not_configured 4, invalid 6, conflict 7, usage 2; JSON on stderr with --json"
    );
}

/// A freeze that fails is tried again; one that keeps failing keeps the machine and the open session, and `ooz stop`
/// tries again, so the agent's work is not lost.
/// A fork whose copies cannot all start (one restore fails, as on a provider's quota): the other runs and its ID
/// prints, the error goes to stderr, the exit code is 8 (failed).
fn fork_partial(p: &Project, n0: &str) {
    std::fs::write(p.root.join(".fake-world/restore-fails-once"), "").unwrap();
    let o = p.run(&["fork", n0, "-n", "2", "--task", "exit 0", "-d", "-q"]);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
    );
    let ids: Vec<&str> = out.split_whitespace().collect();
    assert_eq!(o.status.code(), Some(8), "{out} {err}");
    assert_eq!(
        ids.len(),
        1,
        "the copy that started is reported: {out} {err}"
    );
    assert!(
        err.contains("did not start: ") && err.contains("1 of 2 sessions did not start"),
        "{err}"
    );
    assert_eq!(p.json(&["wait", ids[0]])[0]["reason"], "exit");
    println!(
        "ok   fork -n 2 with one copy that cannot start: the other runs and is reported, the error on stderr, exit 8"
    );
}

/// A restore gets the backend's table from ooz.toml as `config`, like `create` in its recipe: copies and wakes keep
/// the settings (`timeout_s`) a snapshot does not carry.
fn restore_config(p: &Project, n0: &str) {
    let _ = std::fs::remove_file(p.root.join(".fake-world/restore-config.json"));
    let sid = p.ok(&["run", n0, "--task", "exit 0", "-d", "-q"]);
    assert_eq!(p.json(&["wait", sid.trim()])[0]["reason"], "exit");
    let sent = std::fs::read_to_string(p.root.join(".fake-world/restore-config.json")).unwrap();
    let config: serde_json::Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(config["timeout_s"], 7200, "{sent}");
    assert!(
        config["command"]
            .as_str()
            .is_some_and(|c| c.ends_with("--fake-world")),
        "{sent}"
    );
    println!(
        "ok   restore gets the backend's [backends.NAME] table as config (timeout_s for the copies)"
    );
    // The daemon's own keys in that table reach the plugin pool from `ooz up`.
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
    assert!(
        log.contains("world fake: at most 8 machine starts at once (ooz.toml)")
            && log.contains("world fake: started plugin process 1 of at most 32:"),
        "the pool's limits in the daemon log:\n{}",
        p.log_tail()
    );
    println!(
        "ok   [backends.NAME] parallel_starts reaches the plugin pool; plugin_processes is 32 by default"
    );
}

/// What is kept at the backend. `--rm` destroys the machine at the end without a freeze: the session ends as a node
/// without a disk, which fork, diff and judge refuse with the reason; a label run from stays where it is.
fn snapshots(p: &Project, n0: &str) {
    let count = |dir: &str| {
        std::fs::read_dir(p.root.join(".fake-world").join(dir))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let (snaps, machines) = (count("snapshots"), count("machines"));
    let sid = p.ok(&[
        "run",
        n0,
        "--rm",
        "--task",
        "echo gone > gone.txt",
        "-d",
        "-q",
    ]);
    let r = p.json(&["wait", sid.trim()]);
    assert!(r[0]["reason"] == "exit" && r[0]["exit_code"] == 0, "{r}");
    let node = r[0]["node"].as_str().unwrap().to_string();
    assert_eq!(count("snapshots"), snaps, "--rm makes no snapshot");
    assert_eq!(count("machines"), machines, "--rm destroys the machine");
    let show = p.json(&["show", &node]);
    assert!(
        show["record"]["rec"]["world"].is_null() && show["record"]["rec"]["data"]["rm"] == true,
        "{show}"
    );
    assert!(p.ok(&["show", &node]).contains("no disk (--rm)"));
    for args in [
        vec!["fork", node.as_str(), "-d", "-q"],
        vec!["diff", n0, node.as_str()],
        vec!["judge", "--with", "j", node.as_str()],
    ] {
        let o = p.run(&args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            o.status.code() == Some(7) && err.contains("has no disk: it ran with --rm"),
            "{args:?}: {err}"
        );
    }
    // Running from a label with --rm leaves the label where it was; an explicit --label is refused.
    p.ok(&["label", "rm-base", n0]);
    let sid = p.ok(&["run", "rm-base", "--rm", "--task", "exit 0", "-d", "-q"]);
    p.json(&["wait", sid.trim()]);
    assert_eq!(p.json(&["label"])["rm-base"], n0);
    let o = p.run(&[
        "run", n0, "--rm", "--label", "rm-x", "--task", "exit 0", "-d",
    ]);
    assert!(
        o.status.code() == Some(6)
            && String::from_utf8_lossy(&o.stderr).contains("--rm keeps no disk"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    p.ok(&["label", "-d", "rm-base"]);
    println!(
        "ok   --rm: no snapshot, the machine destroyed, a node without a disk that fork, diff and judge refuse; labels stay"
    );

    // ooz rm: the snapshot goes, the record stays; a node a label points at needs -f.
    let a = run_node(p, n0, "echo a > a.txt");
    let b = run_node(p, &a, "echo b > b.txt");
    let snap_exists = |id: &str| {
        let snap = p.json(&["show", id])["record"]["rec"]["world"]["snapshot"]
            .as_str()
            .unwrap_or("")
            .to_string();
        p.root.join(".fake-world/snapshots").join(snap).exists()
    };
    p.ok(&["label", "rm-b", &b]);
    let o = p.run(&["rm", &b]);
    assert!(
        o.status.code() == Some(7)
            && String::from_utf8_lossy(&o.stderr).contains("label rm-b points at"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(snap_exists(&b));
    let out = p.ok(&["rm", "-f", "rm-b"]);
    assert!(
        out.contains(&format!("removed the disk of {b}: snapshot")),
        "{out}"
    );
    assert!(!snap_exists(&b), "the snapshot is deleted at the backend");
    assert_eq!(
        p.json(&["show", &b])["record"]["rec"]["disk"]["state"],
        "removed"
    );
    assert!(p.ok(&["show", &b]).contains("disk removed"));
    let o = p.run(&["fork", &b, "-d", "-q"]);
    assert!(
        o.status.code() == Some(7)
            && String::from_utf8_lossy(&o.stderr).contains("has no disk: removed by ooz rm"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        p.run(&["rm", &b]).status.code(),
        Some(7),
        "a removed disk cannot go twice"
    );
    p.ok(&["label", "-d", "rm-b"]);
    // A fork node shares its parent's snapshot: it stays at the backend until the last node using it goes.
    let r = p.json(&["fork", &a, "--harness", "mcp", "--task", "true"]);
    let played = r[0]["node"].as_str().unwrap().to_string();
    let f = p.json(&["show", &played])["record"]["rec"]["parents"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(p.json(&["show", &f])["record"]["rec"]["op"], "fork");
    let out = p.ok(&["rm", &a]);
    assert!(out.contains("stays") && out.contains(&f), "{out}");
    assert!(snap_exists(&a), "the fork node still uses it");
    let out = p.ok(&["rm", &f, "--json"]);
    assert!(out.contains("\"deleted\": true"), "{out}");
    assert!(!snap_exists(&f), "deleted with the last node that used it");
    // A snapshot deleted outside ooz: the restore that finds out notes it on the node, and says so.
    let c = run_node(p, n0, "echo c > c.txt");
    let snap = p.json(&["show", &c])["record"]["rec"]["world"]["snapshot"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::remove_dir_all(p.root.join(".fake-world/snapshots").join(&snap)).unwrap();
    let o = p.run(&["fork", &c, "-d", "-q"]);
    assert!(
        o.status.code() == Some(7)
            && String::from_utf8_lossy(&o.stderr).contains("gone at the backend"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        p.json(&["show", &c])["record"]["rec"]["disk"]["state"],
        "gone"
    );
    assert!(p.ok(&["ls"]).contains("disk gone at the backend"));
    println!(
        "ok   rm: snapshot deleted, record kept, a label needs -f, a shared snapshot stays until its last node; a snapshot gone at the backend is noted when found"
    );
}

/// A daemon whose bridges lack the machines' CPU refuses `ooz create` (exit 4, the hint how to get one) and destroys
/// the machine, instead of making one without `ooz-bridge` as it did.
fn missing_bridge(p: &Project) {
    let bridge = p.root.join("bridge");
    std::fs::create_dir_all(bridge.join("x86_64")).unwrap();
    std::fs::write(bridge.join("x86_64/ooz-bridge"), "another CPU's").unwrap();
    p.ok(&["down", "--force"]);
    p.ok(&["up", "-d"]);
    let machines = || {
        std::fs::read_dir(p.root.join(".fake-world/machines"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let before = machines();
    let o = p.run(&["create", "--image", "fake-image", "--command", "true"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(4)
            && err.contains("no ooz-bridge for this backend's machines (fake)")
            && err.contains("→ ooz help backends"),
        "{err}"
    );
    assert_eq!(machines(), before, "the machine is destroyed");
    std::fs::remove_dir_all(&bridge).unwrap();
    p.ok(&["down", "--force"]);
    p.ok(&["up", "-d"]);
    println!(
        "ok   create without a bridge for the machines' CPU: refused (exit 4) with the hint, the machine destroyed"
    );
}

/// A world made with `--no-internet`: its node says so, and every machine restored from it (a session's, a judge's)
/// comes from a `restore` with `internet: false` and the two addresses it may reach, the daemon's and the proxy's.
/// A world with internet on the same backend gets a plain `restore`. A backend whose plugin cannot start such
/// machines refuses the create (exit 9) before it makes anything. The provider does nothing on the internet for such
/// a session either: the proxy leaves web search, the provider's own tools and content given as a URL out of its
/// calls, and sends the same call of a session with internet as it came. `online`: a node with internet on
/// `fakehost`.
fn no_internet(p: &Project, up: &Upstream, online: &str, daemon_port: &str, proxy_port: &str) {
    let sent = || -> Value {
        let path = p.root.join(".fake-world/restore-internet.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap_or_default()).unwrap_or_default()
    };
    let cut = p.json(&[
        "create",
        "--backend",
        "fakehost",
        "--image",
        "x",
        "--command",
        "sh -c \"$OOZ_TASK\"",
        "--no-internet",
    ]);
    let id = cut["id"].as_str().unwrap_or("").to_string();
    assert_eq!(cut["world"]["recipe"]["internet"], false, "{cut}");
    let line = p.ok(&["ls", "-a"]);
    let row = line.lines().find(|l| l.starts_with(&id)).unwrap_or("");
    assert!(row.contains("no internet"), "{line}");
    assert!(
        !line
            .lines()
            .find(|l| l.starts_with(online))
            .unwrap_or("")
            .contains("no internet"),
        "{line}"
    );
    let reach = json!([
        format!("localhost:{daemon_port}"),
        format!("localhost:{proxy_port}")
    ]);
    let r = p.json(&["fork", &id, "--task", "true"]);
    assert_eq!(r[0]["reason"], "exit", "{r}");
    assert_eq!(
        sent(),
        json!({"internet": false, "reach": reach}),
        "a session's machine"
    );
    // Its child inherits the recipe: a judge of the child gets a machine without internet too.
    let child = r[0]["node"].as_str().unwrap_or("").to_string();
    std::fs::write(
        p.root.join("ok.toml"),
        "command = \"echo '{\\\"score\\\": 1}'\"\n",
    )
    .unwrap();
    p.ok(&["fork", online, "--task", "true"]);
    assert_eq!(
        sent(),
        json!({"internet": null, "reach": reach}),
        "a world with internet: the two addresses to make reachable, and no limit"
    );
    p.json(&["judge", "--with", "ok.toml", &child]);
    assert_eq!(
        sent(),
        json!({"internet": false, "reach": reach}),
        "a judge's machine"
    );
    // The same call from both worlds: one that asks the provider to search and to load a picture from a URL.
    let ask = |marker: &str| {
        format!(
            r#"curl -s "$OPENAI_BASE_URL/chat/completions" -H "Authorization: Bearer $OPENAI_API_KEY" -H 'content-type: application/json' -d '{{"model":"x","plugins":[{{"id":"web"}}],"web_search_options":{{}},"tools":[{{"type":"openrouter:web_search"}},{{"type":"function","function":{{"name":"f","parameters":{{}}}}}}],"messages":[{{"role":"user","content":[{{"type":"text","text":"{marker}"}},{{"type":"image_url","image_url":{{"url":"https://example.com/a.png"}}}}]}}]}}'"#
        )
    };
    p.json(&["fork", &id, "--task", &ask("probe-cut")]);
    p.json(&["fork", online, "--task", &ask("probe-open")]);
    let reqs = up.requests.lock().unwrap().clone();
    let body = |marker: &str| -> Value {
        reqs.iter()
            .map(|q| q["body"].clone())
            .find(|b| b.to_string().contains(marker))
            .unwrap_or_else(|| panic!("no call with {marker} reached the provider"))
    };
    let (cut_call, open_call) = (body("probe-cut"), body("probe-open"));
    assert!(
        cut_call.get("plugins").is_none()
            && cut_call.get("web_search_options").is_none()
            && cut_call["tools"].as_array().map(Vec::len) == Some(1)
            && cut_call["tools"][0]["function"]["name"] == "f",
        "{cut_call}"
    );
    let parts = &cut_call["messages"][0]["content"];
    assert!(
        parts[1]["type"] == "text"
            && parts[1]["text"]
                .as_str()
                .unwrap_or("")
                .contains("https://example.com/a.png")
            && !cut_call.to_string().contains("image_url"),
        "{cut_call}"
    );
    assert!(
        open_call["plugins"][0]["id"] == "web"
            && open_call.get("web_search_options").is_some()
            && open_call["tools"].as_array().map(Vec::len) == Some(2)
            && open_call["messages"][0]["content"][1]["image_url"]["url"]
                == "https://example.com/a.png",
        "a session with internet: the call goes as it came: {open_call}"
    );
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/proxy.log")).unwrap_or_default();
    assert!(
        log.contains("its world has no internet, so the web plugin was left out of its calls")
            && log.contains("so the tool openrouter:web_search was left out")
            && log.contains("so content given as a URL was left out"),
        "the proxy log says what it left out:\n{}",
        log.lines().rev().take(12).collect::<Vec<_>>().join("\n")
    );
    // The default backend's plugin (`fake`) cannot: refused, and no machine is made for it.
    let machines = || {
        std::fs::read_dir(p.root.join(".fake-world/machines"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let before = machines();
    let o = p.run(&[
        "create",
        "--image",
        "x",
        "--command",
        "true",
        "--no-internet",
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(9)
            && err.contains("the backend fake cannot start machines without internet")
            && err.trim_end().ends_with("→ ooz help backends")
            && machines() == before,
        "{:?} {err}",
        o.status.code()
    );
    println!(
        "ok   --no-internet: the node says so; a session's and a judge's machine are restored with internet: false \
         and the daemon's and the proxy's addresses; the proxy leaves web search, provider tools and URL content \
         out of its calls; a backend that cannot refuses the create (exit 9)"
    );
}

/// `[limits] sessions` caps how many sessions run at once: a fork that would pass it is refused whole (exit 10,
/// nothing started); below it, more than 16 copies start at once (the old fixed cap).
fn session_limit(p: &Project, n0: &str) {
    let ids = p.ok(&["fork", n0, "-n", "17", "--task", "true", "-d", "-q"]);
    let ids: Vec<&str> = ids.split_whitespace().collect();
    assert_eq!(ids.len(), 17, "{ids:?}");
    let mut args = vec!["wait"];
    args.extend(&ids);
    let ended = p.json(&args);
    assert!(
        ended
            .as_array()
            .is_some_and(|a| a.len() == 17 && a.iter().all(|r| r["reason"] == "exit")),
        "{ended}"
    );
    let toml = p.root.join("ooz.toml");
    let orig = std::fs::read_to_string(&toml).unwrap();
    std::fs::write(
        &toml,
        orig.replacen("[limits]\n", "[limits]\nsessions = 2\n", 1),
    )
    .unwrap();
    p.ok(&["down"]);
    p.ok(&["up", "-d"]);
    let long = p.ok(&["run", n0, "--task", "sleep 30", "-d", "-q"]);
    let sessions_before = p.json(&["ps", "-a"]).as_array().map_or(0, Vec::len);
    let o = p.run(&["fork", n0, "-n", "2", "--task", "true", "-d", "-q"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(10)
            && err.contains("[limits] sessions = 2 (1 running)")
            && err.contains("ooz help ooz.toml"),
        "{err}"
    );
    assert_eq!(
        p.json(&["ps", "-a"]).as_array().map_or(0, Vec::len),
        sessions_before,
        "a refused fork starts nothing"
    );
    let one = p.ok(&["fork", n0, "--task", "true", "-d", "-q"]);
    p.json(&["wait", one.trim()]);
    p.ok(&["stop", long.trim()]);
    p.json(&["wait", long.trim()]);
    std::fs::write(&toml, &orig).unwrap();
    p.ok(&["down"]);
    p.ok(&["up", "-d"]);
    println!(
        "ok   [limits] sessions: a fork past it is refused whole (exit 10); 17 copies at once below it"
    );
}

/// The node a finished session from `from` ended as.
fn run_node(p: &Project, from: &str, task: &str) -> String {
    let sid = p.ok(&["run", from, "--task", task, "-d", "-q"]);
    p.json(&["wait", sid.trim()])[0]["node"]
        .as_str()
        .expect("a node")
        .to_string()
}

/// ooz prune: the disks of nodes nobody needs go (not a tip, no label, not the best of its siblings by a judge); it
/// asks first, and without a terminal it needs -f.
fn prune(p: &Project, n0: &str) {
    // A label keeps a node's disk: the flows after this one start from n0 (its first label has moved on by now).
    p.ok(&["label", "prune-keep", n0]);
    std::fs::write(p.root.join("pick.toml"), "command = 'cat score.json'\n").unwrap();
    let g = run_node(p, n0, "echo g > g.txt");
    let h1 = run_node(p, &g, "echo '{\"score\": 0.9}' > score.json");
    let h2 = run_node(p, &g, "echo '{\"score\": 0.1}' > score.json");
    p.json(&["judge", "--with", "pick.toml", &h1, &h2]);
    let k1 = run_node(p, &h1, "true");
    let k2 = run_node(p, &h2, "true");
    let listed = |v: &Value| -> Vec<String> {
        v["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n["node"].as_str().map(String::from))
            .collect()
    };
    let dry = listed(&p.json(&["prune", "--dry-run"]));
    assert!(
        dry.contains(&g) && dry.contains(&h2),
        "the parent and the worse sibling go: {dry:?}"
    );
    for keep in [&h1, &k1, &k2, &n0.to_string()] {
        assert!(
            !dry.contains(keep),
            "{keep} stays (best, tips, labelled): {dry:?}"
        );
    }
    assert!(
        listed(&p.json(&["prune", "--dry-run", "--until", "7d"])).is_empty(),
        "--until 7d: all too young"
    );
    let o = p.run(&["prune"]);
    assert!(
        o.status.code() == Some(2) && String::from_utf8_lossy(&o.stderr).contains("add -f"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let done = listed(&p.json(&["prune", "-f"]));
    assert!(done.contains(&g) && done.contains(&h2), "{done:?}");
    assert_eq!(
        p.json(&["show", &h2])["record"]["rec"]["disk"]["state"],
        "removed"
    );
    assert!(
        p.json(&["show", &h1])["record"]["rec"]["disk"].is_null(),
        "the best keeps its disk"
    );
    assert!(p.ok(&["prune", "--dry-run"]).contains("nothing to prune"));
    assert!(
        p.json(&["show", n0])["record"]["rec"]["disk"].is_null(),
        "the labelled node keeps its disk"
    );
    p.ok(&["label", "-d", "prune-keep"]);
    println!(
        "ok   prune: --dry-run lists, --until, without a terminal it needs -f; tips, labels and the best stay"
    );
}

/// A judge whose client goes away (Ctrl-C) still finishes: its verdict lands and its throwaway machine is destroyed.
fn judge_detached(p: &Project, n0: &str) {
    std::fs::write(
        p.root.join("slow-judge.toml"),
        "command = 'sleep 2; echo \"{\\\"score\\\": 0.5}\"'\ntimeout = \"30s\"\n",
    )
    .unwrap();
    let machines = || {
        std::fs::read_dir(p.root.join(".fake-world/machines"))
            .map(|d| d.count())
            .unwrap_or(0)
    };
    let verdicts = || {
        std::fs::read_to_string(p.root.join(".ooz/notes.jsonl"))
            .unwrap_or_default()
            .matches("\"kind\":\"verdict\"")
            .count()
    };
    let (m0, v0) = (machines(), verdicts());
    let mut child = Command::new(OOZ)
        .arg("-C")
        .arg(&p.root)
        .args(["judge", "--with", "slow-judge.toml", n0])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("ooz judge");
    std::thread::sleep(Duration::from_millis(1000));
    let _ = child.kill();
    let _ = child.wait();
    let t0 = Instant::now();
    while (verdicts() == v0 || machines() != m0) && t0.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(
        (verdicts(), machines()),
        (v0 + 1, m0),
        "the verdict landed and the machine is gone"
    );
    println!("ok   judge cut off by its client: the verdict still lands, its machine is destroyed");
}

fn freeze_failures(p: &Project, n0: &str) {
    // Two failures, then the third attempt works: a normal end with a node.
    let r = p.json(&[
        "run",
        n0,
        "--task",
        "echo 2 > .fake-freeze-fails; echo kept > kept.txt",
    ]);
    assert!(r[0]["reason"] == "exit" && r[0]["node"].is_string(), "{r}");
    assert!(
        p.log_tail().contains("freeze failed"),
        "the retries are in the daemon log"
    );
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
    assert!(
        log.contains("no model relay"),
        "machines without a bridge run without the relay: the harness talks to the proxy directly"
    );
    // Three failures: the session stays open as `freeze failed` and its machine is kept.
    let s = p.ok(&[
        "fork",
        n0,
        "--task",
        "echo 3 > .fake-freeze-fails; echo precious > precious.txt",
        "-d",
        "-q",
    ]);
    let s = s.trim();
    let t0 = Instant::now();
    let show = loop {
        let v = p.json(&["show", s]);
        if v["status"] == "freeze failed" || t0.elapsed() > Duration::from_secs(30) {
            break v;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    assert!(
        show["status"] == "freeze failed"
            && show["freeze_error"].is_string()
            && show["stop"].is_null(),
        "{show}"
    );
    let machine = show["start"]["sandbox"].as_str().unwrap_or("");
    let kept = p
        .root
        .join(".fake-world/machines")
        .join(machine)
        .join("work/precious.txt");
    assert!(kept.is_file(), "the machine and the agent's work are kept");
    let text = p.ok(&["show", s]);
    assert!(
        text.contains(&format!("`ooz stop {s}` tries again")),
        "{text}"
    );
    // ooz wait does not wait forever for it: it says why, stops waiting and exits 8 (failed); ooz ps says why too.
    let o = p.run(&["wait", s]);
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(
        o.status.code() == Some(8)
            && out.contains("freeze failed")
            && out.contains(&format!("`ooz stop {s}` tries again"))
            && err.contains("1 of 1 session could not freeze its machine"),
        "{out} {err}"
    );
    let o = p.run(&["wait", s, "--json"]);
    let rows: Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
    assert!(
        o.status.code() == Some(8)
            && rows[0]["status"] == "freeze failed"
            && rows[0]["error"].is_string(),
        "{rows}"
    );
    let ps = p.ok(&["ps"]);
    assert!(
        ps.contains(&format!("session {s}: freeze failed: ")),
        "{ps}"
    );
    // ooz stop tries the freeze again: now it works, the session ends with its exit code and a node.
    assert!(p.ok(&["stop", s]).contains("trying the freeze again"));
    let r = p.json(&["wait", s]);
    assert!(
        r[0]["reason"] == "exit" && r[0]["exit_code"] == 0 && r[0]["node"].is_string(),
        "{r}"
    );
    let node = r[0]["node"].as_str().unwrap();
    assert!(
        p.ok(&["diff", n0, node, "--stat"])
            .contains("/work/precious.txt")
    );
    assert!(
        !kept.exists(),
        "the machine is destroyed only after the node exists"
    );
    // The next daemon start tries again too.
    let s = p.ok(&[
        "fork",
        n0,
        "--task",
        "echo 3 > .fake-freeze-fails",
        "-d",
        "-q",
    ]);
    let s = s.trim();
    let t0 = Instant::now();
    while p.json(&["show", s])["status"] != "freeze failed"
        && t0.elapsed() < Duration::from_secs(30)
    {
        std::thread::sleep(Duration::from_millis(500));
    }
    p.ok(&["down", "--force"]);
    p.ok(&["up", "-d"]);
    let r = p.json(&["wait", s]);
    assert!(r[0]["reason"] == "exit" && r[0]["node"].is_string(), "{r}");
    println!(
        "ok   freeze failures: retried; kept machine and open session after three; ooz stop and a daemon restart try again"
    );
}

/// `ooz sleep` freezes the machine's memory too, and a session from that node wakes the same process where it stopped
///. The fake world keeps "memory" by stopping the machine's processes and moving the machine.
/// `--harness NAME@VERSION`: the session gets OOZ_HARNESS_VERSION (what presets install from); a version that could
/// reach a shell as something else is refused.
fn harness_versions(p: &Project, n0: &str) {
    let r = p.json(&[
        "fork",
        n0,
        "--harness",
        "keeps@9.9.1-rc1",
        "--task",
        r#"printf '%s' "$OOZ_HARNESS_VERSION""#,
    ]);
    let node = r[0]["node"].as_str().expect("a node").to_string();
    let show = p.json(&["show", &node]);
    let out = p.ok(&[
        "cat",
        show["made_by"]["stop"]["data"]["stdout"]
            .as_str()
            .unwrap_or(""),
    ]);
    assert_eq!(out, "9.9.1-rc1");
    let o = p.run(&["fork", n0, "--harness", "keeps@1;rm", "--task", "true"]);
    assert_eq!(
        o.status.code(),
        Some(6),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    println!(
        "ok   harness versions: --harness NAME@VERSION gives OOZ_HARNESS_VERSION; a version with other characters is refused (exit 6)"
    );
}

/// `ooz run LABEL` while that agent's session runs is refused (conflict, exit 7) with the session and what to do;
/// once it has ended, the label runs again.
fn one_session_per_agent(p: &Project, n0: &str) {
    p.ok(&["label", "solo", n0]);
    let s = p.ok(&["run", "solo", "-d", "-q", "--task", "sleep 30"]);
    let s = s.trim();
    let o = p.run(&["run", "solo", "-d", "--task", "true"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(7), "{err}");
    assert!(
        err.contains(&format!("agent solo already runs as session {s}"))
            && err.contains(&format!("ooz stop {s}")),
        "{err}"
    );
    p.ok(&["stop", s]);
    p.json(&["wait", s]);
    let s2 = p.ok(&["run", "solo", "-d", "-q", "--task", "true"]);
    p.json(&["wait", s2.trim()]);
    println!(
        "ok   one running session per agent: a second ooz run of the label is refused (exit 7), and runs once the first ended"
    );
}

fn sleep_and_wake(p: &Project, n0: &str) {
    let lines = |f: &PathBuf| -> Vec<u64> {
        std::fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    };
    let wait_for = |f: &PathBuf, n: usize| {
        let t0 = Instant::now();
        while lines(f).len() < n && t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let count_log = |session: &str| -> PathBuf {
        let m = p.json(&["show", session])["start"]["sandbox"]
            .as_str()
            .unwrap_or("")
            .to_string();
        p.root
            .join(".fake-world/machines")
            .join(m)
            .join("work/count.log")
    };
    // The harness's state lives only in its memory: a counter that appends to count.log.
    let task = "i=0; while [ $i -lt 2000 ]; do i=$((i+1)); echo $i >> count.log; sleep 0.05; done";
    let s1 = p.ok(&["run", n0, "--task", task, "-d", "-q"]);
    let s1 = s1.trim();
    let f1 = count_log(s1);
    wait_for(&f1, 10);
    assert!(p.ok(&["sleep", s1]).contains("goes to sleep"));
    let r = p.json(&["wait", s1]);
    assert!(r[0]["reason"] == "sleep" && r[0]["node"].is_string(), "{r}");
    let node = r[0]["node"].as_str().unwrap().to_string();
    let shown = p.json(&["show", &node]);
    assert!(
        shown.to_string().contains(r#""holds":["disk","ram"]"#)
            && shown.to_string().contains(r#""proc":"#),
        "{shown}"
    );
    assert!(p.ok(&["show", &node]).contains("asleep: disk+memory"));
    let asleep = lines(&f1);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(lines(&f1), asleep, "asleep: the process does not run");
    let code = |args: &[&str]| p.run(args).status.code();
    assert_eq!(
        code(&["run", &node, "--task", "start over"]),
        Some(6),
        "the harness already has its task"
    );
    assert_eq!(
        code(&["fork", &node, "--harness", "keeps"]),
        Some(6),
        "its processes come back as they were"
    );
    // Waking: the same process counts on from where it stopped.
    let s2 = p.ok(&["run", &node, "-d", "-q"]);
    let s2 = s2.trim();
    assert_eq!(p.json(&["show", s2])["start"]["data"]["resume"], true);
    let f2 = count_log(s2);
    wait_for(&f2, asleep.len() + 10);
    let after = lines(&f2);
    let expected: Vec<u64> = (1..=after.len() as u64).collect();
    assert_eq!(
        after,
        expected,
        "one counter, no restart: {} lines before the sleep",
        asleep.len()
    );
    assert!(after.len() > asleep.len() + 5);
    p.ok(&["stop", s2]);
    let r = p.json(&["wait", s2]);
    assert_eq!(r[0]["reason"], "killed", "{r}");
    println!(
        "ok   sleep and wake: ooz sleep keeps the memory; ooz run wakes the same process where it stopped; no --task"
    );
}

/// A harness that keeps running (`sleep_after`) sleeps by itself when quiet; `/run/ooz/stay-awake` keeps it awake; its
/// time limit puts it to sleep instead of stopping it.
fn quiet_sleep(p: &Project, n0: &str) {
    let forever = "while true; do sleep 0.2; done";
    let s = p.ok(&[
        "fork",
        n0,
        "--harness",
        "keeps",
        "--task",
        forever,
        "-d",
        "-q",
    ]);
    let s = s.trim();
    let r = p.json(&["wait", s, "--timeout", "30s"]);
    assert!(
        r["ended"][0]["reason"] == "sleep" && r["ended"][0]["node"].is_string(),
        "quiet for 2 s: asleep by itself: {r}"
    );
    assert!(p.log_tail().contains("it goes to sleep"));
    // stay-awake keeps it awake; its time limit then puts it to sleep (memory kept), not a stop.
    let task = format!("mkdir -p ../run/ooz && touch ../run/ooz/stay-awake && {forever}");
    let s = p.ok(&[
        "fork",
        n0,
        "--harness",
        "keeps",
        "--task",
        &task,
        "--timeout",
        "6s",
        "-d",
        "-q",
    ]);
    let s = s.trim();
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        p.json(&["show", s])["status"],
        "running",
        "stay-awake keeps it awake"
    );
    let r = p.json(&["wait", s]);
    assert_eq!(
        r[0]["reason"], "sleep",
        "its time limit put it to sleep: {r}"
    );
    // A model call in flight keeps it awake: the 4 s call outlasts the 2 s quiet time; it sleeps only after the call.
    let task = format!("sh call.sh > slow.txt; {forever}");
    let s = p.ok(&[
        "fork",
        n0,
        "--harness",
        "keeps",
        "--model",
        "up/slow-model",
        "--no-budget",
        "--task",
        &task,
        "-d",
        "-q",
    ]);
    let r = p.json(&["wait", s.trim(), "--timeout", "40s"]);
    let e = &r["ended"][0];
    assert!(
        e["reason"] == "sleep" && e["calls"] == 1 && e["seconds"].as_u64().is_some_and(|t| t >= 6),
        "asleep only after its call: {r}"
    );
    println!(
        "ok   quiet sleep: asleep by itself after 2 s quiet; not during a model call; stay-awake keeps it awake; its time limit makes it sleep"
    );
}

/// The alarm: a sleeping agent wakes 90 s before its earliest job (a Hermes job in jobs.json here) or
/// at the time it asked for (`POST /v1/bridge/sleep`, what `ooz-bridge sleep --until` sends); a daemon restart keeps a
/// pending alarm; `ooz run` before the alarm wakes it and drops the alarm.
fn alarm(p: &Project, n0: &str) {
    let forever = "while true; do sleep 0.2; done";
    let machine_file = |session: &str, path: &str| -> PathBuf {
        let m = p.json(&["show", session])["start"]["sandbox"]
            .as_str()
            .unwrap_or("")
            .to_string();
        p.root.join(".fake-world/machines").join(m).join(path)
    };
    let woken_from = |node: &str| -> Value {
        let t0 = Instant::now();
        loop {
            let v = p.json(&["show", node]);
            if let Some(s) = v["sessions_from"].as_array().and_then(|a| a.first()) {
                return s.clone();
            }
            assert!(
                t0.elapsed() < Duration::from_secs(30),
                "node {node} did not wake: {v}"
            );
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let stop = |session: &str| {
        p.ok(&["stop", session]);
        p.json(&["wait", session]);
    };

    // A node whose harness has scheduled jobs (`wake_at`: the built-in hermes's script).
    let r = p.json(&["fork", n0, "--harness", "timers", "--task", "true"]);
    let n0 = r[0]["node"].as_str().expect("a node").to_string();
    let n0 = n0.as_str();

    // A Hermes job 95 s from now: the alarm rings 90 s before it.
    let due = chrono::Utc::now() + chrono::Duration::seconds(95);
    let jobs = format!(
        r#"{{"jobs": [{{"name": "report", "state": "scheduled", "next_run_at": "{}"}}]}}"#,
        due.to_rfc3339()
    );
    let task = format!(
        "mkdir -p ../root/.hermes/cron && printf '%s' '{jobs}' > ../root/.hermes/cron/jobs.json && {forever}"
    );
    let s = p.ok(&["run", n0, "--task", &task, "-d", "-q"]);
    let s = s.trim();
    let f = machine_file(s, "root/.hermes/cron/jobs.json");
    let t0 = Instant::now();
    while !f.is_file() && t0.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
    }
    p.ok(&["sleep", s]);
    let r = p.json(&["wait", s]);
    let node = r[0]["node"].as_str().expect("a node").to_string();
    assert!(
        r[0]["wakes"].is_string(),
        "the wait result says when it wakes: {r}"
    );
    let woke = woken_from(&node);
    let trigger = &woke["data"]["trigger"];
    assert!(
        trigger["kind"] == "alarm"
            && trigger["why"]
                .as_str()
                .is_some_and(|w| w.contains("Hermes job \"report\"")),
        "{woke}"
    );
    stop(woke["id"].as_str().unwrap());

    // The time the agent asked for.
    let ask = |until: &str| {
        format!(
            r#"curl -s -X POST "$OOZ_URL/v1/bridge/sleep" -H "Authorization: Bearer $OOZ_SESSION_TOKEN" -d '{{"until": "{until}"}}' > asked.json; {forever}"#
        )
    };
    let s = p.ok(&["run", n0, "--task", &ask("4s"), "-d", "-q"]);
    let r = p.json(&["wait", s.trim()]);
    assert_eq!(r[0]["reason"], "sleep", "{r}");
    let node = r[0]["node"].as_str().expect("a node").to_string();
    let woke = woken_from(&node);
    assert_eq!(
        woke["data"]["trigger"]["why"], "the time it asked for",
        "{woke}"
    );
    stop(woke["id"].as_str().unwrap());

    // An hour away: ls shows it, a restart keeps it, `ooz run` wakes the agent first and drops it.
    let s = p.ok(&["run", n0, "--task", &ask("1h"), "-d", "-q"]);
    let r = p.json(&["wait", s.trim()]);
    let node = r[0]["node"].as_str().expect("a node").to_string();
    assert!(
        p.ok(&["show", &node]).contains("wakes in 59m"),
        "{}",
        p.ok(&["show", &node])
    );
    p.ok(&["down"]);
    p.ok(&["up", "-d"]);
    assert!(
        p.ok(&["ls"]).contains("wakes in 59m"),
        "kept across a restart: {}",
        p.ok(&["ls"])
    );
    let s = p.ok(&["run", &node, "-d", "-q"]);
    let s = s.trim();
    assert_eq!(
        p.json(&["show", s])["start"]["data"]["trigger"]["kind"],
        "user"
    );
    assert!(!p.ok(&["show", &node]).contains("wakes in"));
    assert!(p.log_tail().contains("woken before its alarm"));
    stop(s);
    println!(
        "ok   alarm: woke 90 s before a Hermes job; at the time it asked for; kept across a restart; ooz run drops it"
    );
}

/// The doorbell: a message to an agent whose harness has a channel (`deliver`) reaches the running
/// harness and its answer comes back as a reply; a sleeping agent wakes for its messages after the merge window, once
/// for all of them, also after a daemon restart; a failed delivery answers with the error; an agent without a channel
/// answers nothing.
fn doorbell(p: &Project) {
    // The machine needs the bridge (`ooz-bridge deliver`): the native one, the fake world runs on this computer.
    let file = format!("{}:/opt/ooz/bin/ooz-bridge", native_bridge().display());
    p.json(&[
        "create",
        "--image",
        "fake-image",
        "--harness",
        "answers",
        "--file",
        &file,
        "--label",
        "answerer",
    ]);
    let forever = "while true; do sleep 0.2; done";
    let task = format!("mkdir -p ../run/ooz && touch ../run/ooz/stay-awake && {forever}");
    let s = p.ok(&["run", "answerer", "--task", &task, "-d", "-q"]);
    let s = s.trim().to_string();
    // Awake: delivered at once; the answer is the harness's stdout.
    let o = p.run(&[
        "post",
        "@answerer",
        "hello",
        "--wait",
        "--wait-timeout",
        "30s",
    ]);
    let answer = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        o.status.success()
            && answer.starts_with("got: hello from user:")
            && answer.contains(" in 01"),
        "{answer} {}",
        String::from_utf8_lossy(&o.stderr)
    );
    // A failed delivery: the error comes back instead, exit code 8.
    let o = p.run(&[
        "post",
        "@answerer",
        "please FAIL",
        "--wait",
        "--wait-timeout",
        "30s",
    ]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(
        o.status.code() == Some(8)
            && err.contains("not delivered: the deliver command exited 3: boom"),
        "{err}"
    );
    // No channel: --wait says nothing will answer.
    let o = p.run(&["post", "@base", "hi", "--wait"]);
    assert_eq!(
        o.status.code(),
        Some(6),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );

    // Asleep: two messages in one thread; it wakes once for both, 30 s after the first (the merge window).
    let m = p.json(&["show", &s])["start"]["sandbox"]
        .as_str()
        .unwrap_or("")
        .to_string();
    std::fs::remove_file(
        p.root
            .join(".fake-world/machines")
            .join(&m)
            .join("run/ooz/stay-awake"),
    )
    .unwrap();
    let r = p.json(&["wait", &s]);
    assert_eq!(r[0]["reason"], "sleep", "{r}");
    let node = r[0]["node"].as_str().unwrap().to_string();
    let posted = p.json(&["post", "@answerer", "one"]);
    assert_eq!(posted["delivery"], "channel", "{posted}");
    let (one, me) = (
        posted["id"].as_str().unwrap().to_string(),
        posted["by"].as_str().unwrap().to_string(),
    );
    std::thread::sleep(Duration::from_secs(2));
    let o = p.run(&[
        "post",
        "@answerer",
        "two",
        "--re",
        &one,
        "--wait",
        "--wait-timeout",
        "60s",
    ]);
    let two_answer = String::from_utf8_lossy(&o.stdout).trim().to_string();
    assert_eq!(
        two_answer,
        format!("got: two from {me} in {one}"),
        "same thread"
    );
    let answer_to = |id: &str| -> Value {
        let t0 = Instant::now();
        loop {
            let recs = p.json(&["log", "--kind", "note"]);
            if let Some(a) = recs
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["rec"]["data"]["re"] == id && r["rec"]["data"]["via"] == "channel")
            {
                return a["rec"].clone();
            }
            assert!(t0.elapsed() < Duration::from_secs(40), "no answer to {id}");
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    assert_eq!(
        answer_to(&one)["data"]["text"],
        format!("got: one from {me} in {one}")
    );
    let woke = p.json(&["show", &node])["sessions_from"].clone();
    assert_eq!(woke.as_array().map(Vec::len), Some(1), "one wake: {woke}");
    assert_eq!(woke[0]["data"]["trigger"]["kind"], "msg");
    assert_eq!(
        woke[0]["data"]["trigger"]["notes"],
        json!([one, two_id(p, &one)]),
        "both messages, one wake"
    );
    let waited = ooz_types::id_millis(woke[0]["id"].as_str().unwrap()).unwrap()
        - ooz_types::id_millis(&one).unwrap();
    assert!(
        (29_000..40_000).contains(&waited),
        "woke {waited} ms after the first message"
    );
    let s2 = woke[0]["id"].as_str().unwrap().to_string();
    let r = p.json(&["wait", &s2]);
    assert_eq!(
        r[0]["reason"], "sleep",
        "quiet again after the answers: {r}"
    );
    // A message left waiting when the daemon stops: the next start delivers it, waking the agent at once.
    let node = r[0]["node"].as_str().unwrap().to_string();
    let three = p.json(&["post", "@answerer", "three"])["id"]
        .as_str()
        .unwrap()
        .to_string();
    p.ok(&["down"]);
    p.ok(&["up", "-d"]);
    assert_eq!(
        answer_to(&three)["data"]["text"],
        format!("got: three from {me} in {three}")
    );
    let woke = p.json(&["show", &node])["sessions_from"].clone();
    let s3 = woke[0]["id"].as_str().unwrap().to_string();
    p.ok(&["stop", &s3]);
    p.json(&["wait", &s3]);
    println!(
        "ok   doorbell: awake: answered at once; a failure comes back as the error (exit 8); asleep: one wake for two \
         messages of one thread 30 s after the first; a restart delivers what waited; no channel: --wait refuses"
    );
}

/// The machine tells the daemon when the harness ends: the harness's command ends with `ooz-bridge exited CODE` where
/// the machine has a bridge that knows it, and the daemon then asks the plugin about the process every 30 s instead of
/// every 1.5 s. A report ends the session at once, with the exit code the plugin answers; a report that never comes is
/// made up for by the next question; a report while the harness still runs ends nothing; a machine without a bridge
/// runs the command as it is and is asked every 1.5 s.
fn exit_reports(p: &Project, n0: &str) {
    // A machine with the bridge: the native one, the fake world runs on this computer.
    let file = format!("{}:/opt/ooz/bin/ooz-bridge", native_bridge().display());
    p.json(&[
        "create",
        "--image",
        "fake-image",
        "--command",
        "sh -c \"$OOZ_TASK\"",
        "--file",
        &file,
        "--label",
        "reporter",
    ]);
    let start = |from: &str, task: &str| -> String {
        p.ok(&["fork", from, "--task", task, "-d", "-q"])
            .trim()
            .to_string()
    };
    let reported = start("reporter", "echo out; echo err >&2; sleep 9; exit 7");
    // Its bridge is gone when the harness ends, so nothing is reported.
    let lost = start("reporter", "rm ../opt/ooz/bin/ooz-bridge; sleep 3; exit 5");
    // The agent sends a report of its own while its harness runs.
    let early = start(
        "reporter",
        "../opt/ooz/bin/ooz-bridge exited 0; sleep 9; exit 4",
    );
    let plain = start(n0, "sleep 9; exit 7");
    let res = p.json(&["wait", &reported, &lost, &early, &plain]);
    let row = |s: &str| -> Value {
        res.as_array()
            .into_iter()
            .flatten()
            .find(|r| r["session"] == s)
            .cloned()
            .unwrap_or_else(|| panic!("no result for {s}: {res}"))
    };
    let asked = |s: &str| -> usize {
        let m = p.json(&["show", s])["start"]["sandbox"]
            .as_str()
            .unwrap_or("?")
            .to_string();
        std::fs::read_to_string(p.root.join(".fake-world/proc-status.log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == m)
            .count()
    };
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
    let said =
        |s: &str, what: &str| log.contains(&format!("session {}: {what}", &s[s.len() - 6..]));
    let facts = |s: &str| {
        let r = row(s);
        (
            r["reason"].as_str().unwrap_or("").to_string(),
            r["exit_code"].as_i64().unwrap_or(-1),
            r["seconds"].as_u64().unwrap_or(0),
            asked(s),
        )
    };

    // Reported: over when the harness is (9 s), long before the next question (30 s); asked at the first tick and
    // once for the exit code (again only when that question came before the process was gone).
    let (reason, code, seconds, n) = facts(&reported);
    assert_eq!((reason.as_str(), code), ("exit", 7), "{}", row(&reported));
    assert!(
        (9..20).contains(&seconds),
        "reported: ended after {seconds} s"
    );
    assert!((2..=4).contains(&n), "reported: asked {n} times");
    assert!(
        said(&reported, "the machine reports the harness's end")
            && said(
                &reported,
                "its machine reports that the harness ended (exit 7)"
            ),
        "{}",
        p.log_tail()
    );
    // The report leaves the harness's output as it is: nothing added to its stdout or stderr.
    let stop = p.json(&["show", row(&reported)["node"].as_str().unwrap_or("")])["made_by"]["stop"]
        ["data"]
        .clone();
    let blob = |k: &str| p.ok(&["cat", stop[k].as_str().unwrap_or("")]);
    assert_eq!(
        (blob("stdout"), blob("stderr")),
        ("out\n".to_string(), "err\n".to_string())
    );

    // No report: the next question finds the end, 30 s after the first one.
    let (reason, code, seconds, n) = facts(&lost);
    assert_eq!((reason.as_str(), code), ("exit", 5), "{}", row(&lost));
    assert!((20..60).contains(&seconds), "lost: ended after {seconds} s");
    assert!((2..=3).contains(&n), "lost: asked {n} times");
    assert!(
        said(
            &lost,
            "the harness's end was found by asking the machine; no report of it came"
        ),
        "{}",
        p.log_tail()
    );

    // A report while the harness runs: the plugin says it still runs, so the report is dropped after a few questions
    // and the session ends when the harness does, with the harness's exit code.
    let (reason, code, seconds, _) = facts(&early);
    assert_eq!((reason.as_str(), code), ("exit", 4), "{}", row(&early));
    assert!(
        (9..20).contains(&seconds),
        "early report: ended after {seconds} s"
    );
    assert!(
        said(
            &early,
            "a report said the harness ended (exit 0), but its process still runs after 6 checks; the report is \
             dropped"
        ),
        "{}",
        p.log_tail()
    );

    // No bridge: the command as it is, asked at every tick.
    let (reason, code, seconds, n) = facts(&plain);
    assert_eq!((reason.as_str(), code), ("exit", 7), "{}", row(&plain));
    assert!(
        (9..20).contains(&seconds),
        "no bridge: ended after {seconds} s"
    );
    assert!(n >= 5, "no bridge: asked {n} times");
    assert!(
        said(
            &plain,
            "no ooz-bridge in this machine that reports the harness's end"
        ),
        "{}",
        p.log_tail()
    );
    println!(
        "ok   exit reports: a report ends the session at once (asked {} times in 9 s, without a bridge {} times); \
         a lost report is made up for by the next question ({seconds_lost} s); a report while the harness runs ends \
         nothing",
        asked(&reported),
        asked(&plain),
        seconds_lost = row(&lost)["seconds"]
    );
}

/// POST a body to a URL with curl: (HTTP status, response body).
fn curl(url: &str, body: &str, json_type: bool) -> (u16, Value) {
    let mut c = Command::new("curl");
    c.args([
        "-s",
        "-w",
        "\n%{http_code}",
        "-X",
        "POST",
        "--data-binary",
        "@-",
        url,
    ]);
    if json_type {
        c.args(["-H", "Content-Type: application/json"]);
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("curl");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let out = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).to_string();
    let (resp, code) = out.trim_end().rsplit_once('\n').unwrap_or(("", out.trim()));
    (
        code.trim().parse().unwrap_or(0),
        serde_json::from_str(resp).unwrap_or(Value::Null),
    )
}

/// Webhooks: a URL rings an agent like `ooz post`; a person makes one with `ooz webhook create`, the
/// agent its own with `ooz-bridge webhook create`; limits, removal, expiry and a restart.
fn webhooks(p: &Project) {
    let answer_to = |id: &str| -> Value {
        let t0 = Instant::now();
        loop {
            let recs = p.json(&["log", "--kind", "note"]);
            if let Some(a) = recs
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["rec"]["data"]["re"] == id && r["rec"]["data"]["via"] == "channel")
            {
                return a["rec"].clone();
            }
            assert!(t0.elapsed() < Duration::from_secs(30), "no answer to {id}");
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let made = p.json(&[
        "webhook",
        "create",
        "@answerer",
        "mailbox",
        "--why",
        "mail hook",
    ]);
    let url = made["url"].as_str().expect("a url").to_string();
    assert!(
        url.contains("/v1/hooks/ooz_w_") && made["public"] == false,
        "{made}"
    );
    // The agent, awake, makes its own from inside its machine.
    let task = "mkdir -p ../run/ooz && touch ../run/ooz/stay-awake && \
                ../opt/ooz/bin/ooz-bridge webhook create inside --json > ../hook.json; \
                while true; do sleep 0.2; done";
    let s = p.ok(&["run", "answerer", "--task", task, "-d", "-q"]);
    let s = s.trim().to_string();
    let m = p.json(&["show", &s])["start"]["sandbox"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let hook = p
        .root
        .join(".fake-world/machines")
        .join(&m)
        .join("hook.json");
    let t0 = Instant::now();
    while std::fs::metadata(&hook).map(|m| m.len()).unwrap_or(0) == 0
        && t0.elapsed() < Duration::from_secs(10)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let inside: Value =
        serde_json::from_str(&std::fs::read_to_string(&hook).unwrap()).expect("hook.json");
    let url2 = inside["url"].as_str().expect("its url").to_string();
    // A plain-text body and a JSON one: messages to the agent, answered through its channel.
    let (code, r) = curl(&url, "new mail from acme", false);
    assert!(code == 202 && r["delivery"] == "channel", "{code} {r}");
    let id = r["id"].as_str().unwrap();
    assert_eq!(
        answer_to(id)["data"]["text"],
        format!("got: new mail from acme from webhook:mailbox in {id}")
    );
    let (code, r) = curl(&url2, r#"{"text": "from inside"}"#, true);
    assert_eq!(code, 202, "{r}");
    let id = r["id"].as_str().unwrap();
    assert_eq!(
        answer_to(id)["data"]["text"],
        format!("got: from inside from webhook:inside in {id}")
    );
    let ls = p.json(&["webhook", "ls"]);
    assert!(
        ls.as_array().is_some_and(|a| a.len() == 2
            && a[1]["by"]
                .as_str()
                .is_some_and(|b| b.starts_with("session:"))),
        "{ls}"
    );
    assert_eq!(
        p.run(&["webhook", "create", "answerer", "mailbox"])
            .status
            .code(),
        Some(7),
        "a name is taken"
    );
    // Limits: 10 calls a minute (to an agent without a channel: nothing to deliver), 16 KB.
    let flood = p.json(&["webhook", "create", "@base", "flood"])["url"]
        .as_str()
        .unwrap()
        .to_string();
    let codes: Vec<u16> = (0..11)
        .map(|i| curl(&flood, &format!("m{i}"), false).0)
        .collect();
    assert_eq!(codes, [vec![202; 10], vec![429]].concat());
    let brief = p.json(&["webhook", "create", "@base", "brief", "--expires", "1s"])["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(curl(&brief, &"x".repeat(17 * 1024), false).0, 413);
    // Without a key a body is small: refused before it is read (the daemon may face the internet).
    let base = brief.split("/v1/hooks/").next().unwrap_or("").to_string();
    assert_eq!(
        curl(&format!("{base}/v1/notes"), &"x".repeat(100 * 1024), false).0,
        413
    );
    assert_eq!(
        curl(
            &format!("{base}/v1/hooks/nosuch"),
            &"x".repeat(17 * 1024),
            false
        )
        .0,
        413,
        "the size before the token"
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(curl(&brief, "late", false).0, 404, "expired");
    p.ok(&["webhook", "rm", "mailbox", "flood"]);
    assert_eq!(curl(&url, "gone?", false).0, 404, "removed");
    // A restart keeps the rest.
    p.ok(&["stop", &s]);
    p.json(&["wait", &s]);
    p.ok(&["down"]);
    p.ok(&["up", "-d"]);
    assert_eq!(curl(&url2, "after a restart", false).0, 202);
    let left: Vec<String> = p
        .json(&["webhook", "ls"])
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| h["name"].as_str().map(String::from))
        .collect();
    assert_eq!(left, ["inside"]);
    println!(
        "ok   webhooks: a URL rings the agent (text or JSON) and it answers; the agent makes its own from inside; \
         10 a minute, 16 KB, a taken name, expiry, removal, a restart"
    );
}

/// Forks of a live agent: the agent copies itself from inside (`ooz-bridge fork -n 2 --label self`)
/// and goes on; `ooz fork <sleeping agent> -n 2 --label hx` makes two agents of the same process. Each copy has its
/// own label and answers its own messages. (The fake world cannot clone a process: copies after the first start the
/// harness's command again; E2B copies the process itself.)
fn forks(p: &Project) {
    let ask = |to: &str, text: &str| -> String {
        let o = p.run(&["post", to, text, "--wait", "--wait-timeout", "30s"]);
        assert!(
            o.status.success(),
            "{to}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let machine_dir = |session: &str| -> PathBuf {
        let m = p.json(&["show", session])["start"]["sandbox"]
            .as_str()
            .unwrap_or("")
            .to_string();
        p.root.join(".fake-world/machines").join(m)
    };
    // From inside: the running agent copies itself and goes on.
    let task = "mkdir -p ../run/ooz && touch ../run/ooz/stay-awake; \
                if [ ! -f ../forked ]; then touch ../forked; \
                ../opt/ooz/bin/ooz-bridge fork -n 2 --label self > ../fork.txt 2> ../fork.err; fi; \
                while true; do sleep 0.2; done";
    let s = p.ok(&["run", "answerer", "--task", task, "-d", "-q"]);
    let s = s.trim().to_string();
    let out = machine_dir(&s).join("fork.txt");
    let t0 = Instant::now();
    while std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) == 0
        && t0.elapsed() < Duration::from_secs(20)
    {
        std::thread::sleep(Duration::from_millis(200));
    }
    let said = std::fs::read_to_string(&out).unwrap_or_default();
    assert!(
        said.starts_with("the original; copies: @self-1 (session ")
            && said.contains("@self-2 (session "),
        "{said} {}",
        std::fs::read_to_string(machine_dir(&s).join("fork.err")).unwrap_or_default()
    );
    let copy = p.json(&["show", "self-1"]);
    assert_eq!(copy["record"]["rec"]["data"]["live_fork"], true, "{copy}");
    // The snapshot holds the original's session file; the original moved to a new token, so the one in the snapshot
    // (which `cat`, `judge` and `diff` of the node could read) opens nothing.
    let session_file = |d: PathBuf| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(d.join("run/ooz/session.json")).unwrap_or_default(),
        )
        .unwrap_or(Value::Null)
    };
    let snap = copy["record"]["rec"]["world"]["snapshot"]
        .as_str()
        .unwrap_or("");
    let held = session_file(p.root.join(".fake-world/snapshots").join(snap));
    let now = session_file(machine_dir(&s));
    let (old, new) = (
        held["session_token"].as_str().unwrap_or(""),
        now["session_token"].as_str().unwrap_or(""),
    );
    assert!(
        !old.is_empty() && !new.is_empty() && old != new,
        "{held} {now}"
    );
    assert_eq!(now["session_id"], s.as_str());
    let whoami = |tok: &str| -> String {
        let o = Command::new("curl")
            .args(["-s", "-o", "/dev/null", "-w", "%{http_code}", "-H"])
            .arg(format!("Authorization: Bearer {tok}"))
            .arg(format!(
                "{}/v1/bridge/whoami",
                now["daemon_url"].as_str().unwrap_or("")
            ))
            .output()
            .expect("curl");
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    assert_eq!(whoami(old), "401", "the token in the snapshot is revoked");
    assert_eq!(whoami(new), "200");
    let starts = copy["sessions_from"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0]["data"]["trigger"]["kind"], "fork");
    assert!(ask("@self-1", "a").starts_with("got: a from "));
    assert!(ask("@self-2", "b").starts_with("got: b from "));
    assert!(
        ask("@answerer", "c").starts_with("got: c from "),
        "the original goes on"
    );
    for st in &starts {
        let id = st["id"].as_str().unwrap();
        p.ok(&["stop", id]);
        p.json(&["wait", id]);
    }
    // From outside: two agents from the sleeping one.
    p.ok(&["sleep", &s]);
    p.json(&["wait", &s]);
    let ids = p.ok(&["fork", "answerer", "-n", "2", "--label", "hx", "-d", "-q"]);
    let ids: Vec<String> = ids.split_whitespace().map(String::from).collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(
        p.json(&["show", &ids[1]])["start"]["data"]["advance"],
        "hx-2"
    );
    assert!(ask("@hx-1", "d").starts_with("got: d from "));
    assert!(ask("@hx-2", "e").starts_with("got: e from "));
    assert_eq!(
        p.run(&["fork", "answerer", "--label", "hx-1"])
            .status
            .code(),
        Some(7),
        "a label is taken"
    );
    for id in &ids {
        p.ok(&["stop", id]);
        p.json(&["wait", id]);
    }
    println!(
        "ok   forks: the agent copied itself from inside (2 copies, each answers its own messages, the original goes \
         on with a new token, the one in the snapshot is revoked); ooz fork of the sleeping agent with --label: hx-1, hx-2 answer; a taken label is refused"
    );
}

/// Graph reads for agents: from inside its machine an agent reads its siblings (`children`), the
/// best results (`leaves`), the path to a node (`lineage`), a verdict and a file from another node's disk (`cat`).
fn graph_reads(p: &Project) {
    let file = format!("{}:/opt/ooz/bin/ooz-bridge", native_bridge().display());
    let r0 = p.json(&[
        "create",
        "--image",
        "fake-image",
        "--command",
        "sh -c \"$OOZ_TASK\"",
        "--file",
        "call.sh:/work/call.sh",
        "--file",
        &file,
        "--label",
        "reader",
    ])["id"]
        .as_str()
        .unwrap()
        .to_string();
    // Two attempts from the same node, one model call each, judged 0.4 and 0.9.
    let attempt = |word: &str, score: &str| -> String {
        let task = format!(
            "echo {word} > idea.txt; echo {score} > score.txt; sh call.sh > /dev/null; exit 0"
        );
        let r = p.json(&[
            "fork",
            &r0,
            "--task",
            &task,
            "--why",
            &format!("try {word}"),
        ]);
        r[0]["node"].as_str().expect("a node").to_string()
    };
    let (a, b) = (attempt("alpha", "0.4"), attempt("beta", "0.9"));
    p.json(&["judge", "--with", "byfile", &a, &b, "--json"]);
    // An agent started from the same node reads all of it from inside.
    let task = format!(
        "B=../opt/ooz/bin/ooz-bridge; $B children > ../children.txt; $B leaves --limit 100 > ../leaves.txt; \
         $B lineage {a} > ../lineage.txt; $B verdict {b} > ../verdict.txt; $B cat {a}:idea.txt > ../cat.txt; \
         $B cat {a}:missing.txt 2> ../cat-missing.txt; $B cat {a}:/run/ooz/session.json 2> ../cat-ooz.txt; \
         curl -s -o /dev/null -w '%{{http_code}}' -H \"Authorization: Bearer $OOZ_SESSION_TOKEN\" \
         -H 'Content-Type: application/json' -d '{{\"to\":\"@x\",\"text\":\"t\",\"via\":\"channel\"}}' \
         $OOZ_URL/v1/bridge/post > ../via.txt; \
         touch ../done; while true; do sleep 0.2; done"
    );
    let s = p.ok(&["run", &r0, "--task", &task, "-d", "-q"]);
    let s = s.trim().to_string();
    let m = p.json(&["show", &s])["start"]["sandbox"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let dir = p.root.join(".fake-world/machines").join(m);
    let t0 = Instant::now();
    while !dir.join("done").exists() && t0.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(200));
    }
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let children = read("children.txt");
    assert!(
        children.contains(&a)
            && children.contains(&b)
            && children.contains("why: try alpha")
            && children.contains("score 0.9 (byfile)")
            && children.contains("said: hi from fake")
            && children.contains(&format!("{s} running")),
        "{children}"
    );
    let leaves = read("leaves.txt");
    let (ia, ib) = (leaves.find(&a), leaves.find(&b));
    assert!(
        ib.is_some() && ia.is_some() && ib < ia,
        "the best score first: {leaves}"
    );
    let lineage = read("lineage.txt");
    assert!(
        lineage
            .lines()
            .next()
            .is_some_and(|l| l.starts_with(&format!("{r0} create")))
            && lineage.contains(&format!("{a} play"))
            && lineage.contains("why: try alpha"),
        "{lineage}"
    );
    let verdict = read("verdict.txt");
    assert!(
        verdict.starts_with("byfile: score 0.9") && verdict.contains("vs_random 1.0"),
        "{verdict}"
    );
    assert_eq!(read("cat.txt"), "alpha\n");
    assert!(
        read("cat-missing.txt").contains("no file /work/missing.txt"),
        "{}",
        read("cat-missing.txt")
    );
    assert!(
        read("cat-ooz.txt").contains("cat does not read /run/ooz"),
        "ooz's own session file: {}",
        read("cat-ooz.txt")
    );
    assert_eq!(
        read("via.txt"),
        "400",
        "an agent cannot post a channel answer"
    );
    p.ok(&["stop", &s]);
    p.json(&["wait", &s]);
    println!(
        "ok   graph reads: from inside, children (scores, why, last words, a running session), leaves best first, \
         lineage, verdict, cat of a sibling's file"
    );
}

/// The message posted as a reply to `one` (by `ooz post --re`).
fn two_id(p: &Project, one: &str) -> String {
    p.json(&["log", "--kind", "note"])
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["rec"]["data"]["re"] == one && r["rec"]["data"]["via"] == "cli")
        .and_then(|r| r["rec"]["id"].as_str().map(String::from))
        .expect("the second message")
}

/// Many sessions recording calls while ps, show and log poll (the 2026-11-20 deadlock froze exactly this).
fn concurrency(p: &Project, n0: &str) {
    let ids = p.ok(&[
        "fork",
        n0,
        "-n",
        "8",
        "--budget",
        "5",
        "--task",
        "sh call.sh; sleep 0.3; sh call.sh stream; sleep 0.3; sh call.sh",
        "-d",
        "-q",
    ]);
    let ids: Vec<String> = ids.split_whitespace().map(String::from).collect();
    assert_eq!(ids.len(), 8);
    let done = Arc::new(Mutex::new(false));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut pollers = Vec::new();
    for i in 0..3 {
        let (p, ids, done, errors) = (p.clone(), ids.clone(), done.clone(), errors.clone());
        pollers.push(std::thread::spawn(move || {
            let mut n = 0;
            while !*done.lock().unwrap() {
                let args: Vec<&str> = match i {
                    0 => vec!["ps", "--json"],
                    1 => vec!["show", &ids[n % ids.len()], "--json"],
                    _ => vec!["log", "-n", "5", "--json"],
                };
                let o = p.run(&args);
                if !o.status.success() {
                    errors
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&o.stderr).into());
                }
                n += 1;
            }
            n
        }));
    }
    let mut args = vec!["wait", "--json"];
    args.extend(ids.iter().map(String::as_str));
    let res = p.json(&args);
    *done.lock().unwrap() = true;
    let polls: usize = pollers.into_iter().map(|t| t.join().unwrap()).sum();
    let errors = errors.lock().unwrap();
    assert!(errors.is_empty(), "polls failed: {errors:?}");
    for r in res.as_array().expect("results") {
        assert_eq!(
            (r["reason"].as_str(), r["calls"].as_u64()),
            (Some("exit"), Some(3)),
            "{r}"
        );
    }
    println!("ok   concurrency: 8 sessions × 3 calls while {polls} ps/show/log polls ran");
}

/// A provider that rejects a message field by name (Groq and reasoning_content): the proxy drops it, sends the
/// call again once, and leaves it out of every later request to that upstream.
fn rejected_field(p: &Project, up: &Upstream, n0: &str) {
    let s = p
        .ok(&[
            "fork",
            n0,
            "--model",
            "strict/strict-model",
            "--task",
            "sh call.sh plain reasoning && sh call.sh plain reasoning",
            "-d",
            "-q",
        ])
        .trim()
        .to_string();
    let r = p.json(&["wait", &s]);
    assert_eq!(
        (r[0]["reason"].as_str(), r[0]["calls"].as_u64()),
        (Some("exit"), Some(2)),
        "{r}"
    );
    let reqs = up.requests.lock().unwrap().clone();
    let strict: Vec<&Value> = reqs
        .iter()
        .filter(|q| q["body"]["model"] == "strict-model")
        .collect();
    let with = strict
        .iter()
        .filter(|q| q["body"].to_string().contains("reasoning_content"))
        .count();
    assert_eq!(
        (strict.len(), with),
        (3, 1),
        "rejected once, retried, then left out: {strict:?}"
    );
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/proxy.log")).unwrap_or_default();
    assert_eq!(
        log.matches("rejects the message field(s) reasoning_content")
            .count(),
        1,
        "logged once"
    );
    println!(
        "ok   a field the provider rejects by name: dropped, the call retried once, left out afterwards"
    );
}

/// A provider without a cost field: [prices] fill it in and the budget holds; a model without a price gets a warning;
/// a price added to ooz.toml and a key added to .env work without restarting `ooz up`.
/// A provider whose error names a field it lacks rather than rejects (DeepSeek in thinking mode: "Missing
/// `reasoning_content` field"): the proxy tries the call once without it, and since that fails too, later calls still
/// carry the field.
fn needed_field(p: &Project, up: &Upstream, n0: &str) {
    let s = p
        .ok(&[
            "fork",
            n0,
            "--model",
            "needy/needy-model",
            "--task",
            "sh call.sh plain reasoning; sh call.sh plain reasoning",
            "-d",
            "-q",
        ])
        .trim()
        .to_string();
    let r = p.json(&["wait", &s]);
    assert_eq!(r[0]["reason"].as_str(), Some("exit"), "{r}");
    let reqs = up.requests.lock().unwrap().clone();
    let needy: Vec<&Value> = reqs
        .iter()
        .filter(|q| q["body"]["model"] == "needy-model")
        .collect();
    let with = needy
        .iter()
        .filter(|q| q["body"].to_string().contains("reasoning_content"))
        .count();
    assert_eq!(
        (needy.len(), with),
        (4, 2),
        "each call sent as it came, then once without the field: {needy:?}"
    );
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/proxy.log")).unwrap_or_default();
    assert!(
        !log.contains(&format!("localhost:{}/v1 rejects", up.port)),
        "nothing learned"
    );
    println!(
        "ok   a field the provider says is missing: tried once without it, not dropped from later calls"
    );
}

fn prices_and_reload(p: &Project, up: &Upstream, n0: &str) {
    let fork_with = |model: &str, task: &str, extra: &[&str]| {
        let mut args = vec!["fork", n0, "--model", model, "--task", task, "-d", "-q"];
        args.extend(extra);
        let o = p.run(&args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let id = String::from_utf8_lossy(&o.stdout).trim().to_string();
        (id, String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let fork = |model: &str, task: &str| fork_with(model, task, &[]);
    // 5 tokens in at $20000/M and 2 out at $40000/M: $0.18 a call, so the $0.50 budget stops the third.
    let (priced, warn1) = fork(
        "up/nocost",
        "for i in 1 2 3 4 5 6; do sh call.sh; sleep 0.2; done; sleep 30",
    );
    assert!(!warn1.contains("no budget"), "{warn1}");
    // No cost in the answers and no price: refused, saying how to go on.
    let o = p.run(&[
        "fork",
        n0,
        "--model",
        "far/nocost-unpriced",
        "--task",
        "sh call.sh",
        "-d",
        "-q",
    ]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success()
            && err.contains("no budget")
            && err.contains("[prices]")
            && err.contains("\"far/nocost-unpriced\"")
            && err.contains("--no-budget")
            && err.contains("→ ooz help providers"),
        "{err}"
    );
    let (unpriced, _) = fork_with("far/nocost-unpriced", "sh call.sh", &["--no-budget"]);
    // Added while `ooz up` runs: a price, and the key of a provider whose first call fails.
    let (nokey, _) = fork_with("late/m", "sh call.sh", &["--no-budget"]);
    let res = p.json(&["wait", &nokey]);
    assert_eq!(
        (res[0]["reason"].as_str(), res[0]["calls"].as_u64()),
        (Some("exit"), Some(0)),
        "401 first: {res}"
    );
    let mut toml = std::fs::read_to_string(p.root.join("ooz.toml")).unwrap();
    toml.push_str("\"far/nocost-late\" = { input = 20000, output = 40000 }\n");
    std::fs::write(p.root.join("ooz.toml"), toml).unwrap();
    let mut env = std::fs::read_to_string(p.root.join(".env")).unwrap();
    env.push_str("LATE_KEY=late-123\n");
    std::fs::write(p.root.join(".env"), env).unwrap();
    // A backend added to ooz.toml while the daemon runs.
    let exe = std::env::current_exe().unwrap();
    std::fs::write(
        p.root.join("ooz.toml"),
        format!(
            "{}\n[backends.fake2]\ncommand = \"{exe} --fake-world\"\nplugin_processes = 5\nplugin_idle = \"1s\"\nparallel_starts = 3\n\n[backends.fakehost]\ncommand = \"{exe} --fake-world --host localhost --no-internet\"\n",
            std::fs::read_to_string(p.root.join("ooz.toml")).unwrap(),
            exe = exe.display()
        ),
    )
    .unwrap();
    let node = p.json(&[
        "create",
        "--backend",
        "fake2",
        "--image",
        "x",
        "--command",
        "true",
    ]);
    assert_eq!(node["world"]["backend"], "fake2", "{node}");
    // Its plugin pool has the limits its table gives; the processes nobody uses for `plugin_idle` are ended.
    let log = || std::fs::read_to_string(p.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
    assert!(
        log().contains("world fake2: started plugin process 1 of at most 5:")
            && log().contains("world fake2: at most 3 machine starts at once (ooz.toml)"),
        "the limits of fake2's pool:\n{}",
        p.log_tail()
    );
    let t0 = Instant::now();
    while !log()
        .lines()
        .any(|l| l.contains("world fake2: ended ") && l.contains(" not used for 1s (0 alive)"))
    {
        assert!(
            t0.elapsed() < Duration::from_secs(20),
            "fake2's idle plugin processes are not ended:\n{}",
            p.log_tail()
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let again = p.json(&[
        "create",
        "--backend",
        "fake2",
        "--image",
        "x",
        "--command",
        "true",
    ]);
    assert_eq!(again["world"]["backend"], "fake2", "{again}");
    println!(
        "ok   a backend added while the daemon runs gets its pool limits; idle plugin processes are ended, \
         later calls start new ones"
    );
    // A plugin whose machines run on this computer (caps.host) gives them that name, not the public addresses.
    let local = p.json(&[
        "create",
        "--backend",
        "fakehost",
        "--image",
        "x",
        "--command",
        "sh -c \"$OOZ_TASK\"",
    ]);
    let r = p.json(&[
        "fork",
        local["id"].as_str().unwrap_or(""),
        "--task",
        "echo \"$OOZ_URL $OOZ_PROXY_URL\"",
    ]);
    let stdout = p.json(&["show", r[0]["node"].as_str().unwrap_or("")])["made_by"]["stop"]["data"]
        ["stdout"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let urls = p.ok(&["cat", &stdout]);
    let toml = std::fs::read_to_string(p.root.join("ooz.toml")).unwrap();
    let port = |section: &str| {
        let rest = &toml[toml.find(section).unwrap()..];
        let listen = &rest[rest.find("listen = \"127.0.0.1:").unwrap() + 20..];
        listen[..listen.find('"').unwrap()].to_string()
    };
    assert_eq!(
        urls.trim(),
        format!(
            "http://localhost:{} http://localhost:{}/v1",
            port("[daemon]"),
            port("[proxy]")
        ),
        "{r}"
    );
    println!(
        "ok   a backend whose plugin gives caps.host: its machines reach the daemon and the proxy by that name"
    );
    no_internet(
        p,
        up,
        local["id"].as_str().unwrap_or(""),
        &port("[daemon]"),
        &port("[proxy]"),
    );
    // The CLI reads the new price: no refusal.
    let (late_price, _) = fork("far/nocost-late", "sh call.sh");
    let (late_key, _) = fork_with("late/m", "sh call.sh", &["--no-budget"]);
    let res = p.json(&["wait", &priced, &unpriced, &late_price, &late_key]);
    let r = |i: usize| &res[i];
    assert_eq!(
        (r(0)["reason"].as_str(), r(0)["calls"].as_u64()),
        (Some("limit"), Some(3)),
        "{}",
        r(0)
    );
    assert!(
        (r(0)["usd"].as_f64().unwrap_or(0.0) - 0.54).abs() < 1e-6,
        "{}",
        r(0)
    );
    assert_eq!(
        (r(1)["calls"].as_u64(), r(1)["usd"].as_f64()),
        (Some(1), Some(0.0)),
        "{}",
        r(1)
    );
    let shown = p.ok(&["show", &unpriced]);
    assert!(
        shown.contains("spent $0.0000 / none"),
        "--no-budget shows no budget: {shown}"
    );
    assert!(
        (r(2)["usd"].as_f64().unwrap_or(0.0) - 0.18).abs() < 1e-6,
        "price added without a restart: {}",
        r(2)
    );
    assert_eq!(
        r(3)["calls"].as_u64(),
        Some(1),
        "key added without a restart: {}",
        r(3)
    );
    let by = format!("session:{priced}");
    let entries = p.ok(&["log", "--kind", "entry", "--by", &by, "--json"]);
    assert!(entries.contains("\"cost_from\": \"prices\""), "{entries}");
    println!(
        "ok   prices: budget enforced from [prices] ($0.54 after 3 calls); an unpriced model is refused, runs with --no-budget; a new price, key and backend work without a restart"
    );
}

/// A call served outside the route's pin shows in the proxy log (once per session), in the result line of
/// `ooz wait` and in `ooz show <session>`.
fn pin_warning(p: &Project, n0: &str) {
    let start = |model: &str, task: &str| {
        p.ok(&["fork", n0, "--model", model, "--task", task, "-d", "-q"])
            .trim()
            .to_string()
    };
    let off = start("pinned/fake-model", "sh call.sh; sh call.sh");
    let on = start("pinok/fake-model", "sh call.sh");
    let text = p.ok(&["wait", &off, &on]);
    let line = |s: &str| {
        text.lines()
            .find(|l| l.contains(s))
            .unwrap_or("")
            .to_string()
    };
    assert!(line(&off).contains("outside pin"), "{text}");
    assert!(!line(&on).contains("outside pin"), "{text}");
    let shown = p.ok(&["show", &off]);
    assert!(
        shown.contains("served by FakeProv 2 calls (outside the pin deepinfra)"),
        "{shown}"
    );
    assert!(p.ok(&["show", &on]).contains("served by FakeProv 1 call\n"));
    let log = std::fs::read_to_string(p.root.join(".ooz/logs/proxy.log")).unwrap_or_default();
    let short = &off[off.len() - 6..];
    let warned = log
        .lines()
        .filter(|l| {
            l.contains(&format!(
                "session {short}: served by FakeProv, outside the pin [deepinfra]"
            ))
        })
        .count();
    assert_eq!(warned, 1, "one proxy log line per session");
    println!(
        "ok   pin: a call outside the pin shows in the proxy log once, in the wait result and in ooz show"
    );
}

/// `ooz down` with sessions running: a script gets a refusal; `--force` leaves them running and the next `ooz up`
/// re-attaches them (a model call after the restart works) or closes the ones that ended meanwhile; `--stop` freezes
/// them first.
fn down_and_reattach(p: &Project, n0: &str) {
    let start = |task: &str| {
        p.ok(&["fork", n0, "--task", task, "-d", "-q"])
            .trim()
            .to_string()
    };
    let s_long = start("sleep 5; sh call.sh");
    let s_ends = start("sleep 1; exit 5");
    // A process that ended after the harness started leaves a newer output file (as each `ooz-bridge deliver` does):
    // the rescue must still watch the harness, which exits 4 later, not take that one's exit 0.
    let s_later = start(
        "mkdir -p ../var/lib/ooz/proc; sleep 1; : > ../var/lib/ooz/proc/later.out; \
         echo 0 > ../var/lib/ooz/proc/later.exit; sleep 4; exit 4",
    );
    let o = p.run(&["down"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("3 sessions are running") && err.contains("--force"),
        "{err}"
    );
    p.ok(&["down", "--force"]);
    std::thread::sleep(Duration::from_millis(1500));
    p.ok(&["up", "-d"]);
    let res = p.json(&["wait", &s_long, &s_ends]);
    let (l, e) = (&res[0], &res[1]);
    assert_eq!(
        (
            l["reason"].as_str(),
            l["exit_code"].as_i64(),
            l["calls"].as_u64()
        ),
        (Some("exit"), Some(0), Some(1)),
        "{l}"
    );
    assert_eq!(
        (e["reason"].as_str(), e["exit_code"].as_i64()),
        (Some("exit"), Some(5)),
        "{e}"
    );
    assert!(e["node"].is_string(), "{e}");
    let later = &p.json(&["wait", &s_later])[0];
    assert_eq!(
        (later["reason"].as_str(), later["exit_code"].as_i64()),
        (Some("exit"), Some(4)),
        "the harness, not the newest process: {later}"
    );
    println!(
        "ok   down --force, up: a running session re-attached (its model call after the restart worked, a newer \
         process in its machine did not fool it), one that ended meanwhile closed with its exit code"
    );

    let s_stop = start("sleep 30");
    p.ok(&["down", "--stop"]);
    p.ok(&["up", "-d"]);
    let k = p.json(&["wait", &s_stop]);
    assert_eq!(k[0]["reason"], "killed", "{k}");
    assert!(k[0]["node"].is_string(), "{k}");
    println!("ok   down --stop: running sessions frozen into nodes first");
}

/// `ooz up` in a second project: ports another project's ooz holds are refused before anything starts; a pid file and
/// a tunnel.json left by a crash (the pid now another process's) neither hold `up` back nor make `down` signal that
/// process.
fn up_guards(p: &Project, upstream: u16) {
    std::thread::sleep(Duration::from_millis(5));
    let q = Project::new(upstream);
    let guard = Down {
        root: q.root.clone(),
        docker: false,
    };
    let own = std::fs::read_to_string(q.root.join("ooz.toml")).unwrap();
    std::fs::copy(p.root.join("ooz.toml"), q.root.join("ooz.toml")).unwrap();
    let t0 = Instant::now();
    let o = q.run(&["up", "-d"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.code() == Some(7) && err.contains("is taken by another program"),
        "{err}"
    );
    assert!(t0.elapsed() < Duration::from_secs(5), "{:?}", t0.elapsed());
    std::fs::write(q.root.join("ooz.toml"), own).unwrap();
    // A crash's leftovers: the pid of a live process that is not ooz, a tunnel still opening.
    let mut other = Command::new("sleep").arg("60").spawn().unwrap();
    std::fs::write(q.root.join(".ooz/up.pid"), other.id().to_string()).unwrap();
    std::fs::write(
        q.root.join(".ooz/tunnel.json"),
        r#"{"daemon": "https://gone.trycloudflare.com", "proxy": "https://gone2.trycloudflare.com/v1", "ready": false}"#,
    )
    .unwrap();
    let st = q.json(&["status"]);
    assert!(st["pid"].is_null() && st["tunnel"].is_null(), "{st}");
    assert!(q.ok(&["down"]).contains("not running"));
    let t0 = Instant::now();
    q.ok(&["up", "-d"]);
    assert!(
        t0.elapsed() < Duration::from_secs(15),
        "up -d waited for the old tunnel: {:?}",
        t0.elapsed()
    );
    let st = q.json(&["status"]);
    assert!(
        st["daemon"]["up"] == true
            && st["pid"]
                .as_u64()
                .is_some_and(|x| x != u64::from(other.id()))
            && st["tunnel"].is_null(),
        "{st}"
    );
    assert!(!q.root.join(".ooz/tunnel.json").exists());
    q.ok(&["down"]);
    assert!(
        other.try_wait().unwrap().is_none(),
        "ooz down signalled a process that is not ooz"
    );
    let _ = other.kill();
    assert!(!q.root.join(".ooz/up.pid").exists());
    drop(guard);
    let _ = std::fs::remove_dir_all(&q.root);
    println!(
        "ok   up guards: ports of another project's ooz refused at once (conflict, 7); a crash's up.pid (another \
process's pid now) and tunnel.json neither hold up -d back nor reach that process"
    );
}

fn proxy_down(p: &Project, n0: &str) {
    p.ok(&["down"]);
    p.ok(&["up", "daemon", "-d"]);
    let o = p.run(&["run", n0, "--task", "true"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success(),
        "a session must not start without the proxy"
    );
    assert!(
        err.contains("proxy is not reachable") && err.contains("→ ooz help up"),
        "{err}"
    );
    assert_eq!(
        o.status.code(),
        Some(5),
        "the proxy down is daemon_down: {err}"
    );
    p.ok(&["down"]);
    let o = p.run(&["ps", "--json"]);
    let e: Value = serde_json::from_slice(&o.stderr).unwrap_or_default();
    assert!(
        o.status.code() == Some(5)
            && e["error"]["kind"] == "daemon_down"
            && e["error"]["hint"] == "ooz help up",
        "{e}"
    );
    println!("ok   proxy down: the daemon refuses to start a session; daemon_down (5) for both");
}

/// `ooz up` ignores SIGPIPE. The CLI takes the default (a closed pipe ends `ooz ls | head` quietly), and 0.11.0's
/// `ooz up` kept it: one write to a pipe or a connection whose other end was gone killed the daemon and the proxy
/// without a word, up.pid stayed and the machines ran on. Here the signal itself is sent to the server: it must still
/// be the same process, hold the project and answer `/v1/health`.
fn up_survives_sigpipe() {
    let p = Project::new(free_port());
    let _watchdog = watchdog(p.root.clone(), false);
    let guard = Down {
        root: p.root.clone(),
        docker: false,
    };
    p.ok(&["up", "-d"]);
    let st = p.json(&["status"]);
    let pid = st["pid"].as_i64().expect("ooz status names the pid") as i32;
    let health = format!("{}/v1/health", st["daemon"]["url"].as_str().unwrap());
    let answers = || {
        let o = Command::new("curl")
            .args(["-s", "-m", "5", &health])
            .output()
            .expect("curl");
        serde_json::from_slice::<Value>(&o.stdout).unwrap_or_default()["ok"] == true
    };
    assert!(answers(), "the daemon answers {health} before the signal");
    for n in 1..=3 {
        assert_eq!(
            unsafe { libc::kill(pid, libc::SIGPIPE) },
            0,
            "SIGPIPE {n}: no process {pid} (an earlier SIGPIPE ended ooz up)\n{}",
            p.log_tail()
        );
        // A signal that ends a process does so at once: a moment is enough to see it.
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            answers(),
            "SIGPIPE {n} ended ooz up: nothing answers {health}\n{}",
            p.log_tail()
        );
    }
    let st = p.json(&["status"]);
    assert!(
        st["pid"].as_i64() == Some(i64::from(pid))
            && st["daemon"]["up"] == true
            && st["proxy"]["up"] == true,
        "after SIGPIPE: {st}"
    );
    // It still stops the usual way, and leaves no up.pid behind.
    p.ok(&["down"]);
    assert!(!p.root.join(".ooz/up.pid").exists());
    drop(guard);
    let _ = std::fs::remove_dir_all(&p.root);
    println!(
        "ok   ooz up ignores SIGPIPE: the daemon and the proxy answer after it, the same process"
    );
}

/// The same main path on local Docker, without a model (free, about 30 s): create on debian:bookworm-slim with
/// setup → run (label moves) → fork -n 2 → judge → label → stop. `cargo test -p ooz -- --ignored`.
fn docker_smoke() {
    let t0 = Instant::now();
    let p = Project::new(free_port());
    // The static bridges `scripts/build-bridge.sh` builds: the machines get one, so the relay runs in them.
    let bridges = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/bridge"));
    let relay =
        bridges.join("aarch64/ooz-bridge").is_file() && bridges.join("x86_64/ooz-bridge").is_file();
    if relay {
        std::os::unix::fs::symlink(&bridges, p.root.join("bridge")).unwrap();
    }
    let toml = std::fs::read_to_string(p.root.join("ooz.toml")).unwrap();
    let toml = toml
        .replace("backend = \"fake\"", "backend = \"docker\"")
        .replace(
            "command = 'sh \"$ROOT/judge/score.sh\"'",
            "command = 'sh /judge/score.sh'",
        );
    std::fs::write(p.root.join("ooz.toml"), toml).unwrap();
    std::fs::write(
        p.root.join("score.sh"),
        "cat /work/seen.txt; n=$(grep -c child /work/child.txt); echo \"{\\\"score\\\": 0.75, \\\"n\\\": $n}\"\n",
    )
    .unwrap();
    let _watchdog = watchdog(p.root.clone(), true);
    let guard = Down {
        root: p.root.clone(),
        docker: true,
    };
    let conformance = p.ok(&["backend", "test", "docker"]);
    assert!(conformance.contains("all checks passed"), "{conformance}");
    println!("ok   ooz backend test docker");
    p.ok(&["up", "-d"]);
    let node = p.json(&[
        "create",
        "--image",
        "debian:bookworm-slim",
        "--setup",
        "echo built > /work/built.txt",
        "--command",
        "sh -c \"$OOZ_TASK\"",
        "--label",
        "base",
    ]);
    let n0 = node["id"].as_str().expect("node").to_string();
    println!(
        "ok   docker create: {n0} ({:.0}s)",
        t0.elapsed().as_secs_f64()
    );
    let r = p.json(&[
        "run",
        "base",
        "--task",
        "cat built.txt > seen.txt; echo \"$OPENAI_BASE_URL $OOZ_RELAY_URL\" > model-url.txt; \
         /opt/ooz/bin/ooz-bridge sleep --until 1m 2> /dev/null; echo $? > sleep-code.txt; echo done",
    ]);
    assert_eq!(r[0]["reason"], "exit", "{r}");
    assert_ne!(p.ok(&["show", "base", "-q"]).trim(), n0, "label base moved");
    let url = p.ok(&["diff", &n0, "base", "model-url.txt"]);
    if relay {
        assert!(
            url.contains("+http://127.0.0.1:7779/v1 http://127.0.0.1:7779/v1"),
            "the harness's model address is the relay in the machine: {url}"
        );
        let code = p.ok(&["diff", &n0, "base", "sleep-code.txt"]);
        assert!(
            code.contains("+9"),
            "ooz-bridge sleep on Docker: unsupported (exit 9): {code}"
        );
        println!(
            "ok   docker relay: the harness's model address is ooz-bridge relay on localhost; ooz-bridge sleep: unsupported"
        );
    } else {
        println!("skip docker relay: no target/bridge (scripts/build-bridge.sh builds it)");
    }
    let ids = p.ok(&[
        "fork",
        "base",
        "-n",
        "2",
        "--task",
        "echo child > child.txt",
        "-d",
        "-q",
    ]);
    let stop = p.ok(&["fork", "base", "--task", "sleep 120", "-d", "-q"]);
    let mut args = vec!["wait", "-q"];
    args.extend(ids.split_whitespace());
    p.ok(&args);
    let tips = p.ok(&["ls", "-q", "--under", "base"]);
    let tips: Vec<&str> = tips.split_whitespace().collect();
    assert_eq!(tips.len(), 2, "{tips:?}");
    let mut args = vec!["judge", "--with", "j", "--json"];
    args.extend(&tips);
    for v in p.json(&args).as_array().expect("verdicts") {
        assert_eq!(
            (
                v["data"]["score"].as_f64(),
                v["data"]["result"]["n"].as_i64()
            ),
            (Some(0.75), Some(1)),
            "{v}"
        );
    }
    p.ok(&["label", "best", tips[0]]);
    let stat = p.ok(&["diff", "base", tips[0], "/work", "--stat"]);
    assert_eq!(stat, "A  /work/child.txt\n1 file changed: 1 added\n");
    let whole = p.ok(&["diff", "base", tips[0], "--stat"]);
    assert_eq!(
        whole, stat,
        "the whole disk has no other changes (no Docker noise)"
    );
    println!("ok   docker diff: the child's one added file, also over the whole disk");
    // ooz rm deletes the snapshot's image; --rm makes none.
    let snap = p.json(&["show", tips[1]])["record"]["rec"]["world"]["snapshot"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let image = |s: &str| {
        Command::new("docker")
            .args(["image", "inspect", s])
            .output()
            .is_ok_and(|o| o.status.success())
    };
    assert!(image(&snap), "the snapshot is an image: {snap}");
    p.ok(&["rm", tips[1]]);
    assert!(!image(&snap), "ooz rm deleted the image {snap}");
    let images = || {
        Command::new("docker")
            .args(["images", "-q"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
            .unwrap_or(0)
    };
    let before = images();
    let s = p.ok(&["fork", "base", "--rm", "--task", "true", "-d", "-q"]);
    let r = p.json(&["wait", s.trim()]);
    assert_eq!(r[0]["reason"], "exit", "{r}");
    assert_eq!(images(), before, "--rm makes no image");
    println!("ok   docker rm: the snapshot's image is deleted; --rm makes none");
    if relay {
        // The machine reports the harness's end: the session is over when the harness is (5 s), not at the daemon's
        // next question (30 s), with the harness's exit code.
        let r = p.json(&["fork", "base", "--rm", "--task", "sleep 5; exit 7"]);
        let seconds = r[0]["seconds"].as_u64().unwrap_or(0);
        assert_eq!(
            (r[0]["reason"].as_str(), r[0]["exit_code"].as_i64()),
            (Some("exit"), Some(7)),
            "{r}"
        );
        assert!((5..20).contains(&seconds), "ended after {seconds} s");
        let s = r[0]["session"].as_str().unwrap_or("");
        let log = std::fs::read_to_string(p.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
        assert!(
            log.contains(&format!(
                "session {}: its machine reports that the harness ended (exit 7)",
                &s[s.len().saturating_sub(6)..]
            )),
            "{}",
            p.log_tail()
        );
        println!(
            "ok   docker exit report: ooz-bridge exited ends the session when the harness does ({seconds} s), exit code 7"
        );
    }
    let o = p.run(&["sleep", stop.trim(), "--json"]);
    let e: Value = serde_json::from_slice(&o.stderr).unwrap_or_default();
    assert!(
        o.status.code() == Some(9) && e["error"]["kind"] == "unsupported",
        "docker keeps only the disk: {e}"
    );
    println!("ok   docker sleep: refused as unsupported (exit 9); docker keeps only the disk");
    p.ok(&["stop", stop.trim()]);
    let k = p.json(&["wait", stop.trim()]);
    assert_eq!(k[0]["reason"], "killed", "{k}");
    // A daemon restart while a session runs: the next `ooz up` re-attaches it.
    let s = p.ok(&[
        "fork",
        "base",
        "--task",
        "sleep 4; echo after > after.txt",
        "-d",
        "-q",
    ]);
    std::thread::sleep(Duration::from_millis(500));
    p.ok(&["down", "--force"]);
    p.ok(&["up", "-d"]);
    let r = p.json(&["wait", s.trim()]);
    assert_eq!(
        (r[0]["reason"].as_str(), r[0]["exit_code"].as_i64()),
        (Some("exit"), Some(0)),
        "{r}"
    );
    let stat = p.ok(&[
        "diff",
        "base",
        r[0]["node"].as_str().unwrap_or(""),
        "/work",
        "--stat",
    ]);
    assert!(stat.contains("A  /work/after.txt"), "{stat}");
    println!("ok   docker down --force, up: the running session re-attached and finished");
    println!(
        "ok   docker run, fork -n 2, judge, label, stop ({:.0}s)",
        t0.elapsed().as_secs_f64()
    );
    drop(guard); // also removes the snapshot images this test made
    let _ = std::fs::remove_dir_all(&p.root);
    println!("docker_smoke: passed in {:.1}s", t0.elapsed().as_secs_f64());
}

// ---------- the project and the CLI ----------

#[derive(Clone)]
struct Project {
    root: PathBuf,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("free port")
}

impl Project {
    fn new(upstream: u16) -> Project {
        let root = std::env::temp_dir().join(format!(
            "ooz-flows-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let (d, x) = (free_port(), free_port());
        let exe = std::env::current_exe().unwrap();
        let toml = format!(
            r#"[defaults]
backend = "fake"
model = "up/fake-model"

[limits]
budget = 0.50
timeout = "1m"

[daemon]
listen = "127.0.0.1:{d}"
public_url = "http://127.0.0.1:{d}"

[proxy]
listen = "127.0.0.1:{x}"
public_url = "http://127.0.0.1:{x}/v1"

[providers.up]
url = "http://127.0.0.1:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"

[providers.nokey]
url = "https://provider.invalid/v1"
key_env = "MISSING_KEY"

[backends.fake]
command = "{exe} --fake-world"
timeout_s = 7200
parallel_starts = 8

[harnesses.broken]
command = "FAKE_SPAWN_FAILS"

# A harness that keeps running: quiet for 2 s, it goes to sleep with the machine's memory.
[harnesses.keeps]
command = 'sh -c "$OOZ_TASK"'
sleep_after = "2s"

# The same with a channel: a message reaches it through `deliver` (the text on stdin, OOZ_MSG_* set), the answer is
# its stdout; a message saying FAIL makes it fail.
[harnesses.answers]
command = 'sh -c "$OOZ_TASK"'
sleep_after = "2s"
deliver = 'read -r t; case "$t" in *FAIL*) echo boom >&2; exit 3;; esac; printf "got: %s from %s in %s" "$t" "$OOZ_MSG_FROM" "$OOZ_MSG_THREAD"'

# A harness that asks for the daemon's MCP endpoint (OOZ_MCP_URL).
[harnesses.mcp]
command = 'sh -c "$OOZ_TASK"'
mcp = true

# A harness with scheduled jobs: the built-in hermes's `wake_at` script, reading a jobs.json in the fake machine.
[harnesses.timers]
command = 'sh -c "$OOZ_TASK"'
sleep_after = "1h"
wake_at = 'python3 {wake} ./root/.hermes/cron/jobs.json'


[judges.j]
files = ["score.sh"]
command = 'sh "$ROOT/judge/score.sh"'
timeout = "30s"

# Scores what the agent wrote into score.txt.
[judges.byfile]
command = 'printf "{{\"score\": %s, \"vs_random\": 1.0}}" "$(cat score.txt 2>/dev/null || echo 0)"'
timeout = "30s"

# `127.1` is 127.0.0.1 written short: ooz treats it as a remote provider (a key is needed, cost is not free).
[providers.far]
url = "http://127.1:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"

[providers.late]
url = "http://127.1:{upstream}/v1"
key_env = "LATE_KEY"

# The fake provider says every call was served by "FakeProv".
[providers.strict]
url = "http://127.0.0.1:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"

# The same fake provider under another URL: what the proxy learns about one upstream stays with its URL.
[providers.needy]
url = "http://localhost:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"

[providers.pinned]
url = "http://127.0.0.1:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"
params = {{ provider = {{ only = ["deepinfra"] }} }}

[providers.pinok]
url = "http://127.0.0.1:{upstream}/v1"
key_env = "FAKE_UPSTREAM_KEY"
params = {{ provider = {{ order = ["fakeprov/fp8"], allow_fallbacks = false }} }}

[prices]
"up/nocost" = {{ input = 20000, output = 40000 }}
"#,
            exe = exe.display(),
            wake = concat!(env!("CARGO_MANIFEST_DIR"), "/src/presets/hermes-wake.py"),
        );
        std::fs::write(root.join("ooz.toml"), toml).unwrap();
        std::fs::write(root.join(".env"), "FAKE_UPSTREAM_KEY=fk-test-123\n").unwrap();
        std::fs::write(
            root.join("call.sh"),
            r#"#!/bin/sh
# call.sh [stream] [reasoning]: one chat call through the proxy; prints the body, then the HTTP status.
# With "reasoning" the earlier assistant message carries reasoning_content, as LiteLLM sends it back.
s=false; [ "$1" = stream ] && s=true
r=""; [ "$2" = reasoning ] && r=',"reasoning_content":"earlier thoughts"'
curl -s -w '\nHTTP %{http_code}\n' "$OPENAI_BASE_URL/chat/completions" \
  -H "Authorization: Bearer $OPENAI_API_KEY" -H 'Content-Type: application/json' \
  -d "{\"model\":\"x\",\"stream\":$s,\"messages\":[{\"role\":\"user\",\"content\":\"hi $OOZ_SESSION_ID $$\"},{\"role\":\"assistant\",\"content\":\"earlier\",\"provider_specific_fields\":{}$r},{\"role\":\"user\",\"content\":\"again\"}]}"
"#,
        )
        .unwrap();
        std::fs::write(
            root.join("score.sh"),
            // Overlapping verdicts, noted in the fake world's own folder: while it runs, each verdict keeps a file of
            // its own in judging/, and one that finds another file there overlaps (of two verdicts that run at once,
            // the second to start finds the first one's file). Not mkdir as a lock: uutils' mkdir (the coreutils of
            // Ubuntu 26.04, GitHub's runner) lets two calls at the same instant both succeed. While the folder
            // judge-pair exists (the -j 2 check), each verdict first waits, at most 20 s, until the other one runs
            // too: two verdicts run at once overlap however far apart their machines' copies end (seconds on a slow
            // CI runner), and verdicts run one after the other do not.
            "W=\"$ROOT/../..\"; R=\"$W/judging\"\n\
             mkdir -p \"$R\"; : > \"$R/$$\"\n\
             if [ -d \"$W/judge-pair\" ]; then\n\
               i=0; while set -- \"$R\"/*; [ $# -lt 2 ] && [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done\n\
             fi\n\
             set -- \"$R\"/*; [ $# -gt 1 ] && echo overlap >> \"$W/judge.log\"\n\
             sleep 1.5; cat seen.txt child.txt; rm -f \"$R/$$\"\n\
             echo '{\"score\": 0.75, \"n\": 4}'\n",
        )
        .unwrap();
        Project { root }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(OOZ)
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .env_remove("OOZ_URL")
            .env_remove("OOZ_KEY")
            .env_remove("OOZ_PROXY_KEY")
            // `ooz version` would ask GitHub for the newest release; the tests stay off the network.
            .env("OOZ_NO_UPDATE_NOTIFIER", "1")
            // Machines get the static bridge only where a test put one in `bridge/` (the Docker smoke test); the fake
            // world's machines run on this computer, where two relays would share one port, so the rest get none.
            .env(
                "OOZ_BRIDGE_DIR",
                if self.root.join("bridge").is_dir() {
                    self.root.join("bridge").into_os_string()
                } else {
                    "none".into()
                },
            )
            .stdin(Stdio::null())
            .output()
            .expect("run ooz")
    }

    /// stdout of a command that must succeed.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            o.status.success(),
            "ooz {} failed:\n{}{}\n--- daemon log ---\n{}",
            args.join(" "),
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
            self.log_tail()
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        if !a.contains(&"--json") {
            a.push("--json");
        }
        let out = self.ok(&a);
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("ooz {}: {e}: {out}", a.join(" ")))
    }

    fn log_tail(&self) -> String {
        let t = std::fs::read_to_string(self.root.join(".ooz/logs/daemon.log")).unwrap_or_default();
        let lines: Vec<&str> = t.lines().collect();
        lines[lines.len().saturating_sub(30)..].join("\n")
    }
}

/// The clean-up when a test ends, also on a panic and from the watchdog: `ooz down`; a daemon that does not stop (a
/// deadlock) and the fake machines' running processes are killed. With `docker`, also the containers of the project's
/// running sessions (`ooz down` leaves them for the next `ooz up` to re-attach) and its nodes' snapshot images: only
/// what this project's daemon lists, never other ooz machines on the same Docker. The project's folder goes after a
/// test that passed (the test removes it after this); a failed test keeps it for a look and says where.
struct Down {
    root: PathBuf,
    docker: bool,
}

impl Drop for Down {
    fn drop(&mut self) {
        let ooz = |args: &[&str]| {
            let mut c = Command::new(OOZ);
            c.arg("-C").arg(&self.root).args(args);
            c
        };
        let list = |args: &[&str], at: &str| -> Vec<String> {
            let mut c = ooz(args);
            c.arg("--json").stdout(Stdio::piped());
            let v: Value = run_for(c, Duration::from_secs(20))
                .and_then(|o| serde_json::from_slice(&o).ok())
                .unwrap_or_default();
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.pointer(at)?.as_str().map(String::from))
                .collect()
        };
        let (containers, images) = if self.docker {
            (
                list(&["ps"], "/start/sandbox"),
                list(&["ls", "--all"], "/world/snapshot"),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let mut down = ooz(&["down"]);
        down.stdout(Stdio::null());
        let _ = run_for(down, Duration::from_secs(60));
        let kill = |pid: i32| unsafe {
            libc::kill(pid, libc::SIGKILL);
        };
        if let Ok(pid) = std::fs::read_to_string(self.root.join(".ooz/up.pid")) {
            pid.trim().parse().into_iter().for_each(kill);
        }
        let machines = self.root.join(".fake-world/machines");
        for m in std::fs::read_dir(machines).into_iter().flatten().flatten() {
            fake_world::pids(&m.path())
                .into_iter()
                .for_each(|p| kill(-p));
        }
        let docker = |args: &[&str], ids: &[String]| {
            if !ids.is_empty() {
                let _ = Command::new("docker").args(args).args(ids).output();
            }
        };
        docker(&["rm", "-f"], &containers);
        docker(&["rmi"], &images);
        if std::thread::panicking() {
            eprintln!(
                "flows: the project is kept in {} (daemon log: .ooz/logs/daemon.log)",
                self.root.display()
            );
        }
    }
}

/// Runs `c` (stdin and stderr closed) for at most `limit`, so a hung daemon cannot hang the clean-up: what it printed
/// on stdout when `c` set it to a pipe, None when it did not finish.
fn run_for(mut c: Command, limit: Duration) -> Option<Vec<u8>> {
    let mut child = c.stdin(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take().map(|mut o| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = o.read_to_end(&mut b);
            b
        })
    });
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if let Ok(Some(_)) = child.try_wait() {
            return Some(out.and_then(|t| t.join().ok()).unwrap_or_default());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Fails the run when a test has no result after [`WATCHDOG`]: it cleans up like [`Down`] and exits. The test ending
/// (the returned value dropped) stops it.
#[must_use]
fn watchdog(root: PathBuf, docker: bool) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if rx.recv_timeout(WATCHDOG) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!(
                "flows: no result after {WATCHDOG:?} (a deadlock?); stopping, the project is kept in {}",
                root.display()
            );
            drop(Down { root, docker });
            std::process::exit(1);
        }
    });
    tx
}

// ---------- the fake model provider ----------

struct Upstream {
    port: u16,
    /// Every chat call: {"auth": header, "body": request JSON}.
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Upstream {
    fn start() -> Upstream {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs = requests.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let reqs = reqs.clone();
                std::thread::spawn(move || answer(s, &reqs));
            }
        });
        Upstream { port, requests }
    }
}

fn answer(mut s: TcpStream, reqs: &Mutex<Vec<Value>>) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let (mut len, mut auth, mut line) = (0usize, String::new(), String::new());
    while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
        let l = line.to_ascii_lowercase();
        if let Some(v) = l.strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
        if l.starts_with("authorization:") {
            auth = line["authorization:".len()..].trim().to_string();
        }
        line.clear();
    }
    let mut body = vec![0; len];
    let _ = r.read_exact(&mut body);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    reqs.lock()
        .unwrap()
        .push(json!({"auth": auth, "body": body}));
    // Models named slow-* answer after 4 s: a call in flight for longer than a short quiet time.
    if body["model"]
        .as_str()
        .is_some_and(|m| m.starts_with("slow"))
    {
        std::thread::sleep(Duration::from_secs(4));
    }
    // Models whose name starts with "nocost" get no cost in the answer, like most providers.
    let usage = if body["model"]
        .as_str()
        .is_some_and(|m| m.starts_with("nocost"))
    {
        json!({"prompt_tokens": 5, "completion_tokens": 2})
    } else {
        json!({"prompt_tokens": 5, "completion_tokens": 2, "cost": COST})
    };
    // Models named needy-* answer 400 to every call, saying an assistant message lacks reasoning_content, in
    // DeepSeek's words (its thinking mode wants it on every earlier answer).
    if body["model"]
        .as_str()
        .is_some_and(|m| m.starts_with("needy"))
    {
        let out = r#"{"error":{"message":"Missing `reasoning_content` field in the assistant message at index 1","type":"invalid_request_error"}}"#;
        let _ = write!(
            s,
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        );
        return;
    }
    // Models named strict-* answer 400 to reasoning_content, in Groq's words.
    if body["model"]
        .as_str()
        .is_some_and(|m| m.starts_with("strict"))
        && body["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m.get("reasoning_content").is_some())
    {
        let out = r#"{"error":{"message":"'messages.2' : for 'role:assistant' the following must be satisfied[('messages.2' : property 'reasoning_content' is unsupported)]","type":"invalid_request_error"}}"#;
        let _ = write!(
            s,
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        );
        return;
    }
    let has_tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
    let after_tool = body["messages"]
        .as_array()
        .and_then(|m| m.last())
        .is_some_and(|m| m["role"] == "tool");
    if body["stream"] == true && has_tools && !after_tool {
        // `ooz provider test`'s first call: answer with a tool call.
        let tc = json!({"choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [
            {"index": 0, "id": "call_1", "type": "function", "function": {"name": "add", "arguments": "{\"a\":2,\"b\":3}"}}]}}],
            "model": "fake-model", "provider": "FakeProv"});
        let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": usage});
        let out = format!("data: {tc}\n\ndata: {end}\n\ndata: [DONE]\n\n");
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        );
    } else if body["stream"] == true {
        let mut out = String::new();
        for (i, t) in ["Hello", " there"].iter().enumerate() {
            let mut d = json!({"choices": [{"index": 0, "delta": {"content": t}}]});
            if i == 0 {
                d["id"] = json!("gen-s");
                d["model"] = json!("fake-model");
                d["provider"] = json!("FakeProv");
                d["choices"][0]["delta"]["role"] = json!("assistant");
            }
            out.push_str(&format!("data: {d}\n\n"));
        }
        out.push_str(&format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage})
        ));
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        );
    } else {
        let out = json!({
            "id": "gen-1", "object": "chat.completion", "model": "fake-model", "provider": "FakeProv",
            "choices": [{"index": 0, "message": {"role": "assistant",
                "content": if after_tool { "2 + 3 = 5" } else { "hi from fake" }}, "finish_reason": "stop"}],
            "usage": usage,
        })
        .to_string();
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        );
    }
}

// ---------- the fake world plugin ----------

mod fake_world {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD as B64;
    use serde_json::{Value, json};
    use std::io::{BufRead, Read, Write};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    type R = Result<Value, (i64, String)>;
    const NOT_FOUND: i64 = -32001;
    /// `--fake-world --host NAME`: the plugin says its machines run on this computer and reach it as NAME (caps.host).
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    /// `--fake-world --no-internet`: the plugin says it can start machines without internet (caps.no_internet).
    static NO_INTERNET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    /// State lives on disk under the plugin's working directory (the project root), because the daemon may run
    /// several copies of a plugin.
    pub fn serve() {
        let args: Vec<String> = std::env::args().collect();
        let host = args
            .iter()
            .position(|a| a == "--host")
            .and_then(|i| args.get(i + 1).cloned());
        HOST.set(host).unwrap();
        NO_INTERNET
            .set(args.iter().any(|a| a == "--no-internet"))
            .unwrap();
        let base = std::env::current_dir().unwrap().join(".fake-world");
        std::fs::create_dir_all(base.join("machines")).unwrap();
        std::fs::create_dir_all(base.join("snapshots")).unwrap();
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            let resp = match handle(&base, req["method"].as_str().unwrap_or(""), &req["params"]) {
                Ok(v) => json!({"jsonrpc": "2.0", "id": req["id"], "result": v}),
                Err((code, message)) => {
                    json!({"jsonrpc": "2.0", "id": req["id"], "error": {"code": code, "message": message}})
                }
            };
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{resp}");
            let _ = out.flush();
        }
    }

    fn new_id(prefix: &str) -> String {
        static N: AtomicU64 = AtomicU64::new(0);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!(
            "{prefix}{t:x}{:x}{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        )
    }

    fn machine(base: &Path, p: &Value) -> Result<PathBuf, (i64, String)> {
        let live = p["live"].as_str().unwrap_or("");
        let d = base.join("machines").join(live);
        if live.is_empty() || !d.is_dir() {
            return Err((NOT_FOUND, format!("no such machine: {live}")));
        }
        Ok(d)
    }

    /// A path in the machine → the same path under its directory.
    fn at(root: &Path, path: &str) -> PathBuf {
        root.join(path.trim_start_matches('/'))
    }

    /// The copy of a "memory" snapshot after the first: a process cannot be cloned here, so each one that was running
    /// starts again from its recorded command, under the same proc ID (the daemon keeps watching it).
    fn respawn(root: &Path) {
        let dir = at(root, "/var/lib/ooz/proc");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let pid_file = e.path();
            if pid_file.extension().is_none_or(|x| x != "pid")
                || pid_file.with_extension("exit").exists()
            {
                continue;
            }
            let read = |ext: &str| std::fs::read_to_string(pid_file.with_extension(ext));
            let (Ok(cmd), Ok(wd)) = (read("cmd"), read("wd")) else {
                let _ = std::fs::write(pid_file.with_extension("exit"), "137");
                continue;
            };
            let env: Value = read("env")
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null);
            let mut c = Command::new("sh");
            c.arg("-c")
                .arg(&cmd)
                .current_dir(at(root, &wd))
                .env("ROOT", root);
            for (k, v) in env.as_object().into_iter().flatten() {
                c.env(k, v.as_str().unwrap_or(""));
            }
            match c
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
            {
                Ok(mut child) => {
                    let _ = std::fs::write(&pid_file, child.id().to_string());
                    std::thread::spawn(move || child.wait());
                }
                Err(_) => {
                    let _ = std::fs::write(pid_file.with_extension("exit"), "137");
                }
            }
        }
    }

    /// Process groups of a machine's spawned processes that still run. One that wrote its `.exit` has ended: its number
    /// may belong to another process group by now (PIDs are reused), so it is never signalled.
    pub fn pids(root: &Path) -> Vec<i32> {
        std::fs::read_dir(at(root, "/var/lib/ooz/proc"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|f| f.extension().is_some_and(|x| x == "pid"))
            .filter(|f| !f.with_extension("exit").exists())
            .filter_map(|f| std::fs::read_to_string(f).ok()?.trim().parse().ok())
            .collect()
    }

    fn sh(root: &Path, cmd: &str, p: &Value) -> Command {
        let wd = at(root, p["workdir"].as_str().unwrap_or("/"));
        let _ = std::fs::create_dir_all(&wd);
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd).current_dir(wd).env("ROOT", root);
        for (k, v) in p["env"].as_object().into_iter().flatten() {
            c.env(k, v.as_str().unwrap_or(""));
        }
        c
    }

    fn copy(from: &Path, to: &Path) -> Result<(), (i64, String)> {
        let ok = Command::new("cp")
            .arg("-Rp")
            .arg(from)
            .arg(to)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            Ok(())
        } else {
            Err((-32003, format!("cannot copy {}", from.display())))
        }
    }

    fn handle(base: &Path, method: &str, p: &Value) -> R {
        match method {
            "caps" => {
                let mut caps = json!({"backend": "fake", "disk_snapshot": true, "ram_snapshot": true, "fork_max": 64,
                                      "screen": false, "gpu": false, "os": ["linux"], "arch": "fake"});
                if let Some(host) = HOST.get().cloned().flatten() {
                    caps["host"] = json!(host);
                }
                if NO_INTERNET.get() == Some(&true) {
                    caps["no_internet"] = json!(true);
                }
                Ok(caps)
            }
            "create" => {
                let live = new_id("m");
                std::fs::create_dir_all(base.join("machines").join(&live)).unwrap();
                Ok(json!({"live": live}))
            }
            "exec" => {
                let root = machine(base, p)?;
                let cmd = p["cmd"].as_str().unwrap_or("");
                // The daemon creates the workdir with an absolute path; make it inside the machine.
                if let Some(dir) = cmd
                    .strip_prefix("mkdir -p '")
                    .and_then(|r| r.strip_suffix('\''))
                {
                    std::fs::create_dir_all(at(&root, dir)).unwrap();
                    return Ok(json!({"exit": 0, "stdout": "", "stderr": ""}));
                }
                // Its own process group, so the timeout stops what the command started too (and the pipes close),
                // like `timeout N sh -c` in the minimal plugin of `ooz help backends`.
                let mut child = sh(&root, cmd, p)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .process_group(0)
                    .spawn()
                    .map_err(|e| (-32003, e.to_string()))?;
                let read = |mut r: Box<dyn Read + Send>| {
                    std::thread::spawn(move || {
                        let mut s = String::new();
                        let _ = r.read_to_string(&mut s);
                        s
                    })
                };
                let out = read(Box::new(child.stdout.take().unwrap()));
                let err = read(Box::new(child.stderr.take().unwrap()));
                let deadline =
                    Instant::now() + Duration::from_secs(p["timeout"].as_u64().unwrap_or(3600));
                let code = loop {
                    if let Some(s) = child.try_wait().unwrap() {
                        break s.code().unwrap_or(-1);
                    }
                    if Instant::now() > deadline {
                        unsafe {
                            libc::kill(-(child.id() as i32), libc::SIGKILL);
                        }
                        let _ = child.wait();
                        break 124;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                };
                Ok(
                    json!({"exit": code, "stdout": out.join().unwrap(), "stderr": err.join().unwrap()}),
                )
            }
            "spawn" => {
                let root = machine(base, p)?;
                let cmd = p["cmd"].as_str().unwrap_or("");
                if cmd.contains("FAKE_SPAWN_FAILS") {
                    return Err((-32003, "fake: the harness cannot start".into()));
                }
                let proc = new_id("p");
                let dir = at(&root, "/var/lib/ooz/proc");
                std::fs::create_dir_all(&dir).unwrap();
                let b = dir.join(&proc);
                let f = |ext: &str| format!("{}.{ext}", b.display());
                std::fs::write(f("in"), p["stdin"].as_str().unwrap_or("")).unwrap();
                std::fs::write(f("out"), "").unwrap();
                std::fs::write(f("err"), "").unwrap();
                let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
                // Paths relative to the workdir: a machine woken from a "memory" snapshot is the same directory
                // under another name, and the wrapper's working directory moves with it.
                let wd = p["workdir"].as_str().unwrap_or("/").trim_matches('/');
                let up = "../".repeat(wd.split('/').filter(|c| !c.is_empty()).count());
                let r = |ext: &str| format!("{up}var/lib/ooz/proc/{proc}.{ext}");
                let wrapper = format!(
                    "sh -c {} < {} > {} 2> {}; echo $? > {}",
                    q(cmd),
                    q(&r("in")),
                    q(&r("out")),
                    q(&r("err")),
                    q(&r("exit"))
                );
                let mut child = sh(&root, &wrapper, p)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .spawn()
                    .map_err(|e| (-32003, e.to_string()))?;
                std::fs::write(f("pid"), child.id().to_string()).unwrap();
                // What started it, so a copy from a "memory" snapshot can start it again (see `respawn`).
                std::fs::write(f("cmd"), &wrapper).unwrap();
                std::fs::write(f("wd"), p["workdir"].as_str().unwrap_or("/")).unwrap();
                std::fs::write(f("env"), p["env"].to_string()).unwrap();
                std::thread::spawn(move || child.wait());
                Ok(json!({"proc": proc}))
            }
            "proc_status" => {
                let root = machine(base, p)?;
                // Every question is noted, one line with the machine, for `exit_reports`: how often the daemon asks.
                if let Ok(mut log) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(base.join("proc-status.log"))
                {
                    let _ = writeln!(log, "{}", p["live"].as_str().unwrap_or(""));
                }
                let b = at(&root, "/var/lib/ooz/proc").join(p["proc"].as_str().unwrap_or(""));
                let exit = std::fs::read_to_string(b.with_extension("exit")).unwrap_or_default();
                if let Ok(code) = exit.trim().parse::<i64>() {
                    return Ok(json!({"running": false, "exit": code}));
                }
                if !b.with_extension("out").exists() {
                    return Err((NOT_FOUND, "no such process".into()));
                }
                Ok(json!({"running": true, "exit": null}))
            }
            "proc_output" => {
                let root = machine(base, p)?;
                let b = at(&root, "/var/lib/ooz/proc").join(p["proc"].as_str().unwrap_or(""));
                let r = |e: &str| std::fs::read_to_string(b.with_extension(e)).unwrap_or_default();
                Ok(json!({"stdout": r("out"), "stderr": r("err")}))
            }
            "files_write" => {
                let root = machine(base, p)?;
                let path = at(&root, p["path"].as_str().unwrap_or(""));
                let bytes = B64
                    .decode(p["content_b64"].as_str().unwrap_or(""))
                    .map_err(|e| (-32602, e.to_string()))?;
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, bytes).map_err(|e| (-32003, e.to_string()))?;
                if let Some(m) = p["mode"].as_str() {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = u32::from_str_radix(m, 8).unwrap_or(0o644);
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
                }
                Ok(json!({}))
            }
            "files_read" => {
                let root = machine(base, p)?;
                let path = at(&root, p["path"].as_str().unwrap_or(""));
                let bytes = std::fs::read(&path)
                    .map_err(|_| (NOT_FOUND, format!("cannot read {}", path.display())))?;
                Ok(json!({"content_b64": B64.encode(bytes)}))
            }
            "freeze" => {
                let root = machine(base, p)?;
                // A test makes the next N freezes fail: a number in /work/.fake-freeze-fails, counted down.
                let fails = root.join("work/.fake-freeze-fails");
                if let Some(n) = std::fs::read_to_string(&fails)
                    .ok()
                    .and_then(|t| t.trim().parse::<u32>().ok())
                    .filter(|n| *n > 0)
                {
                    let _ = std::fs::write(&fails, (n - 1).to_string());
                    return Err((-32003, "fake freeze failure".into()));
                }
                let ram = p["holds"]
                    .as_array()
                    .is_some_and(|h| h.iter().any(|x| x == "ram"));
                let snap = new_id("s");
                copy(&root, &base.join("snapshots").join(&snap))?;
                if !ram {
                    return Ok(json!({"snapshot": snap, "holds": ["disk"]}));
                }
                std::fs::write(base.join("snapshots").join(format!("{snap}.mem")), "").unwrap();
                // A fork of a live agent: the machine goes on; its copies start its processes again.
                if p["keep"] == true {
                    return Ok(json!({"snapshot": snap, "holds": ["disk", "ram"]}));
                }
                // "Memory": the machine's processes are stopped and the machine is handed to the snapshot; destroy
                // leaves it alone, and the first restore moves it under the new name and lets the processes go on.
                for pid in pids(&root) {
                    unsafe {
                        libc::kill(-pid, libc::SIGSTOP);
                    }
                }
                std::fs::write(root.join(".fake-held"), &snap).unwrap();
                std::fs::write(
                    base.join("snapshots").join(format!("{snap}.ram")),
                    root.to_string_lossy().as_bytes(),
                )
                .unwrap();
                Ok(json!({"snapshot": snap, "holds": ["disk", "ram"]}))
            }
            "restore" => {
                let snap = base
                    .join("snapshots")
                    .join(p["snapshot"].as_str().unwrap_or(""));
                if !snap.is_dir() {
                    return Err((NOT_FOUND, "no such snapshot".into()));
                }
                // What the daemon passed as `config` (the [backends.fake] table), for `restore_config`.
                std::fs::write(base.join("restore-config.json"), p["config"].to_string()).unwrap();
                // Whether the daemon asked for copies without internet, and what they may reach, for `no_internet`.
                std::fs::write(
                    base.join("restore-internet.json"),
                    json!({"internet": p["internet"], "reach": p["reach"]}).to_string(),
                )
                .unwrap();
                // A test makes one restore fail (a provider's quota): the one whose mkdir wins (a removal is not
                // exclusive on every file system, a mkdir is).
                if base.join("restore-fails-once").exists()
                    && std::fs::create_dir(base.join("restore-fails-once.taken")).is_ok()
                {
                    let _ = std::fs::remove_file(base.join("restore-fails-once"));
                    return Err((-32003, "fake: quota of machines reached".into()));
                }
                let ram = snap.with_extension("ram");
                let held = std::fs::read_to_string(&ram).ok().map(PathBuf::from);
                let mut lives = Vec::new();
                for i in 0..p["n"].as_u64().unwrap_or(1) {
                    let live = new_id("m");
                    let dest = base.join("machines").join(&live);
                    // The first copy of a "memory" snapshot is the held machine itself, processes and all; restores
                    // run side by side, so the one whose rename succeeds takes it.
                    let took = match &held {
                        Some(h) if i == 0 => std::fs::rename(h, &dest).is_ok(),
                        _ => false,
                    };
                    match &held {
                        Some(_) if took => {
                            let _ = std::fs::remove_file(dest.join(".fake-held"));
                            let _ = std::fs::remove_file(&ram);
                            for pid in pids(&dest) {
                                unsafe {
                                    libc::kill(-pid, libc::SIGCONT);
                                }
                            }
                        }
                        // Further copies, and copies of a live fork: the disk, and the processes started again.
                        _ if snap.with_extension("mem").exists() => {
                            copy(&snap, &dest)?;
                            respawn(&dest);
                        }
                        _ => copy(&snap, &dest)?,
                    }
                    lives.push(live);
                }
                Ok(json!({"lives": lives}))
            }
            "destroy" => {
                let root = machine(base, p)?;
                if root.join(".fake-held").exists() {
                    return Ok(json!({})); // a "memory" snapshot holds it
                }
                // Stop the machine's processes (each runs in its own process group).
                for pid in pids(&root) {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
                let _ = std::fs::remove_dir_all(&root);
                Ok(json!({}))
            }
            "delete_snapshot" => {
                let _ = std::fs::remove_dir_all(
                    base.join("snapshots")
                        .join(p["snapshot"].as_str().unwrap_or("")),
                );
                Ok(json!({}))
            }
            m => Err((-32601, format!("unknown method: {m}"))),
        }
    }
}
