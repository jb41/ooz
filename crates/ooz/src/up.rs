//! `ooz up / down / logs / status`: the daemon and the proxy as services of one process, like `docker compose`.

use crate::project::{self, Project};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

/// The world plugins built into `ooz` (`ooz help backends`): backend name and source.
pub(crate) const PLUGINS: &[(&str, &str)] = &[
    (
        "docker",
        include_str!("../../../plugins/ooz-world-docker/ooz-world-docker.py"),
    ),
    (
        "e2b",
        include_str!("../../../plugins/ooz-world-e2b/ooz-world-e2b.py"),
    ),
    (
        "daytona",
        include_str!("../../../plugins/ooz-world-daytona/ooz-world-daytona.py"),
    ),
    (
        "modal",
        include_str!("../../../plugins/ooz-world-modal/ooz-world-modal.py"),
    ),
    (
        "vercel",
        include_str!("../../../plugins/ooz-world-vercel/ooz-world-vercel.py"),
    ),
    (
        "blaxel",
        include_str!("../../../plugins/ooz-world-blaxel/ooz-world-blaxel.py"),
    ),
    (
        "freestyle",
        include_str!("../../../plugins/ooz-world-freestyle/ooz-world-freestyle.py"),
    ),
    (
        "morph",
        include_str!("../../../plugins/ooz-world-morph/ooz-world-morph.py"),
    ),
    (
        "instabox",
        include_str!("../../../plugins/ooz-world-instabox/ooz-world-instabox.py"),
    ),
    (
        "boat",
        include_str!("../../../plugins/ooz-world-boat/ooz-world-boat.py"),
    ),
    (
        "podman",
        include_str!("../../../plugins/ooz-world-podman/ooz-world-podman.py"),
    ),
    (
        "cube",
        include_str!("../../../plugins/ooz-world-cube/ooz-world-cube.py"),
    ),
];
/// Written next to the plugins so a new plugin can be checked without the repository (`ooz help backends`).
const CONFORMANCE: &str = include_str!("../../../plugins/conformance.py");
pub const SERVICES: [&str; 2] = ["daemon", "proxy"];

fn logs_dir(p: &Project) -> PathBuf {
    p.store.join("logs")
}
fn pid_file(p: &Project) -> PathBuf {
    p.store.join("up.pid")
}

/// `daemon | message` on the terminal, like `docker compose up`.
struct ComposeFormat;
impl<S, N> FormatEvent<S, N> for ComposeFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut w: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let t = event.metadata().target();
        let svc = if t.starts_with("ooz_proxy") {
            "proxy "
        } else if t.starts_with("ooz_daemon") {
            "daemon"
        } else {
            "ooz   "
        };
        write!(w, "{svc} | ")?;
        let lvl = *event.metadata().level();
        if lvl != Level::INFO {
            write!(w, "{lvl} ")?;
        }
        ctx.field_format().format_fields(w.by_ref(), event)?;
        writeln!(w)
    }
}

fn init_logging(p: &Project, terminal: bool) -> Result<()> {
    std::fs::create_dir_all(logs_dir(p))?;
    let open = |name: &str| -> Result<std::fs::File> {
        Ok(std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(logs_dir(p).join(format!("{name}.log")))?)
    };
    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "ooz=info,ooz_daemon=info,ooz_proxy=info".into())
    };
    let daemon_file = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(false)
        .with_writer(std::sync::Mutex::new(open("daemon")?))
        .with_filter(tracing_subscriber::filter::filter_fn(|m| {
            !m.target().starts_with("ooz_proxy")
        }))
        .with_filter(filter());
    let proxy_file = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(false)
        .with_writer(std::sync::Mutex::new(open("proxy")?))
        .with_filter(tracing_subscriber::filter::filter_fn(|m| {
            m.target().starts_with("ooz_proxy")
        }))
        .with_filter(filter());
    let term = terminal.then(|| {
        tracing_subscriber::fmt::layer()
            .event_format(ComposeFormat)
            .with_filter(filter())
    });
    tracing_subscriber::registry()
        .with(daemon_file)
        .with(proxy_file)
        .with(term)
        .init();
    Ok(())
}

/// World plugin command per backend: the plugins built into this binary (run with uv), or `[backends.X] command`.
pub fn plugins(p: &Project) -> Result<HashMap<String, Vec<String>>> {
    let dir = p.store.join("plugins");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("conformance.py"), CONFORMANCE)?;
    let mut out = HashMap::new();
    for (name, src) in PLUGINS {
        let path = dir.join(format!("ooz-world-{name}.py"));
        std::fs::write(&path, src)?;
        out.insert(
            name.to_string(),
            vec![
                "uv".into(),
                "run".into(),
                "-q".into(),
                "--script".into(),
                path.to_string_lossy().into_owned(),
            ],
        );
    }
    for (name, table) in &p.cfg.backends {
        if let Some(cmd) = table.get("command").and_then(|v| v.as_str()) {
            out.insert(
                name.clone(),
                cmd.split_whitespace().map(String::from).collect(),
            );
        }
    }
    Ok(out)
}

/// A Cloudflare quick tunnel to a local port; returns the child (killed on drop) and its public URL.
async fn open_tunnel(port: &str) -> Result<(tokio::process::Child, String)> {
    let mut child = tokio::process::Command::new("cloudflared")
        .args(["tunnel", "--no-autoupdate", "--url", &format!("http://127.0.0.1:{port}")])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("cannot start cloudflared (remote machines need a public address: install cloudflared, or set public_url in ooz.toml)")?;
    let mut lines = tokio::io::BufReader::new(child.stderr.take().expect("piped")).lines();
    let url = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(line) = lines.next_line().await? {
            if let Some(i) = line.find("https://")
                && let Some(u) = line[i..].split_whitespace().next()
                && u.contains(".trycloudflare.com")
            {
                return Ok::<_, anyhow::Error>(u.trim_end_matches('|').to_string());
            }
        }
        Err(failure!(Failed, "cloudflared exited before giving a URL"))
    })
    .await
    .map_err(|_| failure!(Failed, "cloudflared gave no URL within 60 s"))??;
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Ok((child, url))
}

/// How long `ooz up` waits for a quick tunnel's names to reach DNS.
const TUNNEL_WAIT_S: u64 = 300;

fn host_of(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_string()
}

fn port_of(listen: &str) -> String {
    listen.rsplit(':').next().unwrap_or("").to_string()
}

fn wants(services: &[String], s: &str) -> bool {
    services.is_empty() || services.iter().any(|x| x == s)
}

/// Whether `ooz up` opens quick tunnels: remote worlds need public addresses, and ooz.toml does not give them.
fn opens_tunnel(p: &Project, services: &[String], tunnel: bool) -> bool {
    (tunnel || p.backend(None) != "docker")
        && wants(services, "daemon")
        && (p.cfg.daemon.public_url.is_none() || p.cfg.proxy.public_url.is_none())
}

/// Whether a daemon's `/v1/health` answer comes from this project's daemon: another project's daemon may hold the port.
fn same_store(health: &serde_json::Value, p: &Project) -> bool {
    health["store"]
        .as_str()
        .is_some_and(|s| Path::new(s).canonicalize().ok() == p.store.canonicalize().ok())
}

/// `.ooz/up.pid`, locked (flock) for as long as ooz is up. Only the lock says ooz is up: a pid in a file nobody holds
/// is left from a crash or a reboot, and that number may belong to another process by now.
fn lock_pid_file(p: &Project) -> Result<std::fs::File> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(pid_file(p))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let pid = std::fs::read_to_string(pid_file(p)).unwrap_or_default();
        fail!(
            Conflict,
            "ooz is already up in this project (pid {}); `ooz down` stops it",
            pid.trim()
        );
    }
    f.set_len(0)?;
    write!(f, "{}", std::process::id())?;
    Ok(f)
}

/// Removes the files `ooz up` keeps in the store while it runs, however it ends (an error too).
struct UpFiles<'a>(&'a Project);

impl Drop for UpFiles<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.store.join("tunnel.json"));
        let _ = std::fs::remove_file(pid_file(self.0));
    }
}

/// A local address another program listens on (often another project's ooz), like `docker run -p`'s "port is already
/// allocated". Other bind errors are left to the service, which reports them.
fn port_taken(listen: &str) -> bool {
    std::net::TcpListener::bind(listen).is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

/// Open files a running session holds in the `ooz up` process, about: its machine's connection to the proxy, the
/// proxy's to the model provider, the bridge's to the daemon (2.6 measured with 400 sessions).
const OPEN_FILES_PER_SESSION: u64 = 3;
/// Open files `ooz up` holds whatever runs: logs, the store, listeners, the plugin processes' pipes.
const OPEN_FILES_BASE: u64 = 200;

/// Raise this process's limit of open files (the soft `RLIMIT_NOFILE`, a shell's `ulimit -n`, often 1024) to the
/// most the system lets a process give itself (the hard limit), as Go programs do when they start. Returns the limit
/// before and now; None when the system does not say.
fn raise_open_files() -> Option<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return None;
    }
    let before = lim.rlim_cur;
    // The hard limit first. macOS names a hard limit ("unlimited") it then refuses, so smaller ones follow.
    for want in [lim.rlim_max, 1 << 20, 1 << 16, 32768, 10240] {
        if want <= before || want > lim.rlim_max {
            continue;
        }
        let new = libc::rlimit {
            rlim_cur: want,
            rlim_max: lim.rlim_max,
        };
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &new) } == 0 {
            return Some((before, want));
        }
    }
    Some((before, before))
}

/// What to say when the limit of open files is too low for `[limits] sessions`; None when it is enough.
fn open_files_warning(limit: u64, sessions: usize) -> Option<String> {
    let need = OPEN_FILES_BASE + OPEN_FILES_PER_SESSION * sessions as u64;
    (limit < need).then(|| {
        format!(
            "warning: ooz may hold {limit} files open at once here, and [limits] sessions = {sessions} needs about \
{need} (three for each running session). Past about {} sessions the daemon and the proxy stop answering. Raise the \
limit before `ooz up`: `ulimit -n {need}` in this shell, LimitNOFILE in a systemd unit\n→ ooz help up",
            limit.saturating_sub(OPEN_FILES_BASE) / OPEN_FILES_PER_SESSION
        )
    })
}

pub async fn up(p: &Project, services: &[String], detach: bool, tunnel: bool) -> Result<()> {
    for s in services {
        if !SERVICES.contains(&s.as_str()) {
            fail!(
                Invalid,
                "unknown service {s:?}: use daemon, proxy, or nothing for both"
            );
        }
    }
    let want = |s: &str| wants(services, s);
    std::fs::create_dir_all(&p.store)?;
    if let Some(pid) = running_pid(p) {
        fail!(
            Conflict,
            "ooz is already up in this project (pid {pid}); `ooz down` stops it"
        );
    }
    for (svc, listen) in [
        ("daemon", &p.cfg.daemon.listen),
        ("proxy", &p.cfg.proxy.listen),
    ] {
        if want(svc) && port_taken(listen) {
            fail!(
                Conflict,
                "{listen} is taken by another program (another project's ooz? `ooz status` there names it); \
stop it, or give this project another port: [{svc}] listen in ooz.toml\n→ ooz help ooz.toml"
            );
        }
    }
    // The bridges for machines, before anything starts (in the foreground also with -d, so a download shows).
    let bridge_dir = if want("daemon") {
        crate::bridge::ensure().await?
    } else {
        None
    };
    // Every running session holds a few connections in this process: raise the limit of open files before anything
    // starts (a background ooz inherits it), and say so here when even the most allowed is too little.
    let open_files = raise_open_files();
    if std::env::var("OOZ_UP_CHILD").is_err()
        && let Some(w) =
            open_files.and_then(|(_, now)| open_files_warning(now, p.cfg.limits.sessions))
    {
        eprintln!("{w}");
    }
    if detach {
        return spawn_detached(p, services, tunnel).await;
    }
    // From here this process is the server. main.rs sets SIGPIPE to SIG_DFL for the CLI (`ooz ls | head`), and with
    // that one write to a pipe or a connection whose other end is gone (a plugin that ended, a client that closed)
    // kills the daemon and the proxy at once and without a word: up.pid stays, the machines run on with nobody
    // watching. Ignored again (SIG_IGN, as Rust programs start), such a write is an error (EPIPE) for the code
    // that wrote. Programs this process starts are not touched: Rust gives each child the default SIGPIPE back.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let _pid = lock_pid_file(p)?;
    let _files = UpFiles(p);
    // A tunnel.json left by an ooz that did not stop cleanly would hold back remote machines (`ready: false`) or send
    // them to dead addresses; this run writes its own if it opens a tunnel.
    let _ = std::fs::remove_file(p.store.join("tunnel.json"));
    init_logging(p, std::env::var("OOZ_UP_CHILD").is_err())?;
    if let Some((before, now)) = open_files {
        // macOS answers "no limit" with a number of nineteen digits.
        let most = if now == libc::RLIM_INFINITY {
            "as many as the system allows".to_string()
        } else {
            now.to_string()
        };
        if before == now {
            tracing::info!("open files: this process may hold {most} at once");
        } else {
            tracing::info!(
                "open files: this process may hold {most} at once (raised from {before})"
            );
        }
    }
    let (tx, rx) = tokio::sync::watch::channel(false);
    let stop = |mut rx: tokio::sync::watch::Receiver<bool>| async move {
        let _ = rx.changed().await;
    };
    let mut tasks = Vec::new();
    // Remote worlds need public addresses; a quick tunnel stands in when ooz.toml does not give them.
    let mut tunnels = Vec::new();
    if opens_tunnel(p, services, tunnel) {
        let (c1, u1) = open_tunnel(&port_of(&p.cfg.daemon.listen)).await?;
        let (c2, u2) = open_tunnel(&port_of(&p.cfg.proxy.listen)).await?;
        // A quick tunnel's name reaches DNS a minute or three after cloudflared prints it; until then the daemon
        // starts no remote machine (`ready: false`), since it could reach neither the daemon nor the proxy.
        let file = p.store.join("tunnel.json");
        let (w1, w2) = (u1.clone(), u2.clone());
        let write = move |ready: bool| {
            std::fs::write(
                &file,
                serde_json::json!({"daemon": w1, "proxy": format!("{w2}/v1"), "ready": ready})
                    .to_string(),
            )
        };
        write(false)?;
        let (h1, h2) = (host_of(&u1), host_of(&u2));
        tracing::info!(
            "tunnel: opened {u1} and {u2}; waiting until both names are in DNS (1-3 minutes)"
        );
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            loop {
                let resolves = |h: String| async move {
                    tokio::net::lookup_host((h.as_str(), 443))
                        .await
                        .is_ok_and(|mut a| a.next().is_some())
                };
                if resolves(h1.clone()).await && resolves(h2.clone()).await {
                    tracing::info!(
                        "tunnel: machines reach the daemon at {u1} and the proxy at {u2}/v1 (in DNS after {}s)",
                        t0.elapsed().as_secs()
                    );
                    break;
                }
                if t0.elapsed() > Duration::from_secs(TUNNEL_WAIT_S) {
                    tracing::warn!(
                        "tunnel: {h1} or {h2} not in DNS after {TUNNEL_WAIT_S}s; starting remote machines anyway"
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let _ = write(true);
        });
        tunnels.push(c1);
        tunnels.push(c2);
    }
    if want("daemon") {
        let cfg = ooz_daemon::DaemonConfig {
            build: crate::version::daemon_build(),
            store: p.store.clone(),
            listen: p.cfg.daemon.listen.clone(),
            proxy_port: port_of(&p.cfg.proxy.listen).parse().unwrap_or(7778),
            proxy_health_url: match &p.cfg.proxy.public_url {
                Some(u) if !want("proxy") => {
                    format!("{}/health", u.trim_end_matches('/').trim_end_matches("/v1"))
                }
                _ => format!("{}/health", p.proxy_url()),
            },
            public_url: p.cfg.daemon.public_url.clone(),
            proxy_public_url: p.cfg.proxy.public_url.clone(),
            plugins: plugins(p)?,
            plugin_env: p.env.clone(),
            backend_config: p.backend_configs()?,
            plugin_limits: p.plugin_limits()?,
            bridge_dir: bridge_dir.clone(),
            user: format!(
                "user:{}",
                std::env::var("USER").unwrap_or_else(|_| "local".into())
            ),
            max_sessions: p.cfg.limits.sessions,
            reload_plugins: Some({
                let root = p.root.clone();
                std::sync::Arc::new(move || {
                    let p = Project::load(&root)
                        .map_err(|e| tracing::warn!("cannot read the project again: {e:#}"))
                        .ok()?;
                    let plugins = plugins(&p)
                        .map_err(|e| tracing::warn!("cannot write the plugins: {e:#}"))
                        .ok()?;
                    let configs = p
                        .backend_configs()
                        .map_err(|e| tracing::warn!("cannot read the backends: {e:#}"))
                        .ok()?;
                    let limits = p
                        .plugin_limits()
                        .map_err(|e| tracing::warn!("cannot read the backends: {e:#}"))
                        .ok()?;
                    Some(ooz_daemon::PluginsCfg {
                        plugins,
                        env: p.env.clone(),
                        configs,
                        limits,
                    })
                })
            }),
        };
        let rx = rx.clone();
        tasks.push(tokio::spawn(async move {
            ooz_daemon::serve(cfg, stop(rx)).await
        }));
    }
    if want("proxy") {
        // A proxy next to the daemon waits for the daemon to create the proxy key on first start.
        let mut key = ooz_types::local::read_key(&p.store, "proxy");
        for _ in 0..50 {
            if key.is_some() || !want("daemon") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            key = ooz_types::local::read_key(&p.store, "proxy");
        }
        let key = std::env::var("OOZ_PROXY_KEY").ok().or(key).ok_or_else(|| {
            failure!(NotConfigured, "no proxy key: start the daemon first in this project, or set OOZ_PROXY_KEY to the daemon's .ooz/keys/proxy.key\n→ ooz help variables")
        })?;
        let cfg = ooz_proxy::ProxyConfig {
            listen: p.cfg.proxy.listen.clone(),
            daemon_url: p
                .cfg
                .proxy
                .daemon_url
                .clone()
                .unwrap_or_else(|| p.daemon_url()),
            key,
            runtime: project::proxy_runtime(p),
            reload: Some({
                let root = p.root.clone();
                std::sync::Arc::new(move || {
                    Project::load(&root)
                        .map(|p| project::proxy_runtime(&p))
                        .map_err(|e| tracing::warn!("cannot read the project again: {e:#}"))
                        .ok()
                })
            }),
        };
        let rx = rx.clone();
        tasks.push(tokio::spawn(async move {
            ooz_proxy::serve(cfg, stop(rx)).await
        }));
    }
    let signal = async {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    };
    let mut first_error = None;
    let mut ended = None;
    tokio::select! {
        _ = signal => tracing::info!("stopping"),
        (r, i, _) = futures_util::future::select_all(tasks.iter_mut()) => {
            ended = Some(i);
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => first_error = Some(e),
                // The task itself ended on a panic: without this, `ooz up` ended as if asked to stop, with exit 0
                // and nothing in daemon.log.
                Err(e) => {
                    tracing::error!("service task panicked: {e}");
                    first_error = Some(anyhow::anyhow!("service task panicked: {e}"));
                }
            }
        }
    }
    let _ = tx.send(true);
    // The others; the one that ended is done (a JoinHandle must not be polled again).
    for (i, t) in tasks.into_iter().enumerate() {
        if Some(i) != ended {
            let _ = tokio::time::timeout(Duration::from_secs(5), t).await;
        }
    }
    drop(tunnels);
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

async fn spawn_detached(p: &Project, services: &[String], tunnel: bool) -> Result<()> {
    use std::os::unix::process::CommandExt;
    std::fs::create_dir_all(logs_dir(p))?;
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs_dir(p).join("up.out"))?;
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg("-C").arg(&p.root).arg("up").args(services);
    if tunnel {
        cmd.arg("--tunnel");
    }
    cmd.env("OOZ_UP_CHILD", "1")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let up_out = logs_dir(p).join("up.out");
    let from = std::fs::metadata(&up_out).map(|m| m.len()).unwrap_or(0);
    let mut child = cmd.spawn()?;
    // What this child wrote (up.out keeps earlier runs too).
    let died = |st: std::process::ExitStatus| {
        let mut text = String::new();
        if let Ok(mut f) = std::fs::File::open(&up_out)
            && f.seek(SeekFrom::Start(from)).is_ok()
        {
            let _ = f.read_to_string(&mut text);
        }
        let lines: Vec<&str> = text.lines().collect();
        failure!(
            Failed,
            "ooz exited while starting ({st}):\n{}\nsee {}",
            lines[lines.len().saturating_sub(10)..].join("\n"),
            up_out.display()
        )
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_millis(500))
        .build()?;
    // The child opens quick tunnels before it serves, each allowed 60 s (`open_tunnel`): wait that long too.
    let limit = if opens_tunnel(p, services, tunnel) {
        20 + 2 * 60
    } else {
        20
    };
    let t0 = std::time::Instant::now();
    while t0.elapsed() < Duration::from_secs(limit) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if let Some(st) = child.try_wait()? {
            return Err(died(st));
        }
        // The listen address, not `OOZ_URL`, and this project's store: another daemon's answer is not ours.
        let health: Option<serde_json::Value> = match http
            .get(format!(
                "{}/v1/health",
                Project::local_url(&p.cfg.daemon.listen)
            ))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r.json().await.ok(),
            _ => None,
        };
        let daemon_ok = health.is_some_and(|h| same_store(&h, p));
        let proxy_ok = http
            .get(format!("{}/health", p.proxy_url()))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        let want = |s: &str| wants(services, s);
        if (!want("daemon") || daemon_ok) && (!want("proxy") || proxy_ok) {
            if let Some(st) = wait_for_tunnel(p, &mut child).await? {
                return Err(died(st));
            }
            println!(
                "ooz is up in the background (pid {}): `ooz logs -f` to watch, `ooz down` to stop",
                child.id()
            );
            return Ok(());
        }
    }
    // A failure leaves nothing running: the child leads its own process group (setsid), with its tunnels.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGTERM);
    }
    fail!(
        Failed,
        "ooz did not come up within {limit} s and was stopped; see {}",
        up_out.display()
    )
}

/// `ooz up -d` returns once remote machines can reach the daemon: a quick tunnel's names are in DNS (like
/// `docker compose up --wait`). The exit status if the child ended meanwhile.
async fn wait_for_tunnel(
    p: &Project,
    child: &mut std::process::Child,
) -> Result<Option<std::process::ExitStatus>> {
    let ready = || -> Option<bool> {
        let t: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(p.store.join("tunnel.json")).ok()?)
                .ok()?;
        Some(t["ready"] != false)
    };
    if ready() != Some(false) {
        return Ok(None);
    }
    eprintln!(
        "waiting for the tunnel's names to reach DNS, so that remote machines reach ooz (1-3 minutes) …"
    );
    let t0 = std::time::Instant::now();
    while ready() == Some(false) && t0.elapsed() < Duration::from_secs(TUNNEL_WAIT_S + 10) {
        if let Some(st) = child.try_wait()? {
            return Ok(Some(st));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if ready() == Some(false) {
        eprintln!(
            "the tunnel's names are not in DNS after {}s; remote machines may not reach ooz yet",
            t0.elapsed().as_secs()
        );
    } else {
        eprintln!("tunnel ready after {}s", t0.elapsed().as_secs());
    }
    Ok(None)
}

/// The pid of the ooz that is up in this project: the process holding `.ooz/up.pid`'s lock.
pub(crate) fn running_pid(p: &Project) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let f = std::fs::File::open(pid_file(p)).ok()?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        // Nobody holds it: left from a crash or a reboot.
        return None;
    }
    std::fs::read_to_string(pid_file(p))
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub async fn down(p: &Project) -> Result<()> {
    let Some(pid) = running_pid(p) else {
        println!("ooz is not running in this project");
        return Ok(());
    };
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    for _ in 0..100 {
        if unsafe { libc::kill(pid, 0) } != 0 {
            println!("stopped (pid {pid})");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    fail!(Failed, "pid {pid} did not stop within 10 s")
}

fn last_lines(path: &Path, n: usize) -> Vec<String> {
    let Ok(f) = std::fs::File::open(path) else {
        return vec![];
    };
    let lines: Vec<String> = std::io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

pub async fn logs(p: &Project, service: Option<&str>, follow: bool, n: usize) -> Result<()> {
    let names: Vec<&str> = match service {
        None => SERVICES.to_vec(),
        Some(s) if SERVICES.contains(&s) => vec![s],
        Some(s) => fail!(Invalid, "unknown service {s:?}: use daemon or proxy"),
    };
    let label = |s: &str| {
        if names.len() > 1 {
            format!("{s:<6} | ")
        } else {
            String::new()
        }
    };
    // Lines start with an RFC 3339 time, so sorting merges the two files in time order.
    let mut all: Vec<String> = Vec::new();
    for s in &names {
        for l in last_lines(&logs_dir(p).join(format!("{s}.log")), n) {
            all.push(format!("{l}\u{0}{s}"));
        }
    }
    all.sort();
    for l in all.iter().skip(all.len().saturating_sub(n)) {
        let (line, s) = l.split_once('\u{0}').unwrap_or((l, ""));
        println!("{}{line}", label(s));
    }
    if !follow {
        return Ok(());
    }
    let mut pos: Vec<u64> = names
        .iter()
        .map(|s| {
            std::fs::metadata(logs_dir(p).join(format!("{s}.log")))
                .map(|m| m.len())
                .unwrap_or(0)
        })
        .collect();
    loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        for (i, s) in names.iter().enumerate() {
            let path = logs_dir(p).join(format!("{s}.log"));
            let Ok(mut f) = std::fs::File::open(&path) else {
                continue;
            };
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len < pos[i] {
                pos[i] = 0;
            }
            if len > pos[i] {
                f.seek(SeekFrom::Start(pos[i]))?;
                let mut buf = String::new();
                f.read_to_string(&mut buf)?;
                pos[i] = len;
                for line in buf.lines() {
                    println!("{}{line}", label(s));
                }
            }
        }
    }
}

pub async fn status(p: &Project, json: bool) -> Result<()> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_millis(800))
        .build()?;
    // A daemon on our port may belong to another project: compare its store with ours.
    let health: Option<serde_json::Value> = match http
        .get(format!("{}/v1/health", p.daemon_url()))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r.json().await.ok(),
        _ => None,
    };
    let other = health
        .as_ref()
        .and_then(|h| h["store"].as_str().map(PathBuf::from))
        .filter(|s| s.canonicalize().ok() != p.store.canonicalize().ok());
    let daemon_ok = health.is_some() && other.is_none();
    let proxy_ok = other.is_none()
        && http
            .get(format!("{}/health", p.proxy_url()))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
    let pid = running_pid(p);
    // Without a running ooz, a tunnel.json is left from a crash: its addresses are dead.
    let tunnel: serde_json::Value = std::fs::read_to_string(p.store.join("tunnel.json"))
        .ok()
        .filter(|_| pid.is_some())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(serde_json::Value::Null);
    let count = |f: &str| {
        std::fs::read_to_string(p.store.join(f))
            .map(|t| t.lines().count())
            .unwrap_or(0)
    };
    let mut live = 0;
    if daemon_ok && let Ok(key) = p.project_key() {
        let r = http
            .get(format!("{}/v1/sessions?live=1", p.daemon_url()))
            .bearer_auth(key)
            .send()
            .await;
        if let Ok(r) = r
            && let Ok(v) = r.json::<serde_json::Value>().await
        {
            live = v.as_array().map(Vec::len).unwrap_or(0);
        }
    }
    let v = serde_json::json!({
        "project": p.root, "pid": pid,
        "daemon": {"url": p.daemon_url(), "up": daemon_ok,
                   "build": if daemon_ok { health.as_ref().map(|h| h["build"].clone()) } else { None }},
        "proxy": {"url": p.proxy_url(), "up": proxy_ok},
        "tunnel": tunnel,
        "store": {"path": p.store, "nodes": count("nodes.jsonl"), "entries": count("entries.jsonl"), "notes": count("notes.jsonl")},
        "sessions_running": live,
        "defaults": {"backend": p.backend(None), "model": p.cfg.defaults.model, "harness": p.cfg.defaults.harness, "recipe": p.cfg.defaults.recipe, "judge": p.cfg.defaults.judge},
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let up = |b: bool| if b { "up  " } else { "down" };
    println!("project   {}", p.root.display());
    match &other {
        Some(o) => println!(
            "daemon    port taken: {} belongs to another project ({})",
            p.daemon_url(),
            o.display()
        ),
        None => println!("daemon    {}  {}", up(daemon_ok), p.daemon_url()),
    }
    if daemon_ok && let Some(h) = &health {
        let (line, _) = crate::version::daemon_line(h);
        println!("          {}", line.replace("\n         ", "\n          "));
    }
    println!("proxy     {}  {}", up(proxy_ok), p.proxy_url());
    if let (Some(d), Some(x)) = (tunnel["daemon"].as_str(), tunnel["proxy"].as_str()) {
        println!("tunnel    daemon {d}  proxy {x}");
    }
    println!(
        "store     {}  ({} nodes, {} entries, {} notes)",
        p.store.display(),
        count("nodes.jsonl"),
        count("entries.jsonl"),
        count("notes.jsonl")
    );
    println!("sessions  {live} running");
    println!(
        "defaults  backend {}  model {}  harness {}  recipe {}  judge {}",
        p.backend(None),
        p.cfg.defaults.model.as_deref().unwrap_or("-"),
        p.cfg
            .defaults
            .harness
            .as_deref()
            .unwrap_or(crate::project::DEFAULT_HARNESS),
        p.cfg.defaults.recipe.as_deref().unwrap_or("-"),
        p.cfg.defaults.judge.as_deref().unwrap_or("-")
    );
    if !daemon_ok {
        println!("\nstart it with `ooz up` (or `ooz up -d` in the background)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The warning names the limit, what `[limits] sessions` needs and how many sessions fit; none when there is room.
    #[test]
    fn open_files_warning_says_how_many_sessions_fit() {
        let w = open_files_warning(1024, 450).expect("1024 files are too few for 450 sessions");
        assert!(
            w.contains("1024 files")
                && w.contains("sessions = 450")
                && w.contains("about 1550")
                && w.contains("about 274 sessions")
                && w.contains("ulimit -n 1550")
                && w.ends_with("→ ooz help up"),
            "{w}"
        );
        assert_eq!(
            open_files_warning(1024, 64),
            None,
            "the defaults fit a shell's 1024"
        );
        assert_eq!(open_files_warning(1 << 20, 10_000), None);
    }

    /// After the call the process's own limit is the one returned, never lower than before, and the hard limit when
    /// the system gives it.
    #[test]
    fn raise_open_files_goes_as_far_as_allowed() {
        let (before, now) = raise_open_files().expect("the system tells the limit");
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) }, 0);
        assert_eq!(lim.rlim_cur, now);
        assert!(now >= before, "{before} -> {now}");
        assert!(
            now == lim.rlim_max || now >= 10240,
            "soft {now}, hard {}: the limit stayed low",
            lim.rlim_max
        );
        // A second call changes nothing.
        assert_eq!(raise_open_files(), Some((now, now)));
    }

    /// A call the daemon does not answer says "not running, start it" only when no `ooz up` holds the project; with one
    /// up it says so, and where to look.
    #[tokio::test]
    async fn a_silent_daemon_is_not_called_stopped_while_ooz_is_up() {
        let dir = std::env::temp_dir().join(format!("ooz-silent-daemon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::init(&dir, "docker", false).unwrap();
        let p = Project::load(&dir).unwrap();
        std::fs::create_dir_all(&p.store).unwrap();
        // A port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let ask = |up_pid: Option<i32>| {
            let c = crate::Client {
                http: reqwest::Client::new(),
                url: format!("http://127.0.0.1:{port}"),
                key: "k".into(),
                up_pid,
            };
            async move {
                let req = c.http.get(format!("{}/v1/health", c.url));
                format!("{:#}", c.send(req).await.expect_err("nothing listens"))
            }
        };
        assert_eq!(running_pid(&p), None);
        let down = ask(running_pid(&p)).await;
        assert!(
            down.contains("the daemon is not running at") && down.contains("`ooz up`"),
            "{down}"
        );
        let _lock = lock_pid_file(&p).unwrap();
        let pid = running_pid(&p).expect("the pid file is held");
        assert_eq!(pid, std::process::id() as i32);
        let silent = ask(Some(pid)).await;
        assert!(
            silent.contains(&format!("ooz is up in this project (pid {pid})"))
                && silent.contains("did not answer")
                && silent.contains("ooz logs daemon")
                && !silent.contains("not running"),
            "{silent}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
