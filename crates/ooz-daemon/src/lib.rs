//! The ooz daemon: holds the store, issues session tokens, drives world plugins, serves the HTTP API.
//! Started by `ooz up` (or `ooz up daemon`); the CLI talks to it over HTTP.

mod alarm;
mod api;
mod app;
mod conv;
mod doorbell;
mod graph;
mod mcp;
mod ops;
mod plugin;
pub mod schema;
mod telemetry;
mod webhooks;

pub use app::{DaemonConfig, Limits, PluginsCfg, PluginsReload};
pub use plugin::{PARALLEL_STARTS, PLUGIN_IDLE, PLUGIN_PROCESSES, PoolLimits};

use app::{App, new_secret};
use ooz_store::Store;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Create the key file if it does not exist yet and return its content.
pub fn ensure_key(store: &Path, name: &str, prefix: &str) -> anyhow::Result<String> {
    if let Some(k) = ooz_types::local::read_key(store, name) {
        return Ok(k);
    }
    let path = ooz_types::local::key_path(store, name);
    std::fs::create_dir_all(path.parent().expect("key dir"))?;
    let k = new_secret(prefix);
    std::fs::write(&path, &k)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(k)
}

/// Run the daemon until `shutdown` resolves.
pub async fn serve(
    cfg: DaemonConfig,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let store = Store::open(&cfg.store)?;
    for r in store.repairs() {
        tracing::warn!("store repaired after a crash: {r}");
    }
    let project_key = ensure_key(&cfg.store, "project", "ooz_p_")?;
    let proxy_key = ensure_key(&cfg.store, "proxy", "ooz_x_")?;
    let (events, _) = tokio::sync::broadcast::channel(4096);
    let records = store.len();
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()?;
    let listen = cfg.listen.clone();
    let app = Arc::new(App {
        store: Mutex::new(store),
        events,
        pools: Mutex::new(HashMap::new()),
        live: Mutex::new(HashMap::new()),
        tokens: Mutex::new(HashMap::new()),
        retired: Mutex::new(HashMap::new()),
        alarms: Mutex::new(HashMap::new()),
        inboxes: Mutex::new(HashMap::new()),
        hooks: Mutex::new(HashMap::new()),
        forks: Mutex::new(HashMap::new()),
        waking: Mutex::new(std::collections::HashSet::new()),
        starting: Mutex::new(std::collections::HashSet::new()),
        reserved: Mutex::new(0),
        project_key,
        proxy_key,
        http,
        cfg,
    });
    // Sessions left open by an earlier run: live (`rescuing`) at once, so neither an alarm nor a message wakes their
    // agents again; then their machines are re-attached or frozen into nodes, in the background.
    let open = ops::register_open_sessions(&app);
    tokio::spawn(ops::rescue_open_sessions(app.clone(), open));
    // Sleeping agents wake on their alarms (`wake` notes), also those that fell due while the daemon was down.
    alarm::load(&app);
    tokio::spawn(alarm::run(app.clone()));
    // Messages to agents with a channel reach them; a sleeping agent wakes for them.
    doorbell::load(&app);
    webhooks::load(&app);
    tokio::spawn(doorbell::run(app.clone()));
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| anyhow::anyhow!("daemon cannot listen on {listen}: {e} (another `ooz up`? change [daemon] listen in ooz.toml)"))?;
    tracing::info!(
        "daemon on http://{}, store {} ({records} records), ooz {}",
        listener.local_addr()?,
        app.cfg.store.display(),
        app.cfg.build["line"].as_str().unwrap_or("?")
    );
    axum::serve(listener, api::router(app))
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}
