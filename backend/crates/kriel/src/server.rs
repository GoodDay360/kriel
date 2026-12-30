use std::future::Future;
use std::time::Duration;

use crate::config::Config;
use crate::platform;
use crate::state::AppState;

/// How long the dashboard listener may take to finish in-flight HTTP responses after SSE
/// streams have been told to close. After this the listener task is aborted so Ctrl+C /
/// SIGTERM never hangs on open browser connections.
const SERVER_SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Stopped,
    Restart,
}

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
///
/// Shutdown order: flip the shared shutdown watch (SSE live streams and log streams end
/// immediately), wait briefly for regular HTTP responses to finish, abort the listener if
/// anything is still open, then stop app processes and proxies. Open browser tabs holding
/// `/api/stream` or `/api/apps/{id}/logs/stream` connections therefore cannot block Ctrl+C.
pub async fn run_server(config: Config, shutdown: impl Future<Output = ()> + Send + 'static) -> Result<RunOutcome, String> {
    let state = AppState::new(config.clone())?;
    // Clear detached leftovers from a previous Kriel run (for example an Easy Horizon engine
    // that kept the world lock after its wrapper process exited).
    if let Ok(apps) = state.db.list_apps() {
        for app in apps.iter().filter(|a| a.kind == "game") {
            platform::terminate_tagged_processes(&app.id, &app.data_dir, Duration::from_millis(300));
        }
    }
    state.manager.startup().await?;
    // Any game install that was in progress when Kriel stopped cannot resume on its own.
    if let Ok(games) = state.db.list_games() {
        for mut g in games {
            if g.install_state == "installing" || g.install_state == "pending" {
                let _ = state.db.game_append_log(&g.app_id, "Installation was interrupted because Kriel restarted. Delete this server and create it again.");
                let _ = state.db.game_set_install(&g.app_id, "failed", Some("installation interrupted by a Kriel restart"), None, None, None);
            }
            // Repair a renamed server whose folder moved but server_dir was not saved by older builds.
            if !std::path::Path::new(&g.server_dir).is_dir() {
                if let Ok(Some(app)) = state.db.get_app(&g.app_id) {
                    let candidate = std::path::PathBuf::from(&app.data_dir);
                    let matches_name = candidate.file_name().and_then(|n| n.to_str()) == Some(app.name.as_str());
                    if candidate.is_dir() && matches_name && candidate.display().to_string() != g.server_dir {
                        tracing::warn!("repairing server folder path for '{}': {} -> {}", app.name, g.server_dir, candidate.display());
                        g.server_dir = candidate.display().to_string();
                        let _ = state.db.update_game(&g);
                    }
                }
            }
        }
    }
    {
        let st = state.clone();
        tokio::spawn(async move { crate::game::auto_update_loop(st).await });
    }
    {
        let st = state.clone();
        tokio::spawn(async move { crate::game_backup::backup_loop(st).await });
    }
    {
        let st = state.clone();
        tokio::spawn(async move { crate::update::auto_update_loop(st).await });
    }
    let bind_addr = config.server_addr();
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("cannot bind {} (KRIEL_SERVER_HOST / KRIEL_SERVER_PORT): {e}", bind_addr))?;
    tracing::info!(
        "Kriel {} listening on http://{} (data dir {}, env file {})",
        env!("CARGO_PKG_VERSION"),
        bind_addr,
        config.data_dir.display(),
        config.env_file_path.display()
    );

    let mut watch_for_axum = state.shutdown_tx.subscribe();
    let serve_task = tokio::spawn(crate::api::serve(state.clone(), listener, async move {
        while !*watch_for_axum.borrow() {
            if watch_for_axum.changed().await.is_err() {
                break;
            }
        }
    }));
    let mut serve_task = serve_task;
    tokio::pin!(shutdown);
    let mut restart_rx = state.restart_tx.subscribe();
    let restart_wait = async move {
        loop {
            if *restart_rx.borrow() {
                break;
            }
            if restart_rx.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::pin!(restart_wait);

    let (shutdown_requested, restart_requested) = tokio::select! {
        _ = &mut shutdown => (true, false),
        _ = &mut restart_wait => (false, true),
        res = &mut serve_task => {
            // The dashboard listener ended on its own (error or unexpected exit).
            let _ = state.shutdown_tx.send(true);
            state.manager.shutdown().await;
            return match res {
                Ok(Ok(())) => Ok(RunOutcome::Stopped),
                Ok(Err(e)) => Err(format!("dashboard server error: {e}")),
                Err(e) => Err(format!("dashboard server task failed: {e}")),
            };
        }
    };
    if restart_requested {
        tracing::info!("restart requested to apply an update; stopping apps and proxies");
    } else if shutdown_requested {
        tracing::info!("shutdown requested; stopping apps and proxies");
    }

    // 1. End live SSE streams and ask axum to shut down gracefully.
    let _ = state.shutdown_tx.send(true);

    // 2. Give normal in-flight requests a short grace period, then force-close anything left.
    match tokio::time::timeout(SERVER_SHUTDOWN_GRACE, &mut serve_task).await {
        Ok(Ok(Ok(()))) => {}
        Ok(Ok(Err(e))) => tracing::warn!("dashboard server error during shutdown: {e}"),
        Ok(Err(e)) => tracing::warn!("dashboard server task error during shutdown: {e}"),
        Err(_) => {
            serve_task.abort();
            let _ = serve_task.await;
            tracing::warn!("dashboard connections did not finish within {}s; closed them", SERVER_SHUTDOWN_GRACE.as_secs());
        }
    }

    // 3. Stop apps and close app proxy listeners.
    state.manager.shutdown().await;
    if restart_requested {
        tracing::info!("Kriel stopped for update restart");
        Ok(RunOutcome::Restart)
    } else {
        tracing::info!("Kriel stopped");
        Ok(RunOutcome::Stopped)
    }
}
