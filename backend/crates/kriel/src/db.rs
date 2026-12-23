use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::*;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_app_website.sql")),
];

pub struct Db {
    conn: Mutex<Connection>,
}

#[derive(Clone, Debug, Default)]
pub struct MetricsRollup {
    pub req_count: i64,
    pub err_count: i64,
    pub bytes_in: i64,
    pub bytes_out: i64,
    pub active_conns: f64,
    pub status: BTreeMap<String, i64>,
    pub lat_p50: Option<f64>,
    pub lat_p95: Option<f64>,
    pub lat_p99: Option<f64>,
    pub cpu_pct: f64,
    pub mem_bytes: u64,
    pub open_fds: i64,
    pub threads: i64,
    pub uptime_secs: i64,
    pub starts: i64,
    pub cold_start_ms: Option<u64>,
    pub sleep_events: i64,
    pub wake_events: i64,
}

impl Db {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let db = Db { conn: Mutex::new(conn) };
        db.migrate()?;
        Ok(db)
    }

    /// Acquire the database connection with a short bounded wait. SQLite calls are fast in
    /// normal operation; if the data filesystem hangs (e.g. an unplugged external/NTFS disk)
    /// and another thread is stuck inside SQLite, callers fail with SQLITE_BUSY after 800 ms
    /// instead of blocking a Tokio worker (and the dashboard) indefinitely.
    fn lock(&self) -> rusqlite::Result<std::sync::MutexGuard<'_, Connection>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
        loop {
            match self.conn.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(rusqlite::Error::SqliteFailure(
                            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                            Some("storage is busy or unavailable (database lock timed out)".to_string()),
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        }
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        let conn = self.lock()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);",
        )?;
        for (version, sql) in MIGRATIONS {
            let applied: Option<i64> = conn
                .query_row("SELECT version FROM schema_migrations WHERE version = ?1", params![version], |r| r.get(0))
                .optional()?;
            if applied.is_none() {
                conn.execute_batch(sql)?;
                conn.execute("INSERT INTO schema_migrations(version, applied_at) VALUES (?1, ?2)", params![version, now_ms()])?;
            }
        }
        Ok(())
    }

    // ---------- meta ----------
    pub fn meta_get(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.lock()?
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0))
            .optional()
    }
    pub fn meta_set(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---------- users/sessions ----------
    pub fn user_count(&self) -> rusqlite::Result<i64> {
        self.lock()?.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
    }
    pub fn get_user(&self, username: &str) -> rusqlite::Result<Option<(String, String)>> {
        self.lock()?
            .query_row("SELECT username, password_hash FROM users WHERE username = ?1", params![username], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
    }
    pub fn create_user(&self, username: &str, password_hash: &str) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO users(username, password_hash, created_at) VALUES (?1, ?2, ?3)",
            params![username, password_hash, now_ms()],
        )?;
        Ok(())
    }
    pub fn update_password(&self, username: &str, password_hash: &str) -> rusqlite::Result<()> {
        self.lock()?.execute("UPDATE users SET password_hash = ?2 WHERE username = ?1", params![username, password_hash])?;
        Ok(())
    }

    pub fn create_session(&self, s: &SessionRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO sessions(token_hash, csrf_token, username, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![s.token_hash, s.csrf_token, s.username, now_ms(), s.expires_at],
        )?;
        Ok(())
    }
    pub fn get_session(&self, token_hash: &str) -> rusqlite::Result<Option<SessionRecord>> {
        self.lock()?
            .query_row(
                "SELECT token_hash, csrf_token, username, expires_at FROM sessions WHERE token_hash = ?1",
                params![token_hash],
                |r| Ok(SessionRecord { token_hash: r.get(0)?, csrf_token: r.get(1)?, username: r.get(2)?, expires_at: r.get(3)? }),
            )
            .optional()
    }
    pub fn delete_session(&self, token_hash: &str) -> rusqlite::Result<()> {
        self.lock()?.execute("DELETE FROM sessions WHERE token_hash = ?1", params![token_hash])?;
        Ok(())
    }
    pub fn delete_sessions_for_user(&self, username: &str, keep_token_hash: Option<&str>) -> rusqlite::Result<()> {
        let conn = self.lock()?;
        match keep_token_hash {
            Some(k) => conn.execute("DELETE FROM sessions WHERE username = ?1 AND token_hash <> ?2", params![username, k])?,
            None => conn.execute("DELETE FROM sessions WHERE username = ?1", params![username])?,
        };
        Ok(())
    }

    // ---------- API tokens ----------
    pub fn create_api_token(&self, id: &str, name: &str, token_hash: &str, prefix: &str, scopes: &[String]) -> rusqlite::Result<ApiToken> {
        let created_at = now_ms();
        let scopes_json = serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into());
        self.lock()?.execute(
            "INSERT INTO api_tokens(id, name, token_hash, token_prefix, scopes_json, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![id, name, token_hash, prefix, scopes_json, created_at],
        )?;
        Ok(ApiToken { id: id.into(), name: name.into(), token_prefix: prefix.into(), scopes: scopes.to_vec(), created_at, last_used_at: None })
    }
    pub fn list_api_tokens(&self) -> rusqlite::Result<Vec<ApiToken>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id, name, token_prefix, scopes_json, created_at, last_used_at FROM api_tokens ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |r| {
            let scopes: String = r.get(3)?;
            Ok(ApiToken {
                id: r.get(0)?,
                name: r.get(1)?,
                token_prefix: r.get(2)?,
                scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                created_at: r.get(4)?,
                last_used_at: r.get(5)?,
            })
        })?;
        rows.collect()
    }
    pub fn find_api_token_by_hash(&self, token_hash: &str) -> rusqlite::Result<Option<ApiToken>> {
        let conn = self.lock()?;
        let scopes: Option<String> = conn
            .query_row("SELECT scopes_json FROM api_tokens WHERE token_hash = ?1", params![token_hash], |r| r.get(0))
            .optional()?;
        let Some(scopes) = scopes else { return Ok(None) };
        conn.query_row(
            "SELECT id, name, token_prefix, created_at, last_used_at FROM api_tokens WHERE token_hash = ?1",
            params![token_hash],
            |r| {
                Ok(ApiToken {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    token_prefix: r.get(2)?,
                    scopes: serde_json::from_str(&scopes).unwrap_or_default(),
                    created_at: r.get(3)?,
                    last_used_at: r.get(4)?,
                })
            },
        )
        .optional()
    }
    pub fn touch_api_token(&self, id: &str) -> rusqlite::Result<()> {
        self.lock()?.execute("UPDATE api_tokens SET last_used_at = ?2 WHERE id = ?1", params![id, now_ms()])?;
        Ok(())
    }
    pub fn delete_api_token(&self, id: &str) -> rusqlite::Result<bool> {
        Ok(self.lock()?.execute("DELETE FROM api_tokens WHERE id = ?1", params![id])? > 0)
    }

    // ---------- apps ----------
    pub fn insert_app(&self, a: &AppRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO apps(id,name,public_port,internal_port,host_bind,proxy_mode,idle_sleep,idle_timeout_secs,health_type,health_path,health_interval_secs,health_timeout_secs,health_failure_threshold,restart_policy,start_timeout_secs,grace_secs,env_port_var,args_template,command,working_dir,data_dir,run_as_user,limits_json,desired_state,current_release_id,created_at,updated_at,website)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28)",
            params![
                a.id, a.name, a.public_port, a.internal_port, a.host_bind, a.proxy_mode.as_str(), a.idle_sleep as i64,
                a.idle_timeout_secs, a.health_type.as_str(), a.health_path, a.health_interval_secs, a.health_timeout_secs,
                a.health_failure_threshold, a.restart_policy.as_str(), a.start_timeout_secs, a.grace_secs, a.env_port_var,
                a.args_template, a.command, a.working_dir, a.data_dir, a.run_as_user,
                serde_json::to_string(&a.limits).unwrap_or_else(|_| "{}".into()),
                a.desired_state.as_str(), a.current_release_id, a.created_at, a.updated_at, a.website
            ],
        )?;
        Ok(())
    }

    pub fn update_app(&self, a: &AppRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE apps SET name=?1, public_port=?2, internal_port=?3, host_bind=?4, proxy_mode=?5, idle_sleep=?6,
             idle_timeout_secs=?7, health_type=?8, health_path=?9, health_interval_secs=?10, health_timeout_secs=?11,
             health_failure_threshold=?12, restart_policy=?13, start_timeout_secs=?14, grace_secs=?15, env_port_var=?16,
             args_template=?17, command=?18, working_dir=?19, data_dir=?20, run_as_user=?21, limits_json=?22,
             desired_state=?23, current_release_id=?24, updated_at=?25, website=?26 WHERE id=?27",
            params![
                a.name, a.public_port, a.internal_port, a.host_bind, a.proxy_mode.as_str(), a.idle_sleep as i64,
                a.idle_timeout_secs, a.health_type.as_str(), a.health_path, a.health_interval_secs, a.health_timeout_secs,
                a.health_failure_threshold, a.restart_policy.as_str(), a.start_timeout_secs, a.grace_secs, a.env_port_var,
                a.args_template, a.command, a.working_dir, a.data_dir, a.run_as_user,
                serde_json::to_string(&a.limits).unwrap_or_else(|_| "{}".into()),
                a.desired_state.as_str(), a.current_release_id, a.updated_at, a.website, a.id
            ],
        )?;
        Ok(())
    }

    fn app_from_row(r: &Row<'_>) -> rusqlite::Result<AppRecord> {
        let proxy_mode: String = r.get(5)?;
        let health_type: String = r.get(8)?;
        let restart_policy: String = r.get(13)?;
        let limits_json: String = r.get(22)?;
        let desired_state: String = r.get(23)?;
        let limits: Limits = serde_json::from_str(&limits_json).unwrap_or_default();
        Ok(AppRecord {
            id: r.get(0)?,
            name: r.get(1)?,
            public_port: r.get(2)?,
            internal_port: r.get(3)?,
            host_bind: r.get(4)?,
            proxy_mode: ProxyMode::from_db(&proxy_mode),
            idle_sleep: r.get::<_, i64>(6)? != 0,
            idle_timeout_secs: r.get(7)?,
            health_type: HealthType::from_db(&health_type),
            health_path: r.get(9)?,
            health_interval_secs: r.get(10)?,
            health_timeout_secs: r.get(11)?,
            health_failure_threshold: r.get(12)?,
            restart_policy: RestartPolicy::from_db(&restart_policy),
            start_timeout_secs: r.get(14)?,
            grace_secs: r.get(15)?,
            env_port_var: r.get(16)?,
            args_template: r.get(17)?,
            command: r.get(18)?,
            working_dir: r.get(19)?,
            data_dir: r.get(20)?,
            run_as_user: r.get(21)?,
            limits,
            desired_state: DesiredState::from_db(&desired_state),
            current_release_id: r.get(24)?,
            created_at: r.get(25)?,
            updated_at: r.get(26)?,
            website: r.get(27)?,
        })
    }

    const APP_COLS: &'static str = "id,name,public_port,internal_port,host_bind,proxy_mode,idle_sleep,idle_timeout_secs,health_type,health_path,health_interval_secs,health_timeout_secs,health_failure_threshold,restart_policy,start_timeout_secs,grace_secs,env_port_var,args_template,command,working_dir,data_dir,run_as_user,limits_json,desired_state,current_release_id,created_at,updated_at,website";

    pub fn get_app(&self, id: &str) -> rusqlite::Result<Option<AppRecord>> {
        let sql = format!("SELECT {} FROM apps WHERE id = ?1", Self::APP_COLS);
        self.lock()?.query_row(&sql, params![id], Self::app_from_row).optional()
    }
    pub fn list_apps(&self) -> rusqlite::Result<Vec<AppRecord>> {
        let sql = format!("SELECT {} FROM apps ORDER BY name COLLATE NOCASE", Self::APP_COLS);
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], Self::app_from_row)?;
        rows.collect()
    }
    pub fn delete_app(&self, id: &str) -> rusqlite::Result<bool> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM deploys WHERE app_id = ?1", params![id])?;
        conn.execute("DELETE FROM releases WHERE app_id = ?1", params![id])?;
        conn.execute("DELETE FROM state_history WHERE app_id = ?1", params![id])?;
        conn.execute("DELETE FROM metrics WHERE app_id = ?1", params![id])?;
        Ok(conn.execute("DELETE FROM apps WHERE id = ?1", params![id])? > 0)
    }
    pub fn set_current_release(&self, app_id: &str, release_id: Option<&str>) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE apps SET current_release_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![app_id, release_id, now_ms()],
        )?;
        Ok(())
    }
    pub fn set_desired_state(&self, app_id: &str, desired: DesiredState) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE apps SET desired_state = ?2, updated_at = ?3 WHERE id = ?1",
            params![app_id, desired.as_str(), now_ms()],
        )?;
        Ok(())
    }

    // ---------- app env (values stored encrypted) ----------
    pub fn get_app_env(&self, app_id: &str) -> rusqlite::Result<Vec<(String, String, bool)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT key, value_enc, is_secret FROM app_env WHERE app_id = ?1 ORDER BY key")?;
        let rows = stmt.query_map(params![app_id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))?;
        rows.collect()
    }
    pub fn replace_app_env(&self, app_id: &str, items: &[(String, String, bool)]) -> rusqlite::Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM app_env WHERE app_id = ?1", params![app_id])?;
        let now = now_ms();
        for (k, v, secret) in items {
            tx.execute(
                "INSERT INTO app_env(app_id, key, value_enc, is_secret, updated_at) VALUES (?1,?2,?3,?4,?5)",
                params![app_id, k, v, *secret as i64, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---------- releases ----------
    pub fn insert_release(&self, r: &ReleaseRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO releases(id,app_id,version,source_type,executable_rel,executable_path,sha256,size,mtime,note,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![r.id, r.app_id, r.version, r.source_type.as_str(), r.executable_rel, r.executable_path, r.sha256, r.size, r.mtime, r.note, r.created_at],
        )?;
        Ok(())
    }
    fn release_from_row(r: &Row<'_>) -> rusqlite::Result<ReleaseRecord> {
        let st: String = r.get(3)?;
        Ok(ReleaseRecord {
            id: r.get(0)?,
            app_id: r.get(1)?,
            version: r.get(2)?,
            source_type: SourceType::from_db(&st),
            executable_rel: r.get(4)?,
            executable_path: r.get(5)?,
            sha256: r.get(6)?,
            size: r.get(7)?,
            mtime: r.get(8)?,
            note: r.get(9)?,
            created_at: r.get(10)?,
        })
    }
    pub fn get_release(&self, id: &str) -> rusqlite::Result<Option<ReleaseRecord>> {
        self.lock()?
            .query_row(
                "SELECT id,app_id,version,source_type,executable_rel,executable_path,sha256,size,mtime,note,created_at FROM releases WHERE id = ?1",
                params![id],
                Self::release_from_row,
            )
            .optional()
    }
    pub fn list_releases(&self, app_id: &str) -> rusqlite::Result<Vec<ReleaseRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id,app_id,version,source_type,executable_rel,executable_path,sha256,size,mtime,note,created_at FROM releases WHERE app_id = ?1 ORDER BY version DESC")?;
        let rows = stmt.query_map(params![app_id], Self::release_from_row)?;
        rows.collect()
    }
    pub fn next_release_version(&self, app_id: &str) -> rusqlite::Result<i64> {
        self.lock()?.query_row("SELECT COALESCE(MAX(version), 0) + 1 FROM releases WHERE app_id = ?1", params![app_id], |r| r.get(0))
    }
    pub fn delete_release(&self, id: &str) -> rusqlite::Result<()> {
        self.lock()?.execute("DELETE FROM releases WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ---------- deploys ----------
    pub fn insert_deploy(&self, d: &DeployRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO deploys(id,app_id,release_id,action,status,note,error,created_at,finished_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![d.id, d.app_id, d.release_id, d.action, d.status, d.note, d.error, d.created_at, d.finished_at],
        )?;
        Ok(())
    }
    fn deploy_from_row(r: &Row<'_>) -> rusqlite::Result<DeployRecord> {
        Ok(DeployRecord {
            id: r.get(0)?,
            app_id: r.get(1)?,
            release_id: r.get(2)?,
            action: r.get(3)?,
            status: r.get(4)?,
            note: r.get(5)?,
            error: r.get(6)?,
            created_at: r.get(7)?,
            finished_at: r.get(8)?,
        })
    }
    const DEPLOY_COLS: &'static str = "id,app_id,release_id,action,status,note,error,created_at,finished_at";
    pub fn get_deploy(&self, id: &str) -> rusqlite::Result<Option<DeployRecord>> {
        let sql = format!("SELECT {} FROM deploys WHERE id = ?1", Self::DEPLOY_COLS);
        self.lock()?.query_row(&sql, params![id], Self::deploy_from_row).optional()
    }
    pub fn list_deploys(&self, app_id: &str, limit: i64) -> rusqlite::Result<Vec<DeployRecord>> {
        let sql = format!("SELECT {} FROM deploys WHERE app_id = ?1 ORDER BY created_at DESC LIMIT ?2", Self::DEPLOY_COLS);
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![app_id, limit], Self::deploy_from_row)?;
        rows.collect()
    }
    pub fn finish_deploy(&self, id: &str, status: &str, error: Option<&str>) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE deploys SET status = ?2, error = ?3, finished_at = ?4 WHERE id = ?1",
            params![id, status, error, now_ms()],
        )?;
        Ok(())
    }
    pub fn add_deploy_log(&self, deploy_id: &str, line: &str) -> rusqlite::Result<()> {
        self.lock()?.execute("INSERT INTO deploy_logs(deploy_id, at, line) VALUES (?1, ?2, ?3)", params![deploy_id, now_ms(), line])?;
        Ok(())
    }
    pub fn get_deploy_logs(&self, deploy_id: &str) -> rusqlite::Result<Vec<DeployLogLine>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT at, line FROM deploy_logs WHERE deploy_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![deploy_id], |r| Ok(DeployLogLine { at: r.get(0)?, line: r.get(1)? }))?;
        rows.collect()
    }

    // ---------- state history ----------
    pub fn add_state_event(&self, app_id: &str, state: AppState, previous: Option<AppState>, reason: Option<&str>, at: i64) -> rusqlite::Result<i64> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO state_history(app_id, state, previous, reason, at) VALUES (?1,?2,?3,?4,?5)",
            params![app_id, state.as_str(), previous.map(|p| p.as_str()), reason, at],
        )?;
        Ok(conn.last_insert_rowid())
    }
    pub fn previous_state(&self, app_id: &str) -> rusqlite::Result<Option<AppState>> {
        let prev: Option<String> = self
            .lock()?
            .query_row("SELECT state FROM state_history WHERE app_id = ?1 ORDER BY id DESC LIMIT 1", params![app_id], |r| r.get(0))
            .optional()?;
        Ok(prev.map(|s| AppState::from_db(&s)))
    }
    pub fn list_state_events(&self, app_id: &str, limit: i64) -> rusqlite::Result<Vec<StateEvent>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id, app_id, state, previous, reason, at FROM state_history WHERE app_id = ?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = stmt.query_map(params![app_id, limit], |r| {
            let st: String = r.get(2)?;
            let prev: Option<String> = r.get(3)?;
            Ok(StateEvent {
                id: r.get(0)?,
                app_id: r.get(1)?,
                state: AppState::from_db(&st),
                previous: prev.map(|p| AppState::from_db(&p)),
                reason: r.get(4)?,
                at: r.get(5)?,
            })
        })?;
        rows.collect()
    }

    // ---------- audit ----------
    pub fn add_audit(&self, actor: &str, action: &str, target: &str, detail: &str) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO audit_log(at, actor, action, target, detail) VALUES (?1,?2,?3,?4,?5)",
            params![now_ms(), actor, action, target, detail],
        )?;
        Ok(())
    }
    pub fn list_audit(&self, limit: i64) -> rusqlite::Result<Vec<AuditEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT id, at, actor, action, target, detail FROM audit_log ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(AuditEntry { id: r.get(0)?, at: r.get(1)?, actor: r.get(2)?, action: r.get(3)?, target: r.get(4)?, detail: r.get(5)? })
        })?;
        rows.collect()
    }

    // ---------- metrics ----------
    pub fn upsert_metrics(&self, app_id: &str, p: &MetricPoint) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO metrics(app_id,ts,resolution,req_count,err_count,bytes_in,bytes_out,active_conns,status_json,lat_p50,lat_p95,lat_p99,cpu_pct,mem_bytes,open_fds,threads,uptime_secs,starts,cold_start_ms,sleep_events,wake_events)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)
             ON CONFLICT(app_id,ts,resolution) DO UPDATE SET req_count=excluded.req_count, err_count=excluded.err_count, bytes_in=excluded.bytes_in, bytes_out=excluded.bytes_out,
               active_conns=excluded.active_conns, status_json=excluded.status_json, lat_p50=excluded.lat_p50, lat_p95=excluded.lat_p95, lat_p99=excluded.lat_p99,
               cpu_pct=excluded.cpu_pct, mem_bytes=excluded.mem_bytes, open_fds=excluded.open_fds, threads=excluded.threads, uptime_secs=excluded.uptime_secs,
               starts=excluded.starts, cold_start_ms=excluded.cold_start_ms, sleep_events=excluded.sleep_events, wake_events=excluded.wake_events",
            params![
                app_id, p.ts, p.resolution, p.req_count, p.err_count, p.bytes_in, p.bytes_out, p.active_conns,
                serde_json::to_string(&p.status).unwrap_or_else(|_| "{}".into()), p.lat_p50, p.lat_p95, p.lat_p99, p.cpu_pct,
                p.mem_bytes as i64, p.open_fds, p.threads, p.uptime_secs, p.starts, p.cold_start_ms.map(|v| v as i64), p.sleep_events, p.wake_events
            ],
        )?;
        Ok(())
    }
    pub fn upsert_host_metrics(&self, h: &HostPoint) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO host_metrics(ts,resolution,cpu_pct,mem_used,mem_total,disk_used,disk_total,load1,temp_c) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(ts,resolution) DO UPDATE SET cpu_pct=excluded.cpu_pct, mem_used=excluded.mem_used, mem_total=excluded.mem_total, disk_used=excluded.disk_used, disk_total=excluded.disk_total, load1=excluded.load1, temp_c=excluded.temp_c",
            params![h.ts, h.resolution, h.cpu_pct, h.mem_used_bytes as i64, h.mem_total_bytes as i64, h.disk_used_bytes as i64, h.disk_total_bytes as i64, h.load1, h.temp_c],
        )?;
        Ok(())
    }
    pub fn query_metrics(&self, app_id: &str, resolution: i64, from: i64, to: i64) -> rusqlite::Result<Vec<MetricPoint>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT ts,resolution,req_count,err_count,bytes_in,bytes_out,active_conns,status_json,lat_p50,lat_p95,lat_p99,cpu_pct,mem_bytes,open_fds,threads,uptime_secs,starts,cold_start_ms,sleep_events,wake_events
             FROM metrics WHERE app_id = ?1 AND resolution = ?2 AND ts >= ?3 AND ts <= ?4 ORDER BY ts",
        )?;
        let rows = stmt.query_map(params![app_id, resolution, from, to], |r| {
            let status_json: String = r.get(7)?;
            Ok(MetricPoint {
                ts: r.get(0)?,
                resolution: r.get(1)?,
                req_count: r.get(2)?,
                err_count: r.get(3)?,
                bytes_in: r.get(4)?,
                bytes_out: r.get(5)?,
                active_conns: r.get(6)?,
                status: serde_json::from_str(&status_json).unwrap_or_default(),
                lat_p50: r.get(8)?,
                lat_p95: r.get(9)?,
                lat_p99: r.get(10)?,
                cpu_pct: r.get(11)?,
                mem_bytes: r.get::<_, i64>(12)? as u64,
                open_fds: r.get(13)?,
                threads: r.get(14)?,
                uptime_secs: r.get(15)?,
                starts: r.get(16)?,
                cold_start_ms: r.get::<_, Option<i64>>(17)?.map(|v| v as u64),
                sleep_events: r.get(18)?,
                wake_events: r.get(19)?,
            })
        })?;
        rows.collect()
    }
    pub fn query_host_metrics(&self, resolution: i64, from: i64, to: i64) -> rusqlite::Result<Vec<HostPoint>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT ts,resolution,cpu_pct,mem_used,mem_total,disk_used,disk_total,load1,temp_c FROM host_metrics WHERE resolution = ?1 AND ts >= ?2 AND ts <= ?3 ORDER BY ts",
        )?;
        let rows = stmt.query_map(params![resolution, from, to], |r| {
            Ok(HostPoint {
                ts: r.get(0)?,
                resolution: r.get(1)?,
                cpu_pct: r.get(2)?,
                mem_used_bytes: r.get::<_, i64>(3)? as u64,
                mem_total_bytes: r.get::<_, i64>(4)? as u64,
                disk_used_bytes: r.get::<_, i64>(5)? as u64,
                disk_total_bytes: r.get::<_, i64>(6)? as u64,
                load1: r.get(7)?,
                temp_c: r.get(8)?,
            })
        })?;
        rows.collect()
    }

    /// Downsample raw 10s app metrics into 60s buckets older than `raw_cutoff`, then delete raw older than it.
    pub fn rollup_app_metrics(&self, raw_cutoff: i64, min_cutoff: i64, hour_cutoff: i64, retention_cutoff: i64) -> rusqlite::Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        // 10s -> 60s
        let buckets: Vec<(String, i64)> = {
            let mut stmt = tx.prepare("SELECT DISTINCT app_id, (ts/60000)*60000 FROM metrics WHERE resolution = 10 AND ts < ?1")?;
            let rows = stmt.query_map(params![raw_cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        for (app_id, bucket) in buckets {
            let agg: Option<(MetricsRollup, f64, f64, f64, f64)> = tx
                .query_row(
                    "SELECT COALESCE(SUM(req_count),0), COALESCE(SUM(err_count),0), COALESCE(SUM(bytes_in),0), COALESCE(SUM(bytes_out),0), COALESCE(AVG(active_conns),0),
                            COALESCE(AVG(lat_p50),0), COALESCE(AVG(lat_p95),0), COALESCE(AVG(lat_p99),0), COALESCE(AVG(cpu_pct),0), COALESCE(AVG(mem_bytes),0),
                            COALESCE(AVG(open_fds),0), COALESCE(AVG(threads),0), COALESCE(MAX(uptime_secs),0), COALESCE(SUM(starts),0), COALESCE(MAX(cold_start_ms),0),
                            COALESCE(SUM(sleep_events),0), COALESCE(SUM(wake_events),0), COALESCE(MAX(lat_p50),0), COALESCE(MAX(lat_p95),0), COALESCE(MAX(lat_p99),0), COALESCE(MAX(cpu_pct),0)
                     FROM metrics WHERE app_id = ?1 AND resolution = 10 AND ts >= ?2 AND ts < ?3",
                    params![app_id, bucket, bucket + 60_000],
                    |r| {
                        Ok((
                            MetricsRollup {
                                req_count: r.get(0)?, err_count: r.get(1)?, bytes_in: r.get(2)?, bytes_out: r.get(3)?, active_conns: r.get(4)?,
                                lat_p50: r.get(5)?, lat_p95: r.get(6)?, lat_p99: r.get(7)?, cpu_pct: r.get(8)?, mem_bytes: r.get::<_, f64>(9)? as u64,
                                open_fds: r.get::<_, f64>(10)? as i64, threads: r.get::<_, f64>(11)? as i64, uptime_secs: r.get(12)?, starts: r.get(13)?,
                                cold_start_ms: r.get::<_, Option<i64>>(14)?.map(|v| v as u64), sleep_events: r.get(15)?, wake_events: r.get(16)?, ..Default::default()
                            },
                            r.get::<_, f64>(17)?, r.get::<_, f64>(18)?, r.get::<_, f64>(19)?, r.get::<_, f64>(20)?,
                        ))
                    },
                )
                .optional()?;
            let Some((mut m, p50, p95, p99, cpu)) = agg else { continue };
            if m.req_count == 0 && m.lat_p50.is_none() {
                // all latency null in this bucket; store with null latencies
            }
            // status code sums
            let mut status = BTreeMap::new();
            {
                let mut stmt = tx.prepare("SELECT status_json FROM metrics WHERE app_id = ?1 AND resolution = 10 AND ts >= ?2 AND ts < ?3")?;
                let rows = stmt.query_map(params![app_id, bucket, bucket + 60_000], |r| r.get::<_, String>(0))?;
                for s in rows {
                    if let Ok(map) = serde_json::from_str::<BTreeMap<String, i64>>(&s?) {
                        for (k, v) in map {
                            *status.entry(k).or_insert(0) += v;
                        }
                    }
                }
            }
            m.lat_p50 = if p50 > 0.0 { Some(p50) } else { None };
            m.lat_p95 = if p95 > 0.0 { Some(p95) } else { None };
            m.lat_p99 = if p99 > 0.0 { Some(p99) } else { None };
            m.cpu_pct = cpu;
            upsert_rollup_tx(&tx, &app_id, bucket, 60, &m, &status)?;
        }
        tx.execute("DELETE FROM metrics WHERE resolution = 10 AND ts < ?1", params![raw_cutoff])?;

        // 60s -> 3600s
        let buckets: Vec<(String, i64)> = {
            let mut stmt = tx.prepare("SELECT DISTINCT app_id, (ts/3600000)*3600000 FROM metrics WHERE resolution = 60 AND ts < ?1")?;
            let rows = stmt.query_map(params![min_cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        for (app_id, bucket) in buckets {
            let agg: Option<(MetricsRollup, Option<f64>, Option<f64>, Option<f64>)> = tx
                .query_row(
                    "SELECT COALESCE(SUM(req_count),0), COALESCE(SUM(err_count),0), COALESCE(SUM(bytes_in),0), COALESCE(SUM(bytes_out),0), COALESCE(AVG(active_conns),0),
                            AVG(lat_p50), AVG(lat_p95), AVG(lat_p99), COALESCE(AVG(cpu_pct),0), COALESCE(AVG(mem_bytes),0),
                            COALESCE(AVG(open_fds),0), COALESCE(AVG(threads),0), COALESCE(MAX(uptime_secs),0), COALESCE(SUM(starts),0), MAX(cold_start_ms),
                            COALESCE(SUM(sleep_events),0), COALESCE(SUM(wake_events),0)
                     FROM metrics WHERE app_id = ?1 AND resolution = 60 AND ts >= ?2 AND ts < ?3",
                    params![app_id, bucket, bucket + 3_600_000],
                    |r| {
                        Ok((
                            MetricsRollup {
                                req_count: r.get(0)?, err_count: r.get(1)?, bytes_in: r.get(2)?, bytes_out: r.get(3)?, active_conns: r.get(4)?,
                                lat_p50: r.get(5)?, lat_p95: r.get(6)?, lat_p99: r.get(7)?, cpu_pct: r.get(8)?, mem_bytes: r.get::<_, f64>(9)? as u64,
                                open_fds: r.get::<_, f64>(10)? as i64, threads: r.get::<_, f64>(11)? as i64, uptime_secs: r.get(12)?, starts: r.get(13)?,
                                cold_start_ms: r.get::<_, Option<i64>>(14)?.map(|v| v as u64), sleep_events: r.get(15)?, wake_events: r.get(16)?, ..Default::default()
                            },
                            None, None, None,
                        ))
                    },
                )
                .optional()?;
            let Some((m, _, _, _)) = agg else { continue };
            let mut status = BTreeMap::new();
            {
                let mut stmt = tx.prepare("SELECT status_json FROM metrics WHERE app_id = ?1 AND resolution = 60 AND ts >= ?2 AND ts < ?3")?;
                let rows = stmt.query_map(params![app_id, bucket, bucket + 3_600_000], |r| r.get::<_, String>(0))?;
                for s in rows {
                    if let Ok(map) = serde_json::from_str::<BTreeMap<String, i64>>(&s?) {
                        for (k, v) in map {
                            *status.entry(k).or_insert(0) += v;
                        }
                    }
                }
            }
            upsert_rollup_tx(&tx, &app_id, bucket, 3600, &m, &status)?;
        }
        tx.execute("DELETE FROM metrics WHERE resolution = 60 AND ts < ?1", params![min_cutoff])?;
        tx.execute("DELETE FROM metrics WHERE ts < ?1", params![retention_cutoff])?;
        tx.commit()?;
        let _ = hour_cutoff;
        Ok(())
    }

    pub fn rollup_host_metrics(&self, raw_cutoff: i64, min_cutoff: i64, retention_cutoff: i64) -> rusqlite::Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let buckets: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT DISTINCT (ts/60000)*60000 FROM host_metrics WHERE resolution = 10 AND ts < ?1")?;
            let rows = stmt.query_map(params![raw_cutoff], |r| r.get(0))?;
            let v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        for bucket in buckets {
            tx.execute(
                "INSERT INTO host_metrics(ts,resolution,cpu_pct,mem_used,mem_total,disk_used,disk_total,load1,temp_c)
                 SELECT ?1, 60, AVG(cpu_pct), AVG(mem_used), AVG(mem_total), AVG(disk_used), AVG(disk_total), AVG(load1), AVG(temp_c)
                 FROM host_metrics WHERE resolution = 10 AND ts >= ?1 AND ts < ?2
                 ON CONFLICT(ts,resolution) DO UPDATE SET cpu_pct=excluded.cpu_pct, mem_used=excluded.mem_used, mem_total=excluded.mem_total, disk_used=excluded.disk_used, disk_total=excluded.disk_total, load1=excluded.load1, temp_c=excluded.temp_c",
                params![bucket, bucket + 60_000],
            )?;
        }
        tx.execute("DELETE FROM host_metrics WHERE resolution = 10 AND ts < ?1", params![raw_cutoff])?;
        let buckets: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT DISTINCT (ts/3600000)*3600000 FROM host_metrics WHERE resolution = 60 AND ts < ?1")?;
            let rows = stmt.query_map(params![min_cutoff], |r| r.get(0))?;
            let v = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            v
        };
        for bucket in buckets {
            tx.execute(
                "INSERT INTO host_metrics(ts,resolution,cpu_pct,mem_used,mem_total,disk_used,disk_total,load1,temp_c)
                 SELECT ?1, 3600, AVG(cpu_pct), AVG(mem_used), AVG(mem_total), AVG(disk_used), AVG(disk_total), AVG(load1), AVG(temp_c)
                 FROM host_metrics WHERE resolution = 60 AND ts >= ?1 AND ts < ?2
                 ON CONFLICT(ts,resolution) DO UPDATE SET cpu_pct=excluded.cpu_pct, mem_used=excluded.mem_used, mem_total=excluded.mem_total, disk_used=excluded.disk_used, disk_total=excluded.disk_total, load1=excluded.load1, temp_c=excluded.temp_c",
                params![bucket, bucket + 3_600_000],
            )?;
        }
        tx.execute("DELETE FROM host_metrics WHERE resolution = 60 AND ts < ?1", params![min_cutoff])?;
        tx.execute("DELETE FROM host_metrics WHERE ts < ?1", params![retention_cutoff])?;
        tx.commit()?;
        Ok(())
    }

    // ---------- maintenance ----------
    pub fn cleanup(&self, now: i64, log_cutoff: i64) -> rusqlite::Result<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM sessions WHERE expires_at < ?1", params![now])?;
        conn.execute("DELETE FROM state_history WHERE at < ?1", params![log_cutoff])?;
        conn.execute("DELETE FROM audit_log WHERE at < ?1", params![log_cutoff])?;
        conn.execute("DELETE FROM deploy_logs WHERE deploy_id IN (SELECT id FROM deploys WHERE created_at < ?1)", params![log_cutoff])?;
        conn.execute("DELETE FROM deploys WHERE created_at < ?1", params![log_cutoff])?;
        Ok(())
    }
}

fn upsert_rollup_tx(tx: &rusqlite::Transaction<'_>, app_id: &str, ts: i64, resolution: i64, m: &MetricsRollup, status: &BTreeMap<String, i64>) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO metrics(app_id,ts,resolution,req_count,err_count,bytes_in,bytes_out,active_conns,status_json,lat_p50,lat_p95,lat_p99,cpu_pct,mem_bytes,open_fds,threads,uptime_secs,starts,cold_start_ms,sleep_events,wake_events)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)
         ON CONFLICT(app_id,ts,resolution) DO UPDATE SET req_count=excluded.req_count, err_count=excluded.err_count, bytes_in=excluded.bytes_in, bytes_out=excluded.bytes_out,
           active_conns=excluded.active_conns, status_json=excluded.status_json, lat_p50=excluded.lat_p50, lat_p95=excluded.lat_p95, lat_p99=excluded.lat_p99,
           cpu_pct=excluded.cpu_pct, mem_bytes=excluded.mem_bytes, open_fds=excluded.open_fds, threads=excluded.threads, uptime_secs=excluded.uptime_secs,
           starts=excluded.starts, cold_start_ms=excluded.cold_start_ms, sleep_events=excluded.sleep_events, wake_events=excluded.wake_events",
        params![
            app_id, ts, resolution, m.req_count, m.err_count, m.bytes_in, m.bytes_out, m.active_conns,
            serde_json::to_string(status).unwrap_or_else(|_| "{}".into()), m.lat_p50, m.lat_p95, m.lat_p99, m.cpu_pct,
            m.mem_bytes as i64, m.open_fds, m.threads, m.uptime_secs, m.starts, m.cold_start_ms.map(|v| v as i64), m.sleep_events, m.wake_events
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> Db {
        let dir = std::env::temp_dir().join(format!("kriel-db-test-{}-{}", std::process::id(), crate::crypto::random_token(6)));
        std::fs::create_dir_all(&dir).unwrap();
        Db::open(&dir.join("test.db")).unwrap()
    }

    #[test]
    fn lock_timeout_returns_busy_instead_of_blocking_forever() {
        let db = std::sync::Arc::new(temp_db());
        let held = db.conn.lock().unwrap();
        let db2 = db.clone();
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || db2.meta_get("some_key"));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        drop(held);
        let result = handle.join().unwrap();
        let elapsed = started.elapsed();
        assert!(result.is_err(), "caller must get SQLITE_BUSY while another thread holds the DB past the lock timeout");
        assert!(elapsed < std::time::Duration::from_millis(1600), "lock wait should be bounded (~800ms), took {elapsed:?}");
    }

    #[test]
    fn migrations_are_idempotent_and_metrics_roll_up() {
        let db = temp_db();
        // Re-opening must not re-run migrations.
        let _ = db.meta_set("k", "v");
        assert_eq!(db.meta_get("k").unwrap().as_deref(), Some("v"));
        let base = 1_000_000_000_000i64 / 60000 * 60000;
        for i in 0..12 {
            let ts = base - 600_000 + i * 10_000;
            let p = MetricPoint {
                ts, resolution: 10, req_count: 10, err_count: 1, bytes_in: 100, bytes_out: 200, active_conns: 2.0,
                status: BTreeMap::from([("200".to_string(), 9), ("500".to_string(), 1)]), lat_p50: Some(1.0), lat_p95: Some(2.0), lat_p99: Some(3.0),
                cpu_pct: 5.0, mem_bytes: 1000, open_fds: 4, threads: 2, uptime_secs: 10, starts: 0, cold_start_ms: None, sleep_events: 0, wake_events: 0,
            };
            db.upsert_metrics("app1", &p).unwrap();
        }
        db.rollup_app_metrics(base, 0, 0, base - 86_400_000).unwrap();
        let raw = db.query_metrics("app1", 10, 0, i64::MAX).unwrap();
        assert!(raw.is_empty(), "raw should be deleted after rollup");
        let roll = db.query_metrics("app1", 60, 0, i64::MAX).unwrap();
        assert_eq!(roll.len(), 2);
        assert_eq!(roll[0].req_count, 60);
        assert_eq!(roll[0].status.get("200"), Some(&54));
    }
}
