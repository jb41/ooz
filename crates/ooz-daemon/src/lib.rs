//! The ooz daemon: holds the store, issues session tokens, drives world plugins, serves the HTTP API.
//! Started by `ooz up` (or `ooz up daemon`); the CLI talks to it over HTTP.

mod api;
mod app;
mod conv;
mod ops;
mod plugin;

pub use app::{DaemonConfig, Limits};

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
        project_key,
        proxy_key,
        http,
        cfg,
    });
    mark_lost_sessions(&app)?;
    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .map_err(|e| anyhow::anyhow!("daemon cannot listen on {listen}: {e} (another `ooz up`? change [daemon] listen in ooz.toml)"))?;
    tracing::info!(
        "daemon on http://{}, store {} ({records} records)",
        listener.local_addr()?,
        app.cfg.store.display()
    );
    axum::serve(listener, api::router(app))
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// Sessions without a stop record belong to an earlier daemon run; their machines are unknown now. Close them as lost.
fn mark_lost_sessions(app: &App) -> anyhow::Result<()> {
    use ooz_types::{Kind, Record, Session, StopReason, new_id};
    let open: Vec<String> = {
        let st = app.store.lock().unwrap_or_else(|e| e.into_inner());
        st.scan(Some(Kind::Session), None)
            .filter_map(|r| match r {
                Record::Session(Session::Start { id, .. }) if st.session_stop(id).is_none() => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect()
    };
    for sid in open {
        let stop = Session::Stop {
            id: new_id(),
            by: "daemon".into(),
            session: sid,
            reason: StopReason::Lost,
            node: None,
            data: app::obj(serde_json::json!({"error": "the daemon restarted"})),
        };
        app.append(Record::Session(stop))
            .map_err(|e| anyhow::anyhow!(e.message))?;
    }
    Ok(())
}
