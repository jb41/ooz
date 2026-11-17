//! oozd: the ooz core daemon. Holds the store, issues session tokens, drives world plugins, serves the HTTP API.
//!
//!     oozd --store .ooz --listen 127.0.0.1:7777

mod api;
mod app;
mod conv;
mod ops;
mod plugin;

use app::{App, Config, new_secret};
use clap::Parser;
use ooz_store::Store;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Parser)]
#[command(about = "ooz core daemon")]
struct Args {
    /// Project store directory (created if missing).
    #[arg(long, default_value = ".ooz")]
    store: PathBuf,
    #[arg(long, default_value = "127.0.0.1:7777")]
    listen: String,
    /// Port of ooz-proxy on this host (machines on local Docker reach it via host.docker.internal).
    #[arg(long, default_value_t = 7778)]
    proxy_port: u16,
    /// .env with provider keys for world plugins (E2B_API_KEY) and tunnel URLs.
    #[arg(long, default_value = ".env")]
    env_file: PathBuf,
    /// Who the CLI acts as in records (`user:<name>`).
    #[arg(long)]
    user: Option<String>,
}

fn ensure_key(store: &Path, name: &str, prefix: &str) -> anyhow::Result<String> {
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oozd=info".into()),
        )
        .init();
    let args = Args::parse();
    let dotenv: HashMap<String, String> = ooz_types::local::read_dotenv(&args.env_file);
    let store = Store::open(&args.store)?;
    let project_key = ensure_key(&args.store, "project", "ooz_p_")?;
    let proxy_key = ensure_key(&args.store, "proxy", "ooz_x_")?;
    let listen_port = args
        .listen
        .rsplit(':')
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(7777);
    let user = args.user.unwrap_or_else(|| {
        format!(
            "user:{}",
            std::env::var("USER").unwrap_or_else(|_| "local".into())
        )
    });
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let (events, _) = tokio::sync::broadcast::channel(4096);
    let records = store.len();
    let app = Arc::new(App {
        store: Mutex::new(store),
        events,
        pools: Mutex::new(HashMap::new()),
        live: Mutex::new(HashMap::new()),
        tokens: Mutex::new(HashMap::new()),
        project_key,
        proxy_key,
        user,
        cfg: Config {
            dotenv,
            store: args.store.clone(),
            repo,
            listen_port,
            proxy_port: args.proxy_port,
        },
    });
    mark_lost_sessions(&app)?;
    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    let addr = listener.local_addr()?;
    std::fs::write(args.store.join("oozd.addr"), format!("http://{addr}"))?;
    tracing::info!(
        "oozd on http://{addr}, store {} ({records} records)",
        args.store.display()
    );
    axum::serve(listener, api::router(app))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

/// Sessions without a stop record belong to an earlier oozd run; their machines are unknown now. Close them as lost.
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
            by: "core".into(),
            session: sid,
            reason: StopReason::Lost,
            node: None,
            data: app::obj(serde_json::json!({"error": "oozd restarted"})),
        };
        app.append(Record::Session(stop))
            .map_err(|e| anyhow::anyhow!(e.message))?;
    }
    Ok(())
}
