//! The project: `ooz.toml` (found by walking up from the current directory), `.ooz/` next to it, `.env`, and the
//! resolution of `--model`, `--recipe`, `--harness` and `--with` into what the daemon takes.

use anyhow::{Context, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const FILE: &str = "ooz.toml";
pub const DEFAULT_IMAGE: &str = "python:3.12-slim-bookworm";
pub const DEFAULT_WORKDIR: &str = "/work";
pub const DEFAULT_HARNESS: &str = "mini-swe-agent";

/// A built-in harness preset. A `[harnesses.NAME]` table of the same name in ooz.toml replaces it.
pub struct Preset {
    pub name: &'static str,
    /// The harness table, as in ooz.toml.
    pub harness: &'static str,
    /// Files copied at every session: (path in the machine, content).
    pub files: &'static [(&'static str, &'static str)],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "mini-swe-agent",
        harness: include_str!("presets/mini-swe-agent.toml"),
        files: &[(
            "/opt/ooz/mini-ooz.yaml",
            include_str!("presets/mini-ooz.yaml"),
        )],
    },
    Preset {
        name: "claude-code",
        harness: include_str!("presets/claude-code.toml"),
        files: &[],
    },
    Preset {
        name: "codex",
        harness: include_str!("presets/codex.toml"),
        files: &[(
            "/root/.codex/config.toml",
            include_str!("presets/codex-config.toml"),
        )],
    },
    Preset {
        name: "pi",
        harness: include_str!("presets/pi.toml"),
        files: &[(
            "/root/.pi/agent/models.json",
            include_str!("presets/pi-models.json"),
        )],
    },
    Preset {
        name: "openclaw",
        harness: include_str!("presets/openclaw.toml"),
        files: &[
            (
                "/root/.openclaw/openclaw.json",
                include_str!("presets/openclaw.json"),
            ),
            (
                "/opt/ooz/openclaw-start.sh",
                include_str!("presets/openclaw-start.sh"),
            ),
            (
                "/opt/ooz/openclaw-deliver.mjs",
                include_str!("presets/openclaw-deliver.mjs"),
            ),
            (
                "/opt/ooz/openclaw-wake.mjs",
                include_str!("presets/openclaw-wake.mjs"),
            ),
        ],
    },
    Preset {
        name: "hermes",
        harness: include_str!("presets/hermes.toml"),
        files: &[
            (
                "/opt/ooz/hermes-start.sh",
                include_str!("presets/hermes-start.sh"),
            ),
            (
                "/opt/ooz/hermes-deliver.py",
                include_str!("presets/hermes-deliver.py"),
            ),
            (
                "/opt/ooz/hermes-wake.py",
                include_str!("presets/hermes-wake.py"),
            ),
        ],
    },
];

fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

fn preset_names() -> String {
    PRESETS
        .iter()
        .map(|p| p.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn d_budget() -> f64 {
    0.50
}
fn d_timeout() -> String {
    "30m".into()
}
fn d_calls() -> u64 {
    300
}
fn d_sessions() -> usize {
    64
}
fn d_daemon_listen() -> String {
    "127.0.0.1:7777".into()
}
fn d_proxy_listen() -> String {
    "127.0.0.1:7778".into()
}
fn d_api() -> String {
    "openai-chat".into()
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Secrets file, relative to ooz.toml (default `.env`).
    pub env_file: Option<String>,
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default)]
    pub limits: LimitsCfg,
    #[serde(default)]
    pub daemon: DaemonCfg,
    #[serde(default)]
    pub proxy: ProxyCfg,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderCfg>,
    /// Per-backend settings, passed to the world plugin as they are (`[backends.e2b] cpu = 2`). A few keys are the
    /// daemon's own: `command`, `max_awake` and the plugin pool's limits (`pool_limits`).
    #[serde(default)]
    pub backends: BTreeMap<String, toml::Table>,
    #[serde(default)]
    pub recipes: BTreeMap<String, RecipeCfg>,
    #[serde(default)]
    pub harnesses: BTreeMap<String, HarnessCfg>,
    #[serde(default)]
    pub judges: BTreeMap<String, JudgeCfg>,
    /// USD per 1M tokens by `provider/model` (as in `--model`), for providers whose responses carry no cost.
    #[serde(default)]
    pub prices: BTreeMap<String, ooz_proxy::Price>,
    #[serde(default)]
    pub diff: DiffCfg,
}

/// `[diff]`: what `ooz diff` leaves out besides its built-in list.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DiffCfg {
    /// Patterns like .gitignore's: `*.log` (a name anywhere), `node_modules/` (a directory anywhere), `/work/build`
    /// (a path in the machine).
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    pub backend: Option<String>,
    pub model: Option<String>,
    pub harness: Option<String>,
    pub recipe: Option<String>,
    pub judge: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsCfg {
    #[serde(default = "d_budget")]
    pub budget: f64,
    #[serde(default = "d_timeout")]
    pub timeout: String,
    /// Model calls one session may make (`--calls` overrides); at least 1.
    #[serde(default = "d_calls")]
    pub calls: u64,
    /// How many sessions may run at once in the project (the daemon refuses more: `ooz run`, `ooz fork -n`, an
    /// agent's `ooz-bridge fork`); read by `ooz up`.
    #[serde(default = "d_sessions")]
    pub sessions: usize,
}
impl Default for LimitsCfg {
    fn default() -> Self {
        LimitsCfg {
            budget: d_budget(),
            timeout: d_timeout(),
            calls: d_calls(),
            sessions: d_sessions(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonCfg {
    #[serde(default = "d_daemon_listen")]
    pub listen: String,
    /// How remote machines reach the daemon; else a tunnel.
    pub public_url: Option<String>,
}
impl Default for DaemonCfg {
    fn default() -> Self {
        DaemonCfg {
            listen: d_daemon_listen(),
            public_url: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyCfg {
    #[serde(default = "d_proxy_listen")]
    pub listen: String,
    /// How remote machines reach the proxy (ends in /v1); else a tunnel.
    pub public_url: Option<String>,
    /// The daemon's address when the proxy runs on another host.
    pub daemon_url: Option<String>,
}
impl Default for ProxyCfg {
    fn default() -> Self {
        ProxyCfg {
            listen: d_proxy_listen(),
            public_url: None,
            daemon_url: None,
        }
    }
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ProviderCfg {
    pub url: String,
    #[serde(default)]
    pub key_env: String,
    #[serde(default = "d_api")]
    pub api: String,
    /// Extra request fields, e.g. OpenRouter routing: `params = { provider = { order = ["deepinfra"] } }`.
    #[serde(default)]
    pub params: toml::Table,
}

/// A local file to copy into the machine: `"path"` or `{ path = "…", mode = "755" }`.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
pub enum FileSrc {
    Path(String),
    Full {
        path: String,
        #[serde(default)]
        mode: Option<String>,
    },
}

#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct RecipeCfg {
    pub image: Option<String>,
    pub workdir: Option<String>,
    #[serde(default)]
    pub setup: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub files: BTreeMap<String, FileSrc>,
    /// `false`: the machines of sessions and judges from this world have no internet; they reach only the ooz daemon
    /// and the model proxy. `ooz create` itself keeps it, for the image, `setup` and the harness's install.
    pub internet: Option<bool>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields)]
pub struct HarnessCfg {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub version: String,
    pub api: Option<String>,
    #[serde(default)]
    pub install: String,
    pub command: Option<String>,
    pub workdir: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub files: BTreeMap<String, FileSrc>,
    /// A harness that keeps running: quiet time before its session sleeps with the machine's memory, e.g. "5m".
    pub sleep_after: Option<String>,
    /// A shell command that hands one message to the running harness and prints its answer.
    pub deliver: Option<String>,
    /// A shell command that prints the harness's scheduled jobs, one `TIME [what]` line each, for the alarm.
    pub wake_at: Option<String>,
    /// Give the harness the daemon's MCP endpoint (`OOZ_MCP_URL`).
    pub mcp: Option<bool>,
    /// Where `ooz harness outdated` looks for its newest release: `npm:PACKAGE`, `pypi:PACKAGE` or `github:OWNER/REPO`.
    pub latest: Option<String>,
}

#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct JudgeCfg {
    #[serde(default)]
    pub files: Vec<String>,
    pub command: String,
    pub timeout: Option<String>,
}

/// A file ready to send: where it goes in the machine, its bytes, its mode.
pub struct FileSpec {
    pub path: String,
    pub bytes: Vec<u8>,
    pub mode: Option<String>,
}

pub struct World {
    pub backend: String,
    pub image: String,
    pub workdir: String,
    pub setup: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub files: Vec<FileSpec>,
    pub config: serde_json::Value,
    pub from: String,
    /// False: machines restored from this world have no internet (`[recipes.NAME] internet`, `--no-internet`).
    pub internet: bool,
}

pub struct HarnessSpec {
    pub name: String,
    pub source: String,
    pub version: String,
    pub api: String,
    pub install: String,
    pub command: String,
    pub workdir: Option<String>,
    pub env: BTreeMap<String, String>,
    pub files: Vec<FileSpec>,
    pub sleep_after_s: Option<u64>,
    pub deliver: Option<String>,
    pub wake_at: Option<String>,
    pub mcp: bool,
}

pub struct JudgeSpec {
    pub name: String,
    pub source: String,
    pub files: Vec<(String, Vec<u8>)>,
    pub command: String,
    pub timeout_s: u64,
}

pub struct Project {
    pub root: PathBuf,
    pub store: PathBuf,
    pub cfg: Config,
    /// Values from the env file (the process environment wins where both exist).
    pub env: HashMap<String, String>,
}

/// A spec argument is a file when it looks like a path; otherwise a name.
fn is_path(s: &str) -> bool {
    s.ends_with(".toml") || s.contains('/') || s.contains('\\')
}

fn load_toml<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    toml::from_str(&text).map_err(|e| failure!(Invalid, "{}: {e}", path.display()))
}

fn read_file(base: &Path, src: &FileSrc, machine_path: &str) -> Result<FileSpec> {
    let (p, mode) = match src {
        FileSrc::Path(p) => (p.as_str(), None),
        FileSrc::Full { path, mode } => (path.as_str(), mode.clone()),
    };
    let full = base.join(p);
    let bytes = std::fs::read(&full)
        .with_context(|| format!("cannot read {} (for {machine_path})", full.display()))?;
    // An executable stays executable, like `docker cp` and `cp -p`.
    let mode = mode.or_else(|| {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&full).ok()?.permissions().mode() & 0o777;
        (m & 0o111 != 0).then(|| format!("{m:o}"))
    });
    Ok(FileSpec {
        path: machine_path.to_string(),
        bytes,
        mode,
    })
}

/// A `--file LOCAL:PATH` value (`create`, `run`, `fork`): LOCAL relative to the current directory.
pub fn local_file(spec: &str) -> Result<FileSpec> {
    let (local, machine_path) = spec
        .split_once(':')
        .ok_or_else(|| failure!(Invalid, "--file wants LOCAL:PATH, got {spec:?}"))?;
    read_file(
        &std::env::current_dir()?,
        &FileSrc::Path(local.into()),
        machine_path,
    )
}

/// A built-in preset completed by an `ooz.toml` table of the same name: what the table gives wins; env merges (the
/// table's values win). Files are merged by the caller, which reads them.
fn merge_harness(base: HarnessCfg, over: HarnessCfg) -> HarnessCfg {
    let text = |o: String, b: String| if o.is_empty() { b } else { o };
    let mut env = base.env;
    env.extend(over.env);
    HarnessCfg {
        source: text(over.source, base.source),
        version: text(over.version, base.version),
        api: over.api.or(base.api),
        install: text(over.install, base.install),
        command: over.command.or(base.command),
        workdir: over.workdir.or(base.workdir),
        env,
        files: BTreeMap::new(),
        sleep_after: over.sleep_after.or(base.sleep_after),
        deliver: over.deliver.or(base.deliver),
        wake_at: over.wake_at.or(base.wake_at),
        mcp: over.mcp.or(base.mcp),
        latest: over.latest.or(base.latest),
    }
}

/// Parse `30m`, `90s`, `1h`, `1h30m` or a plain number of seconds.
pub fn parse_duration(s: &str) -> Result<u64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Ok(n);
    }
    let (mut total, mut num) = (0u64, String::new());
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num
            .parse()
            .map_err(|_| failure!(Invalid, "bad duration {s:?} (use 90s, 30m, 1h)"))?;
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => fail!(Invalid, "bad duration {s:?} (use 90s, 30m, 1h)"),
        };
        num.clear();
    }
    if !num.is_empty() {
        fail!(
            Invalid,
            "bad duration {s:?}: a number needs a unit (s, m, h)"
        );
    }
    Ok(total)
}

/// The limits of a backend's plugin pool, from the daemon's own keys in its `[backends.NAME]` table
/// (`plugin_processes`, `plugin_idle`, `parallel_starts`; `ooz help backends`, "Plugin processes and machine
/// starts"): the defaults where the table does not say. A count that is not a whole number of 1 or more, or a
/// `plugin_idle` that is not a duration above zero (in the form of `[limits] timeout`), is refused.
fn pool_limits(file: &Path, name: &str, table: &toml::Table) -> Result<ooz_daemon::PoolLimits> {
    let count = |key: &str, what: &str| -> Result<Option<usize>> {
        match table.get(key) {
            None => Ok(None),
            Some(toml::Value::Integer(n)) if *n >= 1 => {
                Ok(Some(usize::try_from(*n).unwrap_or(usize::MAX)))
            }
            Some(v) => fail!(
                Invalid,
                "{}: [backends.{name}] {key} must be a whole number, at least 1 ({what}), not {v}\n\
                 → ooz help backends",
                file.display()
            ),
        }
    };
    let mut limits = ooz_daemon::PoolLimits::default();
    if let Some(n) = count(
        "plugin_processes",
        "how many plugin processes of the backend may be alive at once",
    )? {
        limits.processes = n;
    }
    limits.parallel_starts = count(
        "parallel_starts",
        "how many machine starts may be in flight at once",
    )?;
    if let Some(v) = table.get("plugin_idle") {
        let secs = v
            .as_str()
            .and_then(|s| parse_duration(s).ok())
            .filter(|secs| *secs > 0);
        let Some(secs) = secs else {
            fail!(
                Invalid,
                "{}: [backends.{name}] plugin_idle must be a duration above zero, in quotes: \"90s\", \"30m\", \
                 \"1h\" (how long a plugin process nobody uses is kept), not {v}\n→ ooz help backends",
                file.display()
            );
        };
        limits.idle = std::time::Duration::from_secs(secs);
    }
    Ok(limits)
}

/// Built-in providers: name, OpenAI-compatible base URL, key variable in `.env` ("" = none, local servers).
/// `[providers.NAME]` in ooz.toml adds others or replaces one. URLs from the providers' docs (checked 2026-11-23).
pub const BUILTIN_PROVIDERS: &[(&str, &str, &str)] = &[
    (
        "openrouter",
        "https://openrouter.ai/api/v1",
        "OPENROUTER_API_KEY",
    ),
    ("openai", "https://api.openai.com/v1", "OPENAI_API_KEY"),
    (
        "anthropic",
        "https://api.anthropic.com/v1",
        "ANTHROPIC_API_KEY",
    ),
    (
        "together",
        "https://api.together.xyz/v1",
        "TOGETHER_API_KEY",
    ),
    ("hf", "https://router.huggingface.co/v1", "HF_TOKEN"),
    ("deepseek", "https://api.deepseek.com", "DEEPSEEK_API_KEY"),
    (
        "deepinfra",
        "https://api.deepinfra.com/v1/openai",
        "DEEPINFRA_API_KEY",
    ),
    (
        "fireworks",
        "https://api.fireworks.ai/inference/v1",
        "FIREWORKS_API_KEY",
    ),
    ("chutes", "https://llm.chutes.ai/v1", "CHUTES_API_KEY"),
    ("groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
    ("cerebras", "https://api.cerebras.ai/v1", "CEREBRAS_API_KEY"),
    ("moonshot", "https://api.moonshot.ai/v1", "MOONSHOT_API_KEY"),
    ("zai", "https://api.z.ai/api/paas/v4", "ZAI_API_KEY"),
    (
        "gemini",
        "https://generativelanguage.googleapis.com/v1beta/openai",
        "GEMINI_API_KEY",
    ),
    ("xai", "https://api.x.ai/v1", "XAI_API_KEY"),
    ("ollama", "http://localhost:11434/v1", ""),
    ("vllm", "http://localhost:8000/v1", ""),
    ("llamacpp", "http://localhost:8080/v1", ""),
    ("lmstudio", "http://localhost:1234/v1", ""),
];

/// The variables in `.env` each built-in backend needs (the "needs" column of `ooz help backends`; a docs test keeps
/// the two the same).
pub const BACKEND_KEYS: &[(&str, &[&str])] = &[
    ("docker", &[]),
    ("e2b", &["E2B_API_KEY"]),
    ("daytona", &["DAYTONA_API_KEY"]),
    ("modal", &["MODAL_TOKEN_ID", "MODAL_TOKEN_SECRET"]),
    (
        "vercel",
        &["VERCEL_TOKEN", "VERCEL_TEAM_ID", "VERCEL_PROJECT_ID"],
    ),
    ("blaxel", &["BL_API_KEY", "BL_WORKSPACE"]),
    ("freestyle", &["FREESTYLE_API_KEY"]),
    ("morph", &["MORPH_API_KEY"]),
    ("instabox", &["INSTABOX_API_KEY"]),
    ("boat", &["BOAT_API_KEY"]),
    ("podman", &[]),
    ("cube", &[]),
];

/// `.env.example` for a new project (`ooz init`): first the keys its defaults need, to fill in, then every other
/// built-in provider's and backend's key, commented out. Returns the text and the keys to fill in.
pub fn env_example(provider: &str, backend: &str) -> (String, Vec<String>) {
    let line = |k: &str, why: &str| format!("{:<28}# {why}\n", format!("{k}="));
    let provider_key = BUILTIN_PROVIDERS
        .iter()
        .find(|(n, _, _)| *n == provider)
        .map(|(_, _, k)| *k)
        .filter(|k| !k.is_empty());
    let backend_keys: &[&str] = BACKEND_KEYS
        .iter()
        .find(|(n, _)| *n == backend)
        .map_or(&[], |(_, k)| k);
    let mut need = Vec::new();
    let mut out = String::from(
        "# Copy to .env next to ooz.toml and fill in (`cp .env.example .env`). .env holds the secrets: never commit it.\n\
         # `ooz up` reads it and never sends it to a machine; `ooz provider ls` shows which keys it finds.\n\n\
         # What this project's defaults need ([defaults] in ooz.toml):\n",
    );
    if let Some(k) = provider_key {
        out += &line(k, &format!("model provider {provider}"));
        need.push(k.to_string());
    }
    for k in backend_keys {
        out += &line(k, &format!("backend {backend}"));
        need.push(k.to_string());
    }
    if need.is_empty() {
        out += "# nothing: a local model and a local backend\n";
    }
    out += "\n# Other model providers, for --model PROVIDER/NAME (`ooz provider ls`):\n";
    for (n, _, k) in BUILTIN_PROVIDERS {
        if !k.is_empty() && *n != provider {
            out += &format!("# {k}=\n");
        }
    }
    out += "\n# Other backends, for --backend NAME (`ooz help backends`):\n";
    for (n, keys) in BACKEND_KEYS {
        if *n != backend {
            for k in *keys {
                out += &format!("# {k}=\n");
            }
        }
    }
    (out, need)
}

pub fn builtin_provider(name: &str) -> Option<ProviderCfg> {
    let (_, url, key) = BUILTIN_PROVIDERS.iter().find(|(n, _, _)| *n == name)?;
    Some(ProviderCfg {
        url: (*url).into(),
        key_env: (*key).into(),
        // Anthropic through its own Messages API: prompt caching, thinking, the real Claude (its OpenAI-compatible
        // endpoint is "not considered a long-term or production-ready solution", Anthropic's docs).
        api: if name == "anthropic" {
            "anthropic-messages".into()
        } else {
            d_api()
        },
        params: toml::Table::new(),
    })
}

/// Whether a provider's responses carry the cost of each call (so the budget needs no prices): OpenRouter's
/// `usage.cost` (also Hugging Face's router), DeepInfra's `usage.estimated_cost`, xAI's `usage.cost_in_usd_ticks`.
/// Local servers cost nothing.
pub fn cost_source(url: &str) -> &'static str {
    if [
        "openrouter.ai",
        "api.x.ai",
        "api.deepinfra.com",
        "router.huggingface.co",
    ]
    .iter()
    .any(|h| url.contains(h))
    {
        "reported"
    } else if url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1") {
        "free"
    } else {
        "none"
    }
}

/// `provider/model` of a route when nothing tells the proxy what its calls cost (no cost in the answers, no
/// `[prices]` entry, not a local server): its sessions would have no working budget.
pub fn unpriced(p: &Project, route: &serde_json::Value) -> Option<String> {
    let (provider, name, url) = (
        route["provider"].as_str().unwrap_or(""),
        route["name"].as_str().unwrap_or(""),
        route["url"].as_str().unwrap_or(""),
    );
    let spec = format!("{provider}/{name}");
    (cost_source(url) == "none" && !p.cfg.prices.contains_key(&spec)).then_some(spec)
}

/// What to do about a model without a cost: add its price, or run with --no-budget.
fn price_hint(spec: &str) -> String {
    format!(
        "Add its price to {FILE} (USD per 1M tokens, from the provider's price page):\n\
         \n  [prices]\n  \"{spec}\" = {{ input = 0.15, output = 0.60 }}\n\n\
         or start sessions with --no-budget if an unenforced budget is fine: then only the call limit (--calls, \
         300 by default) and --timeout stop them.\n→ ooz help providers"
    )
}

/// The refusal `run` and `fork` give when the budget could not work.
pub fn no_budget_error(spec: &str, budget: f64) -> String {
    let provider = spec.split('/').next().unwrap_or(spec);
    format!(
        "no budget: {provider} does not report what a call costs and {FILE} has no price for {spec}, so the \
         ${budget:.2} budget could not stop the session.\n{}",
        price_hint(spec)
    )
}

/// The warning `create` prints: the node is made, but its sessions will need a price or --no-budget.
pub fn unpriced_warning(p: &Project, route: &serde_json::Value) -> Option<String> {
    let spec = unpriced(p, route)?;
    let provider = spec.split('/').next().unwrap_or(&spec).to_string();
    Some(format!(
        "warning: {provider} does not report what a call costs and {FILE} has no price for {spec}: sessions \
         from this node will refuse to start without one.\n{}",
        price_hint(&spec)
    ))
}

/// The proxy's runtime values from the project: keys from the env file, prices.
pub fn proxy_runtime(p: &Project) -> ooz_proxy::Runtime {
    ooz_proxy::Runtime {
        env: p.env.clone(),
        prices: p.cfg.prices.iter().map(|(k, v)| (k.clone(), *v)).collect(),
    }
}

/// One row of `ooz provider ls`.
pub struct ProviderInfo {
    pub name: String,
    pub cfg: ProviderCfg,
    /// built in, ooz.toml, or ooz.toml replacing a built-in one
    pub source: &'static str,
}

impl Project {
    /// Find ooz.toml in `start` or a parent directory.
    pub fn find(start: &Path) -> Result<Project> {
        let mut dir = start
            .canonicalize()
            .with_context(|| format!("no such directory {}", start.display()))?;
        loop {
            if dir.join(FILE).is_file() {
                return Project::load(&dir);
            }
            if !dir.pop() {
                fail!(
                    NotConfigured,
                    "no {FILE} in {} or any parent directory; run `ooz init` to create one\n→ ooz help ooz.toml",
                    start.display()
                );
            }
        }
    }

    pub fn load(root: &Path) -> Result<Project> {
        let cfg: Config = load_toml(&root.join(FILE))?;
        if cfg.limits.sessions == 0 {
            fail!(
                Invalid,
                "{}: [limits] sessions must be at least 1 (how many sessions may run at once)\n→ ooz help ooz.toml",
                root.join(FILE).display()
            );
        }
        if cfg.limits.calls == 0 {
            fail!(
                Invalid,
                "{}: [limits] calls must be at least 1 (model calls one session may make)\n→ ooz help ooz.toml",
                root.join(FILE).display()
            );
        }
        for (name, table) in &cfg.backends {
            pool_limits(&root.join(FILE), name, table)?;
        }
        let env_path = root.join(cfg.env_file.as_deref().unwrap_or(".env"));
        let env = ooz_types::local::read_dotenv(&env_path);
        Ok(Project {
            root: root.to_path_buf(),
            store: root.join(".ooz"),
            cfg,
            env,
        })
    }

    pub fn local_url(listen: &str) -> String {
        let l = listen
            .replace("0.0.0.0", "127.0.0.1")
            .replace("[::]", "127.0.0.1");
        format!("http://{l}")
    }

    /// Where the CLI and a local proxy reach the daemon (`OOZ_URL` overrides).
    pub fn daemon_url(&self) -> String {
        std::env::var("OOZ_URL")
            .ok()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| Project::local_url(&self.cfg.daemon.listen))
    }

    pub fn proxy_url(&self) -> String {
        Project::local_url(&self.cfg.proxy.listen)
    }

    pub fn project_key(&self) -> Result<String> {
        std::env::var("OOZ_KEY")
            .ok()
            .filter(|k| !k.is_empty())
            .or_else(|| ooz_types::local::read_key(&self.store, "project"))
            .ok_or_else(|| {
                failure!(
                    NotConfigured,
                    "no project key in {}/keys; start the daemon once with `ooz up`\n→ ooz help up",
                    self.store.display()
                )
            })
    }

    pub fn backend(&self, flag: Option<&str>) -> String {
        flag.map(String::from)
            .or_else(|| self.cfg.defaults.backend.clone())
            .unwrap_or_else(|| "docker".into())
    }

    /// `provider/name` → model route (url, key variable, name sent upstream).
    pub fn model_route(&self, spec: Option<&str>) -> Result<serde_json::Value> {
        let spec = spec
            .map(String::from)
            .or_else(|| self.cfg.defaults.model.clone())
            .ok_or_else(|| {
                failure!(
                    NotConfigured,
                    "no model: pass --model provider/name or set defaults.model in {FILE}\n→ ooz help providers"
                )
            })?;
        let (provider, name) = spec
            .split_once('/')
            .filter(|(p, n)| !p.is_empty() && !n.is_empty())
            .ok_or_else(|| failure!(Invalid, "model {spec:?} must be provider/name, e.g. openrouter/deepseek/deepseek-v4.1-flash-1017\n→ ooz help providers"))?;
        let p = self
            .cfg
            .providers
            .get(provider)
            .cloned()
            .or_else(|| builtin_provider(provider))
            .ok_or_else(|| {
                let names: Vec<&str> = BUILTIN_PROVIDERS.iter().map(|(n, _, _)| *n).collect();
                failure!(
                    NotFound,
                    "unknown provider {provider:?}: built in are {}; \
                 add [providers.{provider}] with url and key_env to {FILE}\n→ ooz help providers",
                    names.join(", ")
                )
            })?;
        Ok(serde_json::json!({
            "provider": provider, "api": p.api, "url": p.url, "name": name, "key_env": p.key_env,
            "params": serde_json::to_value(&p.params)?,
        }))
    }

    /// Built-in providers, then the ones ooz.toml adds; a table with a built-in name replaces it.
    pub fn providers(&self) -> Vec<ProviderInfo> {
        let mut out: Vec<ProviderInfo> = BUILTIN_PROVIDERS
            .iter()
            .map(|(n, _, _)| match self.cfg.providers.get(*n) {
                Some(c) => ProviderInfo {
                    name: n.to_string(),
                    cfg: c.clone(),
                    source: "ooz.toml (replaces built in)",
                },
                None => ProviderInfo {
                    name: n.to_string(),
                    cfg: builtin_provider(n).expect("built in"),
                    source: "built in",
                },
            })
            .collect();
        for (n, c) in &self.cfg.providers {
            if builtin_provider(n).is_none() {
                out.push(ProviderInfo {
                    name: n.clone(),
                    cfg: c.clone(),
                    source: "ooz.toml",
                });
            }
        }
        out
    }

    /// The world for `create`: a named or file recipe, the default recipe, or (when world flags are given without
    /// `--recipe`) only the flags. Flags change what the recipe says: image and workdir replace, setup and files add.
    #[allow(clippy::too_many_arguments)]
    pub fn world(
        &self,
        backend: Option<&str>,
        recipe: Option<&str>,
        image: Option<&str>,
        setup: &[String],
        files: &[String],
        workdir: Option<&str>,
        no_internet: bool,
    ) -> Result<World> {
        // `--no-internet` alone still means the default recipe, without internet.
        let flags = image.is_some() || !setup.is_empty() || !files.is_empty() || workdir.is_some();
        let name = recipe.map(String::from).or_else(|| {
            if flags {
                None
            } else {
                self.cfg.defaults.recipe.clone()
            }
        });
        let (mut r, base, from) = match name.as_deref() {
            None => (
                RecipeCfg::default(),
                std::env::current_dir()?,
                "flags".to_string(),
            ),
            Some(n) if is_path(n) => {
                let p = PathBuf::from(n);
                let base = p.parent().map(Path::to_path_buf).unwrap_or_default();
                (load_toml::<RecipeCfg>(&p)?, base, n.to_string())
            }
            Some(n) => (
                self.cfg.recipes.get(n).cloned().ok_or_else(|| {
                    failure!(NotFound, "no recipe {n:?}: add [recipes.{n}] to {FILE} or pass a .toml file\n→ ooz help recipes")
                })?,
                self.root.clone(),
                format!("recipes.{n}"),
            ),
        };
        if let Some(i) = image {
            r.image = Some(i.into());
        }
        if let Some(w) = workdir {
            r.workdir = Some(w.into());
        }
        r.setup.extend(setup.iter().cloned());
        let mut out_files = Vec::new();
        for (mp, src) in &r.files {
            out_files.push(read_file(&base, src, mp)?);
        }
        for f in files {
            out_files.push(local_file(f)?);
        }
        let backend = self.backend(backend);
        let config = self.backend_config(&backend)?;
        Ok(World {
            backend,
            image: r.image.unwrap_or_else(|| DEFAULT_IMAGE.into()),
            workdir: r.workdir.unwrap_or_else(|| DEFAULT_WORKDIR.into()),
            setup: r.setup,
            env: r.env,
            files: out_files,
            config,
            from,
            internet: !no_internet && r.internet.unwrap_or(true),
        })
    }

    /// A backend's `[backends.NAME]` table as its plugin gets it: in the recipe of `create`, as `config` of `restore`.
    pub fn backend_config(&self, backend: &str) -> Result<serde_json::Value> {
        Ok(self
            .cfg
            .backends
            .get(backend)
            .map(serde_json::to_value)
            .transpose()?
            .unwrap_or_else(|| serde_json::json!({})))
    }

    /// Every `[backends.NAME]` table, for the daemon's `restore` calls.
    pub fn backend_configs(&self) -> Result<HashMap<String, serde_json::Value>> {
        self.cfg
            .backends
            .keys()
            .map(|b| Ok((b.clone(), self.backend_config(b)?)))
            .collect()
    }

    /// The limits of each backend's plugin pool (`pool_limits` of its `[backends.NAME]` table), for the daemon; a
    /// backend without a table gets the defaults there.
    pub fn plugin_limits(&self) -> Result<HashMap<String, ooz_daemon::PoolLimits>> {
        self.cfg
            .backends
            .iter()
            .map(|(b, table)| Ok((b.clone(), pool_limits(&self.root.join(FILE), b, table)?)))
            .collect()
    }

    /// `ooz harness ls`: the built-in harnesses and those in ooz.toml.
    pub fn harness_rows(&self) -> Result<Vec<serde_json::Value>> {
        let default = self
            .cfg
            .defaults
            .harness
            .clone()
            .unwrap_or_else(|| DEFAULT_HARNESS.into());
        let row = |name: &str, source: &str, h: &HarnessCfg| {
            serde_json::json!({
                "name": name, "source": source, "version": h.version,
                "kind": if h.deliver.is_some() || h.sleep_after.is_some() { "keeps running" } else { "one-shot" },
                "api": h.api.clone().unwrap_or_else(|| "openai-chat".into()),
                "latest": h.latest,
                "default": name == default,
            })
        };
        let mut rows = Vec::new();
        for pr in PRESETS {
            let mut h: HarnessCfg = toml::from_str(pr.harness).expect("built-in preset parses");
            let source = match self.cfg.harnesses.get(pr.name) {
                Some(over) => {
                    h = merge_harness(h, over.clone());
                    "built in + ooz.toml"
                }
                None => "built in",
            };
            rows.push(row(pr.name, source, &h));
        }
        for (name, h) in &self.cfg.harnesses {
            if preset(name).is_none() {
                rows.push(row(name, "ooz.toml", h));
            }
        }
        Ok(rows)
    }

    /// The harness for `create` / `fork --harness`: built-in preset, `[harnesses.NAME]`, a file, or only
    /// `--install` / `--command`.
    pub fn harness(
        &self,
        name: Option<&str>,
        install: Option<&str>,
        command: Option<&str>,
        use_default: bool,
    ) -> Result<HarnessSpec> {
        let flags = install.is_some() || command.is_some();
        let name = name.map(String::from).or_else(|| {
            if flags || !use_default {
                None
            } else {
                Some(
                    self.cfg
                        .defaults
                        .harness
                        .clone()
                        .unwrap_or_else(|| DEFAULT_HARNESS.into()),
                )
            }
        });
        // `NAME@VERSION`, like an image tag: the harness NAME with another version (its install reads it as
        // OOZ_HARNESS_VERSION).
        let (name, tag) = match name {
            Some(n) if !is_path(&n) && n.contains('@') => {
                let (base, v) = n.split_once('@').expect("checked");
                (Some(base.to_string()), Some(v.to_string()))
            }
            other => (other, None),
        };
        let (mut h, files, label) = match name.as_deref() {
            None => (HarnessCfg::default(), Vec::new(), "flags".to_string()),
            Some(n) if preset(n).is_some() => {
                let pr = preset(n).expect("checked");
                let mut h: HarnessCfg = toml::from_str(pr.harness).expect("built-in preset parses");
                let mut files: Vec<FileSpec> = pr
                    .files
                    .iter()
                    .map(|(path, text)| FileSpec {
                        path: (*path).into(),
                        bytes: text.as_bytes().to_vec(),
                        mode: None,
                    })
                    .collect();
                // A [harnesses.NAME] table with a built-in's name completes it, like compose.override.yaml: the keys
                // it gives win, env and files merge.
                if let Some(over) = self.cfg.harnesses.get(n) {
                    for (mp, src) in &over.files {
                        let f = read_file(&self.root, src, mp)?;
                        files.retain(|x| x.path != f.path);
                        files.push(f);
                    }
                    h = merge_harness(h, over.clone());
                }
                (
                    HarnessCfg {
                        files: BTreeMap::new(),
                        ..h
                    },
                    files,
                    pr.name.to_string(),
                )
            }
            Some(n) if is_path(n) => {
                let p = PathBuf::from(n);
                let base = p.parent().map(Path::to_path_buf).unwrap_or_default();
                let h: HarnessCfg = load_toml(&p)?;
                let files = h
                    .files
                    .iter()
                    .map(|(mp, src)| read_file(&base, src, mp))
                    .collect::<Result<Vec<_>>>()?;
                (h, files, n.to_string())
            }
            Some(n) => {
                let h = self.cfg.harnesses.get(n).cloned().ok_or_else(|| {
                    failure!(NotFound, "no harness {n:?}: built in are {}; add [harnesses.{n}] to {FILE} or pass a .toml file\n→ ooz help harnesses", preset_names())
                })?;
                let files = h
                    .files
                    .iter()
                    .map(|(mp, src)| read_file(&self.root, src, mp))
                    .collect::<Result<Vec<_>>>()?;
                (h, files, n.to_string())
            }
        };
        let command = command
            .map(String::from)
            .or(h.command.clone())
            .ok_or_else(|| {
                failure!(
                    Invalid,
                    "harness {label} has no command\n→ ooz help harnesses"
                )
            })?;
        if let Some(v) = tag {
            h.version = v;
        }
        if !h
            .version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
        {
            fail!(
                Invalid,
                "harness {label}: version {:?} has characters other than letters, digits, . _ + -\n→ ooz help harnesses",
                h.version
            );
        }
        for k in h.env.keys() {
            if k.starts_with("OOZ_") {
                fail!(
                    Invalid,
                    "{k} in harness {label}: OOZ_* variables are set by the daemon\n→ ooz help variables"
                );
            }
        }
        let sleep_after_s = h.sleep_after.as_deref().map(parse_duration).transpose()?;
        Ok(HarnessSpec {
            sleep_after_s,
            deliver: h.deliver.filter(|d| !d.trim().is_empty()),
            wake_at: h.wake_at.filter(|d| !d.trim().is_empty()),
            mcp: h.mcp.unwrap_or(false),
            name: label,
            source: h.source,
            version: h.version,
            api: h.api.unwrap_or_else(d_api),
            install: install.map(String::from).unwrap_or(h.install),
            command,
            workdir: h.workdir,
            env: h.env,
            files,
        })
    }

    pub fn judge(&self, with: Option<&str>) -> Result<JudgeSpec> {
        let name = with
            .map(String::from)
            .or_else(|| self.cfg.defaults.judge.clone())
            .ok_or_else(|| {
                failure!(
                    NotConfigured,
                    "no judge: pass --with NAME|FILE or set defaults.judge in {FILE}\n→ ooz help judges"
                )
            })?;
        let (j, base, label) = if is_path(&name) {
            let p = PathBuf::from(&name);
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("judge")
                .to_string();
            (
                load_toml::<JudgeCfg>(&p)?,
                p.parent().map(Path::to_path_buf).unwrap_or_default(),
                stem,
            )
        } else {
            let j = self.cfg.judges.get(&name).cloned().ok_or_else(|| {
                failure!(
                    NotFound,
                    "no judge {name:?}: add [judges.{name}] to {FILE}\n→ ooz help judges"
                )
            })?;
            (j, self.root.clone(), name.clone())
        };
        let mut files = Vec::new();
        for f in &j.files {
            let full = base.join(f);
            let bytes = std::fs::read(&full)
                .with_context(|| format!("cannot read judge file {}", full.display()))?;
            let fname = Path::new(f)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(f)
                .to_string();
            files.push((fname, bytes));
        }
        Ok(JudgeSpec {
            name: label,
            source: name,
            files,
            command: j.command,
            timeout_s: j
                .timeout
                .as_deref()
                .map(parse_duration)
                .transpose()?
                .unwrap_or(600),
        })
    }

    /// Session limits: flags over `[limits]`.
    pub fn limits(
        &self,
        budget: Option<f64>,
        timeout: Option<&str>,
        calls: Option<u64>,
        no_budget: bool,
    ) -> Result<serde_json::Value> {
        let timeout_s = parse_duration(timeout.unwrap_or(&self.cfg.limits.timeout))?;
        let mut l = serde_json::json!({
            "budget": budget.unwrap_or(self.cfg.limits.budget), "timeout_s": timeout_s,
            "calls": calls.unwrap_or(self.cfg.limits.calls),
        });
        if no_budget {
            l["no_budget"] = serde_json::json!(true);
        }
        Ok(l)
    }
}

/// The ooz.toml `ooz init` writes: every default spelled out, so the file doubles as documentation.
/// What `ooz init --backend cube` puts into ooz.toml: the one built-in backend whose table must be filled in before
/// the first machine (the address of the cluster).
pub const INIT_CUBE: &str = r#"[backends.cube]                                       # CubeSandbox on servers of your own; `ooz help backends`
api_url = "http://203.0.113.5:3000"                   # CubeAPI on the cluster's control node: put yours here
# cpu = 1                                             # the size of new machines
# memory_mb = 2048
# disk_gb = 4
# node = "203.0.113.7"                                # the cluster node new machines are built on; else the least busy
"#;

pub const INIT_TOML: &str = r#"# ooz project. `ooz up` starts the daemon and the model proxy; secrets go in .env next to this file.
# Every value below is the default; delete what you do not change.

[defaults]
backend = "docker"                                    # where machines run; `ooz backend ls` lists them
model = "openrouter/deepseek/deepseek-v4.1-flash-1017" # provider/name; `ooz provider ls` lists the built-in providers
harness = "mini-swe-agent"                            # built-in harness, or a [harnesses.NAME] below
# recipe = "NAME"                                     # a [recipes.NAME] below; without it: image python:3.12-slim-bookworm
# judge = "NAME"                                      # a [judges.NAME] below

[limits]                                              # per session; `ooz run --budget/--timeout/--calls` override
budget = 0.50                                         # USD of model calls
timeout = "30m"
calls = 300                                           # model calls
sessions = 64                                        # running at once in this project (run, fork -n, agents' forks)

[daemon]
listen = "127.0.0.1:7777"
# public_url = "https://…"                            # how remote machines reach the daemon; else `ooz up` opens a tunnel

[proxy]
listen = "127.0.0.1:7778"
# public_url = "https://…/v1"                         # how remote machines reach the proxy; else a tunnel

# [providers.local]                                   # any OpenAI-compatible endpoint; then --model local/<name>
# url = "http://127.0.0.1:8080/v1"
# key_env = "LOCAL_LLM_KEY"                           # variable in .env holding its key

# [backends.e2b]                                      # passed to the e2b world plugin as it is
# cpu = 2
# memory_mb = 4096
# plugin_processes = 32                               # any backend, read by the daemon: plugin processes alive at once
# plugin_idle = "60s"                                 # a plugin process not used this long is ended
# parallel_starts = 8                                 # machine starts in flight at once (default: the plugin's own, else 8)

# [recipes.NAME]                                      # the machine: like a Dockerfile
# image = "python:3.12-slim-bookworm"
# workdir = "/work"
# setup = ["apt-get update && apt-get install -y git"]   # run once while building, as root
# files = { "/work/TASK.md" = "TASK.md" }               # machine path = local file
# internet = false                                    # sessions and judges reach only ooz (the daemon, the model proxy); create keeps the internet

# [harnesses.NAME]                                    # the agent program
# install = "pip install my-agent"                    # once, at the end of create
# command = "my-agent --task \"$OOZ_TASK\""             # every session
# env = { MY_SETTING = "1" }
# files = { "/opt/ooz/config.yaml" = "config.yaml" }  # ${OOZ_…} inside is filled per session

# [prices]                                            # USD per 1M tokens, for providers that do not report cost
# "deepinfra/deepseek-ai/DeepSeek-V4-Flash" = { input = 0.09, output = 0.18 }

# [judges.NAME]                                       # scores a node, no AI
# files = ["judge/tests.sh"]                          # copied to /judge/ in a fresh copy of the machine
# command = "sh /judge/tests.sh"                      # last stdout line: {"score": 0..1, ...}
# timeout = "10m"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        Project {
            root: PathBuf::from("/nonexistent"),
            store: PathBuf::from("/nonexistent/.ooz"),
            cfg: Config::default(),
            env: HashMap::new(),
        }
    }

    fn err<T>(r: Result<T>) -> String {
        match r {
            Ok(_) => panic!("expected an error"),
            Err(e) => format!("{e:#}"),
        }
    }

    /// A table named like a built-in preset completes it: given keys win, env merges, the preset's files stay.
    #[test]
    fn a_table_completes_a_built_in_preset() {
        let mut p = project();
        p.cfg = toml::from_str(
            r#"
[harnesses.hermes]
env = { HERMES_YOLO_MODE = "" }
sleep_after = "10m"
"#,
        )
        .unwrap();
        let h = p.harness(Some("hermes"), None, None, true).unwrap();
        assert_eq!(h.name, "hermes");
        assert_eq!(
            h.command, "sh /opt/ooz/hermes-start.sh",
            "the preset's command"
        );
        assert!(h.install.contains("install.sh"), "the preset's install");
        assert!(
            h.deliver
                .as_deref()
                .is_some_and(|d| d.contains("hermes-deliver.py"))
        );
        assert_eq!(h.sleep_after_s, Some(600), "the table's value wins");
        assert_eq!(
            h.env.get("HERMES_YOLO_MODE").map(String::as_str),
            Some(""),
            "the table's value wins"
        );
        assert_eq!(
            h.env.get("HERMES_TIMEZONE").map(String::as_str),
            Some("UTC"),
            "env merges"
        );
        let paths: Vec<&str> = h.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/opt/ooz/hermes-start.sh",
                "/opt/ooz/hermes-deliver.py",
                "/opt/ooz/hermes-wake.py"
            ]
        );
    }

    /// The plugin pool's limits come from the daemon's own keys in `[backends.NAME]`; what a table does not say is
    /// the default, and `plugin_idle` is read like `[limits] timeout`.
    #[test]
    fn pool_limits_come_from_the_backend_table() {
        let dir = std::env::temp_dir().join(format!("ooz-pool-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE),
            r#"
[backends.e2b]
cpu = 2
plugin_processes = 100
plugin_idle = "1m30s"
parallel_starts = 50

[backends.docker]
plugin_idle = "45"

[backends.mine]
command = "python3 mine.py"
"#,
        )
        .unwrap();
        let limits = Project::load(&dir).unwrap().plugin_limits().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            limits["e2b"],
            ooz_daemon::PoolLimits {
                processes: 100,
                idle: std::time::Duration::from_secs(90),
                parallel_starts: Some(50),
            }
        );
        assert_eq!(
            limits["docker"],
            ooz_daemon::PoolLimits {
                processes: 32,
                idle: std::time::Duration::from_secs(45),
                parallel_starts: None,
            },
            "a plain number is seconds, as in [limits] timeout; the rest are the defaults"
        );
        assert_eq!(limits["mine"], ooz_daemon::PoolLimits::default());
        assert_eq!(
            ooz_daemon::PoolLimits::default(),
            ooz_daemon::PoolLimits {
                processes: 32,
                idle: std::time::Duration::from_secs(60),
                parallel_starts: None,
            }
        );
    }

    /// A bad limit of the plugin pool is refused when ooz.toml is loaded, with the key and the help topic to read.
    #[test]
    fn bad_pool_limits_are_refused_at_load() {
        let dir = std::env::temp_dir().join(format!("ooz-pool-limits-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (key, value) in [
            ("plugin_processes", "0"),
            ("plugin_processes", "-1"),
            ("plugin_processes", "1.5"),
            ("plugin_processes", "\"8\""),
            ("parallel_starts", "0"),
            ("parallel_starts", "-3"),
            ("parallel_starts", "true"),
            ("plugin_idle", "\"0s\""),
            ("plugin_idle", "\"0\""),
            ("plugin_idle", "\"-5s\""),
            ("plugin_idle", "\"soon\""),
            ("plugin_idle", "\"\""),
            ("plugin_idle", "60"),
        ] {
            std::fs::write(dir.join(FILE), format!("[backends.e2b]\n{key} = {value}\n")).unwrap();
            let e = match Project::load(&dir) {
                Ok(_) => panic!("{key} = {value} should be refused"),
                Err(e) => e,
            };
            assert_eq!(
                crate::error::kind_of(&e),
                crate::error::Kind::Invalid,
                "{key} = {value}"
            );
            let e = format!("{e:#}");
            assert!(
                e.contains(&format!("[backends.e2b] {key} must be"))
                    && e.contains(&format!("not {value}"))
                    && e.ends_with("→ ooz help backends"),
                "{key} = {value}: {e:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A world has internet unless its recipe says `internet = false` or the command says `--no-internet`; the
    /// flag alone still takes the default recipe.
    #[test]
    fn a_world_without_internet_comes_from_the_recipe_or_the_flag() {
        let dir = std::env::temp_dir().join(format!("ooz-no-internet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE),
            "[defaults]\nrecipe = \"open\"\n[recipes.open]\nimage = \"a\"\n[recipes.cut]\nimage = \"b\"\ninternet = false\n",
        )
        .unwrap();
        let p = Project::load(&dir).unwrap();
        let world = |recipe: Option<&str>, flag: bool| {
            let w = p.world(None, recipe, None, &[], &[], None, flag).unwrap();
            (w.image, w.internet)
        };
        assert_eq!(world(None, false), ("a".to_string(), true));
        assert_eq!(world(Some("cut"), false), ("b".to_string(), false));
        assert_eq!(
            world(None, true),
            ("a".to_string(), false),
            "the default recipe, cut"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The call limit of a session: `--calls` over `[limits] calls` over 300; `calls = 0` is refused at load.
    #[test]
    fn call_limit_comes_from_the_flag_then_ooz_toml() {
        let dir = std::env::temp_dir().join(format!("ooz-call-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), "").unwrap();
        let p = Project::load(&dir).unwrap();
        assert_eq!(p.limits(None, None, None, false).unwrap()["calls"], 300);
        std::fs::write(dir.join(FILE), "[limits]\ncalls = 40\n").unwrap();
        let p = Project::load(&dir).unwrap();
        assert_eq!(p.limits(None, None, None, false).unwrap()["calls"], 40);
        assert_eq!(p.limits(None, None, Some(7), true).unwrap()["calls"], 7);
        std::fs::write(dir.join(FILE), "[limits]\ncalls = 0\n").unwrap();
        let e = match Project::load(&dir) {
            Ok(_) => panic!("calls = 0 should be refused"),
            Err(e) => e,
        };
        assert_eq!(crate::error::kind_of(&e), crate::error::Kind::Invalid);
        let e = format!("{e:#}");
        assert!(
            e.contains("[limits] calls must be at least 1") && e.ends_with("→ ooz help ooz.toml"),
            "{e:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Errors about something missing end with the help topic to read.
    #[test]
    fn missing_things_point_at_a_help_topic() {
        let p = project();
        for (e, topic) in [
            (err(p.model_route(None)), "providers"),
            (err(p.model_route(Some("nope/m"))), "providers"),
            (err(p.model_route(Some("noslash"))), "providers"),
            (
                err(p.world(None, Some("nope"), None, &[], &[], None, false)),
                "recipes",
            ),
            (err(p.harness(Some("nope"), None, None, true)), "harnesses"),
            (err(p.judge(None)), "judges"),
            (err(p.judge(Some("nope"))), "judges"),
            (err(p.project_key()), "up"),
        ] {
            assert!(
                e.ends_with(&format!("→ ooz help {topic}")),
                "{e:?} should end with → ooz help {topic}"
            );
        }
    }
}
