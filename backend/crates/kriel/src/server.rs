use std::future::Future;
use std::sync::Arc;

use crate::config::Config;
use crate::state::AppState;

pub fn init_tracing_stderr(level: &str) {
    let filter = tracing_subscriber::EnvFilter::try_new(format!("{level},hyper=warn,hyper_util=warn,h2=warn")).unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_writer(std::io::stderr).try_init();
}

#[cfg(windows)]
pub fn init_tracing_file(config: &Config) -> Result<(), String> {
    let dir = config.data_dir.join("logs");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create log folder {}: {e}", dir.display()))?;
    let path = dir.join("kriel.log");
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let filter = tracing_subscriber::EnvFilter::try_new(format!("{},hyper=warn,hyper_util=warn,h2=warn", config.log_level)).unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_target(false).with_writer(move || file.try_clone().expect("clone log file")).try_init();
    Ok(())
}

/// Start Kriel: connect persistence, bind proxies, start background loops, bind the dashboard
/// and serve until `shutdown` resolves, then gracefully stop all apps. Tracing must be initialized.
pub async fn run_server(config: Config, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
    let state = AppState::new(config.clone())?;
    state.manager.startup().await?;
    let listener = tokio::net::TcpListener::bind(config.dashboard_addr)
        .await
        .map_err(|e| format!("cannot bind dashboard address {} (KRIEL_DASHBOARD_ADDR): {e}", config.dashboard_addr))?;
    tracing::info!(
        "Kriel {} listening on http://{} (data dir {}, env file {})",
        env!("CARGO_PKG_VERSION"),
        config.dashboard_addr,
        config.data_dir.display(),
        config.env_file_path.display()
    );
    let state2: Arc<AppState> = state.clone();
    let serve_res = crate::api::serve(state.clone(), listener, async move {
        shutdown.await;
        tracing::info!("shutdown requested; stopping apps and proxies");
    })
    .await;
    state2.manager.shutdown().await;
    serve_res.map_err(|e| format!("dashboard server error: {e}"))
}
