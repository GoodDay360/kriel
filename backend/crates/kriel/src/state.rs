use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use tokio::sync::broadcast;

use crate::auth::{LoginLimiter, hash_password};
use crate::config::Config;
use crate::crypto::{Crypto, random_token};
use crate::db::Db;
use crate::models::*;
use crate::platform;
use crate::supervisor::AppManager;

#[derive(Clone, Debug)]
pub enum ServerEvent {
    State(StateEvent),
    Deploy { app_id: String, deploy_id: String, status: String },
}

pub struct AppState {
    pub config: Config,
    pub db: Db,
    pub crypto: Crypto,
    pub secret_key_was_generated: bool,
    pub env_file_path: PathBuf,
    pub login_limiter: LoginLimiter,
    pub manager: Arc<AppManager>,
    pub host_metrics: Arc<platform::HostMetricsSource>,
    pub events_tx: broadcast::Sender<ServerEvent>,
    /// Flipped to true during graceful shutdown so open SSE streams end immediately.
    pub shutdown_tx: tokio::sync::watch::Sender<bool>,
    /// Flipped to true when Kriel should stop and restart itself (self-update).
    pub restart_tx: tokio::sync::watch::Sender<bool>,
    pub started_at: i64,
    pub data_version: &'static str,
}

impl AppState {
    pub fn new(config: Config) -> Result<Arc<Self>, String> {
        let base = &config.data_dir;
        for sub in ["", "releases", "app-data", "uploads", "logs", "logs/apps", "run"] {
            let p = if sub.is_empty() { base.clone() } else { base.join(sub) };
            std::fs::create_dir_all(&p).map_err(|e| format!("cannot create data folder {}: {e}", p.display()))?;
        }
        let db_path = base.join("kriel.db");
        let db = Db::open(&db_path).map_err(|e| format!("cannot open SQLite database {}: {e}", db_path.display()))?;

        // Master key: explicit env wins, otherwise reuse the generated key stored in the DB,
        // otherwise generate one on first run and tell the operator to save it.
        let (crypto, secret_key_was_generated) = if let Some(k) = &config.secret_key {
            (Crypto::from_secret(k), false)
        } else if let Some(k) = db.meta_get("generated_secret_key").map_err(|e| e.to_string())? {
            (Crypto::from_secret(&k), true)
        } else {
            let key = random_token(32);
            db.meta_set("generated_secret_key", &key).map_err(|e| e.to_string())?;
            tracing::warn!(
                "KRIEL_SECRET_KEY is not set. Generated a master key and stored a copy in the database. Save this line in backend/.env so secrets stay decryptable if the database is moved: KRIEL_SECRET_KEY={key}"
            );
            (Crypto::from_secret(&key), true)
        };

        // Admin bootstrap: only when there is no account yet.
        let user_count = db.user_count().map_err(|e| e.to_string())?;
        if user_count == 0 {
            if let Some(pw) = &config.admin_password {
                let hash = hash_password(pw).map_err(|e| format!("cannot hash KRIEL_ADMIN_PASSWORD: {e}"))?;
                db.create_user(&config.admin_user, &hash, "admin", &UserPermissions::all()).map_err(|e| e.to_string())?;
                tracing::info!("created initial admin account '{}' from KRIEL_ADMIN_PASSWORD; remove that variable from backend/.env", config.admin_user);
            } else {
                tracing::info!("no admin account exists yet; open the dashboard to finish first-run setup");
            }
        } else {
            if config.admin_password.is_some() {
                tracing::warn!("KRIEL_ADMIN_PASSWORD is still set in the environment/.env but it is only used on first run; remove it (KRIEL_ADMIN_USER is ignored too)");
            }
        }

        let (events_tx, _) = broadcast::channel(1024);
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        let (restart_tx, _) = tokio::sync::watch::channel(false);
        let host_metrics = Arc::new(platform::HostMetricsSource::new(&config.data_dir));
        let state = Arc::new_cyclic(|weak: &Weak<AppState>| {
            let manager = Arc::new(AppManager::new(weak.clone()));
            AppState {
                config: config.clone(),
                db,
                crypto,
                secret_key_was_generated,
                env_file_path: config.env_file_path.clone(),
                login_limiter: LoginLimiter::new(),
                manager,
                host_metrics,
                events_tx,
                shutdown_tx,
                restart_tx,
                started_at: now_ms(),
                data_version: env!("CARGO_PKG_VERSION"),
            }
        });
        Ok(state)
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.config.data_dir.join("logs").join("apps")
    }
    pub fn releases_dir(&self) -> PathBuf {
        self.config.data_dir.join("releases")
    }
    pub fn uploads_dir(&self) -> PathBuf {
        self.config.data_dir.join("uploads")
    }
    pub fn app_data_root(&self) -> PathBuf {
        self.config.data_dir.join("app-data")
    }

    pub fn setup_required(&self) -> bool {
        self.db.user_count().map(|c| c == 0).unwrap_or(false)
    }

    pub fn audit(&self, actor: &str, action: &str, target: &str, detail: &str) {
        if let Err(e) = self.db.add_audit(actor, action, target, detail) {
            tracing::warn!("failed to write audit log: {e}");
        }
    }

    pub fn emit(&self, ev: ServerEvent) {
        let _ = self.events_tx.send(ev);
    }

    pub fn shutdown_sender(&self) -> tokio::sync::watch::Sender<bool> {
        self.shutdown_tx.clone()
    }

    pub fn request_restart(&self) {
        let _ = self.restart_tx.send(true);
    }

    pub fn host_live(&self) -> HostLive {
        let hp = self.host_metrics.sample(&self.config.data_dir);
        let disks = self.host_metrics.disks();
        let (apps, running) = self.manager.counts();
        crate::metrics::host_point_to_live(&hp, &disks, apps, running, platform::host_uptime_secs())
    }

    /// One-time firewall guidance for the dashboard and README surfaces.
    pub fn firewall_info(&self) -> FirewallInfo {
        crate::exec_check::host_firewall_command(self.config.public_port_range, None)
    }

    pub fn features(&self) -> Features {
        platform::features()
    }

    /// Read-only values of backend/.env for Settings, including generated secret state.
    pub fn settings_env(&self) -> SettingsEnv {
        SettingsEnv {
            env_file_path: self.env_file_path.display().to_string(),
            restart_note: "These values come from backend/.env (or real environment variables). They are read-only here: edit backend/.env and restart Kriel to change them.".into(),
            values: self.config.settings_values(true),
        }
    }

    pub fn env_encryption_health(&self) -> bool {
        self.db.meta_get("generated_secret_key").ok().flatten().is_some() || self.config.secret_key.is_some()
    }

    pub fn status_map(&self, app_id: &str) -> BTreeMap<String, i64> {
        let _ = app_id;
        BTreeMap::new()
    }
}
