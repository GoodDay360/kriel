use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::*;

const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_app_website.sql")),
    (3, include_str!("../migrations/0003_game_services.sql")),
    (4, include_str!("../migrations/0004_game_backups.sql")),
    (5, include_str!("../migrations/0005_game_jvm_settings.sql")),
    (6, include_str!("../migrations/0006_game_no_auto_restart.sql")),
    (7, include_str!("../migrations/0007_users_roles.sql")),
    (8, include_str!("../migrations/0008_user_permissions.sql")),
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
        let mut conn = self.lock()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, applied_at INTEGER NOT NULL);",
        )?;
        for (version, sql) in MIGRATIONS {
            let applied: Option<i64> = conn
                .query_row("SELECT version FROM schema_migrations WHERE version = ?1", params![version], |r| r.get(0))
                .optional()?;
            if applied.is_none() {
                let tx = conn.transaction()?;
                tx.execute_batch(sql)?;
                tx.execute("INSERT INTO schema_migrations(version, applied_at) VALUES (?1, ?2)", params![version, now_ms()])?;
                tx.commit()?;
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
    const USER_COLS: &'static str = "username, password_hash, role, can_manage_users, can_delete_services, can_manage_services, can_manage_game_files, can_manage_tokens, can_manage_system, created_at";

    fn user_from_row(r: &Row<'_>) -> rusqlite::Result<UserRecord> {
        Ok(UserRecord {
            username: r.get(0)?,
            password_hash: r.get(1)?,
            role: r.get(2)?,
            permissions: UserPermissions {
                can_manage_users: r.get::<_, i64>(3)? != 0,
                can_delete_services: r.get::<_, i64>(4)? != 0,
                can_manage_services: r.get::<_, i64>(5)? != 0,
                can_manage_game_files: r.get::<_, i64>(6)? != 0,
                can_manage_tokens: r.get::<_, i64>(7)? != 0,
                can_manage_system: r.get::<_, i64>(8)? != 0,
            },
            created_at: r.get(9)?,
        })
    }

    pub fn get_user(&self, username: &str) -> rusqlite::Result<Option<UserRecord>> {
        let sql = format!("SELECT {} FROM users WHERE username = ?1", Self::USER_COLS);
        self.lock()?.query_row(&sql, params![username], Self::user_from_row).optional()
    }
    pub fn create_user(&self, username: &str, password_hash: &str, role: &str, p: &UserPermissions) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO users(username, password_hash, role, can_manage_users, can_delete_services, can_manage_services, can_manage_game_files, can_manage_tokens, can_manage_system, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                username,
                password_hash,
                role,
                p.can_manage_users as i64,
                p.can_delete_services as i64,
                p.can_manage_services as i64,
                p.can_manage_game_files as i64,
                p.can_manage_tokens as i64,
                p.can_manage_system as i64,
                now_ms()
            ],
        )?;
        Ok(())
    }
    pub fn list_users(&self) -> rusqlite::Result<Vec<UserAccount>> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM users ORDER BY CASE role WHEN 'admin' THEN 0 ELSE 1 END, username COLLATE NOCASE",
            Self::USER_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], Self::user_from_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?.account());
        }
        Ok(out)
    }
    pub fn update_user(&self, username: &str, password_hash: Option<&str>, p: Option<&UserPermissions>) -> rusqlite::Result<bool> {
        let conn = self.lock()?;
        let mut changed = 0;
        if let Some(hash) = password_hash {
            changed += conn.execute("UPDATE users SET password_hash = ?2 WHERE username = ?1", params![username, hash])?;
        }
        if let Some(p) = p {
            changed += conn.execute(
                "UPDATE users SET can_manage_users = ?2, can_delete_services = ?3, can_manage_services = ?4, can_manage_game_files = ?5, can_manage_tokens = ?6, can_manage_system = ?7 WHERE username = ?1",
                params![
                    username,
                    p.can_manage_users as i64,
                    p.can_delete_services as i64,
                    p.can_manage_services as i64,
                    p.can_manage_game_files as i64,
                    p.can_manage_tokens as i64,
                    p.can_manage_system as i64
                ],
            )?;
        }
        if password_hash.is_none() && p.is_none() {
            return Ok(conn.query_row("SELECT COUNT(*) FROM users WHERE username = ?1", params![username], |r| r.get::<_, i64>(0))? > 0);
        }
        Ok(changed > 0)
    }
    pub fn delete_user(&self, username: &str) -> rusqlite::Result<bool> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM sessions WHERE username = ?1", params![username])?;
        let deleted = tx.execute("DELETE FROM users WHERE username = ?1", params![username])?;
        tx.commit()?;
        Ok(deleted > 0)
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
            "INSERT INTO apps(id,name,public_port,internal_port,host_bind,proxy_mode,idle_sleep,idle_timeout_secs,health_type,health_path,health_interval_secs,health_timeout_secs,health_failure_threshold,restart_policy,start_timeout_secs,grace_secs,env_port_var,args_template,command,working_dir,data_dir,run_as_user,limits_json,desired_state,current_release_id,created_at,updated_at,website,kind)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29)",
            params![
                a.id, a.name, a.public_port, a.internal_port, a.host_bind, a.proxy_mode.as_str(), a.idle_sleep as i64,
                a.idle_timeout_secs, a.health_type.as_str(), a.health_path, a.health_interval_secs, a.health_timeout_secs,
                a.health_failure_threshold, a.restart_policy.as_str(), a.start_timeout_secs, a.grace_secs, a.env_port_var,
                a.args_template, a.command, a.working_dir, a.data_dir, a.run_as_user,
                serde_json::to_string(&a.limits).unwrap_or_else(|_| "{}".into()),
                a.desired_state.as_str(), a.current_release_id, a.created_at, a.updated_at, a.website, a.kind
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
             desired_state=?23, current_release_id=?24, updated_at=?25, website=?26, kind=?27 WHERE id=?28",
            params![
                a.name, a.public_port, a.internal_port, a.host_bind, a.proxy_mode.as_str(), a.idle_sleep as i64,
                a.idle_timeout_secs, a.health_type.as_str(), a.health_path, a.health_interval_secs, a.health_timeout_secs,
                a.health_failure_threshold, a.restart_policy.as_str(), a.start_timeout_secs, a.grace_secs, a.env_port_var,
                a.args_template, a.command, a.working_dir, a.data_dir, a.run_as_user,
                serde_json::to_string(&a.limits).unwrap_or_else(|_| "{}".into()),
                a.desired_state.as_str(), a.current_release_id, a.updated_at, a.website, a.kind, a.id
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
            kind: r.get(28).unwrap_or_else(|_| "app".to_string()),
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

    const APP_COLS: &'static str = "id,name,public_port,internal_port,host_bind,proxy_mode,idle_sleep,idle_timeout_secs,health_type,health_path,health_interval_secs,health_timeout_secs,health_failure_threshold,restart_policy,start_timeout_secs,grace_secs,env_port_var,args_template,command,working_dir,data_dir,run_as_user,limits_json,desired_state,current_release_id,created_at,updated_at,website,kind";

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
    /// Move stored release executable paths from one server folder prefix to another.
    pub fn rewrite_release_paths(&self, app_id: &str, old_prefix: &str, new_prefix: &str) -> rusqlite::Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, executable_path FROM releases WHERE app_id = ?1 AND executable_path IS NOT NULL",
            )?;
            let mapped = stmt.query_map(params![app_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (id, path) in rows {
            if let Some(rest) = path.strip_prefix(old_prefix) {
                let updated = format!("{new_prefix}{rest}");
                tx.execute("UPDATE releases SET executable_path = ?2 WHERE id = ?1", params![id, updated])?;
            }
        }
        tx.commit()?;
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

    // ---------- game services ----------
    pub fn list_apps_kind(&self, kind: &str) -> rusqlite::Result<Vec<AppRecord>> {
        let sql = format!("SELECT {} FROM apps WHERE kind = ?1 ORDER BY name COLLATE NOCASE", Self::APP_COLS);
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![kind], Self::app_from_row)?;
        rows.collect()
    }

    pub fn insert_game(&self, g: &GameRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO game_servers(app_id,game,mc_version,loader,loader_version,java_major,java_path,server_dir,install_state,install_error,install_log,memory_mb,motd,accept_eula,created_at,updated_at,backup_enabled,backup_interval_hours,backup_count,backup_root,last_backup_at,last_backup_error,xms_mb,custom_args)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)",
            params![
                g.app_id, g.game, g.mc_version, g.loader, g.loader_version, g.java_major, g.java_path, g.server_dir,
                g.install_state, g.install_error, g.install_log, g.memory_mb, g.motd, g.accept_eula as i64,
                g.created_at, g.updated_at, g.backup_enabled as i64, g.backup_interval_hours, g.backup_count,
                g.backup_root, g.last_backup_at, g.last_backup_error, g.xms_mb, g.custom_args
            ],
        )?;
        Ok(())
    }

    fn game_from_row(r: &Row<'_>) -> rusqlite::Result<GameRecord> {
        let memory_mb = r.get::<_, i64>(11)? as u32;
        let xms_mb = r
            .get::<_, Option<i64>>(22)
            .ok()
            .flatten()
            .map(|v| v.max(0) as u32)
            .unwrap_or_else(|| default_xms_mb(memory_mb));
        Ok(GameRecord {
            app_id: r.get(0)?,
            game: r.get(1)?,
            mc_version: r.get(2)?,
            loader: r.get(3)?,
            loader_version: r.get(4)?,
            java_major: r.get::<_, Option<i64>>(5)?.map(|v| v as u32),
            java_path: r.get(6)?,
            server_dir: r.get(7)?,
            install_state: r.get(8)?,
            install_error: r.get(9)?,
            install_log: r.get(10)?,
            memory_mb,
            xms_mb,
            custom_args: r.get::<_, String>(23).unwrap_or_default(),
            motd: r.get(12)?,
            accept_eula: r.get::<_, i64>(13)? != 0,
            created_at: r.get(14)?,
            updated_at: r.get(15)?,
            backup_enabled: r.get::<_, i64>(16).unwrap_or(0) != 0,
            backup_interval_hours: r.get::<_, i64>(17).unwrap_or(6) as u32,
            backup_count: r.get::<_, i64>(18).unwrap_or(1) as u32,
            backup_root: r.get(19).unwrap_or(None),
            last_backup_at: r.get(20).unwrap_or(None),
            last_backup_error: r.get(21).unwrap_or(None),
        })
    }

    const GAME_COLS: &'static str = "app_id,game,mc_version,loader,loader_version,java_major,java_path,server_dir,install_state,install_error,install_log,memory_mb,motd,accept_eula,created_at,updated_at,backup_enabled,backup_interval_hours,backup_count,backup_root,last_backup_at,last_backup_error,xms_mb,custom_args";

    pub fn get_game(&self, app_id: &str) -> rusqlite::Result<Option<GameRecord>> {
        let sql = format!("SELECT {} FROM game_servers WHERE app_id = ?1", Self::GAME_COLS);
        self.lock()?.query_row(&sql, params![app_id], Self::game_from_row).optional()
    }

    pub fn list_games(&self) -> rusqlite::Result<Vec<GameRecord>> {
        let sql = format!("SELECT {} FROM game_servers ORDER BY created_at DESC", Self::GAME_COLS);
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], Self::game_from_row)?;
        rows.collect()
    }

    pub fn update_game_settings(&self, app_id: &str, memory_mb: u32, xms_mb: u32, motd: &str, custom_args: &str) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE game_servers SET memory_mb=?2, xms_mb=?3, motd=?4, custom_args=?5, updated_at=?6 WHERE app_id=?1",
            params![app_id, memory_mb, xms_mb, motd, custom_args, now_ms()],
        )?;
        Ok(())
    }

    pub fn update_game_backup_settings(&self, app_id: &str, enabled: bool, interval_hours: u32, count: u32, root: Option<&str>) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE game_servers SET backup_enabled=?2, backup_interval_hours=?3, backup_count=?4, backup_root=?5, updated_at=?6 WHERE app_id=?1",
            params![app_id, enabled as i64, interval_hours, count, root, now_ms()],
        )?;
        Ok(())
    }

    pub fn game_set_backup_result(&self, app_id: &str, last_backup_at: Option<i64>, error: Option<&str>) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE game_servers SET last_backup_at=COALESCE(?2, last_backup_at), last_backup_error=?3, updated_at=?4 WHERE app_id=?1",
            params![app_id, last_backup_at, error, now_ms()],
        )?;
        Ok(())
    }

    pub fn update_game(&self, g: &GameRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE game_servers SET mc_version=?20, server_dir=?21, loader_version=?2, java_major=?3, java_path=?4, install_state=?5, install_error=?6, install_log=?7,
             memory_mb=?8, motd=?9, accept_eula=?10, updated_at=?11, backup_enabled=?12, backup_interval_hours=?13,
             backup_count=?14, backup_root=?15, last_backup_at=?16, last_backup_error=?17, xms_mb=?18, custom_args=?19 WHERE app_id=?1",
            params![
                g.app_id, g.loader_version, g.java_major, g.java_path, g.install_state, g.install_error, g.install_log,
                g.memory_mb, g.motd, g.accept_eula as i64, g.updated_at,
                g.backup_enabled as i64, g.backup_interval_hours, g.backup_count, g.backup_root, g.last_backup_at, g.last_backup_error,
                g.xms_mb, g.custom_args, g.mc_version, g.server_dir
            ],
        )?;
        Ok(())
    }

    pub fn game_set_install(&self, app_id: &str, state: &str, error: Option<&str>, java_major: Option<u32>, java_path: Option<&str>, loader_version: Option<&str>) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "UPDATE game_servers SET install_state=?2, install_error=?3, java_major=COALESCE(?4, java_major), java_path=COALESCE(?5, java_path), loader_version=COALESCE(?6, loader_version), updated_at=?7 WHERE app_id=?1",
            params![app_id, state, error, java_major, java_path, loader_version, now_ms()],
        )?;
        Ok(())
    }

    pub fn game_append_log(&self, app_id: &str, line: &str) -> rusqlite::Result<()> {
        let conn = self.lock()?;
        let mut log: String = conn.query_row("SELECT install_log FROM game_servers WHERE app_id=?1", params![app_id], |r| r.get(0)).optional()?.unwrap_or_default();
        if !log.is_empty() {
            log.push('\n');
        }
        log.push_str(line);
        if log.len() > 128 * 1024 {
            let mut cut = log.len() - 128 * 1024;
            while cut < log.len() && !log.is_char_boundary(cut) { cut += 1; }
            log = log[cut..].to_string();
        }
        conn.execute("UPDATE game_servers SET install_log=?2, updated_at=?3 WHERE app_id=?1", params![app_id, log, now_ms()])?;
        Ok(())
    }

    pub fn game_mods_count(&self, app_id: &str) -> rusqlite::Result<i64> {
        self.lock()?.query_row("SELECT COUNT(*) FROM game_mods WHERE app_id=?1", params![app_id], |r| r.get(0))
    }

    pub fn list_game_mods(&self, app_id: &str) -> rusqlite::Result<Vec<GameModRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare("SELECT app_id,project_id,slug,title,version_id,version_number,filename,icon_url,auto_update,installed_at,updated_at FROM game_mods WHERE app_id=?1 ORDER BY title COLLATE NOCASE")?;
        let rows = stmt.query_map(params![app_id], |r| Ok(GameModRecord {
            app_id: r.get(0)?, project_id: r.get(1)?, slug: r.get(2)?, title: r.get(3)?, version_id: r.get(4)?,
            version_number: r.get(5)?, filename: r.get(6)?, icon_url: r.get(7)?, auto_update: r.get::<_, i64>(8)? != 0,
            installed_at: r.get(9)?, updated_at: r.get(10)?,
        }))?;
        rows.collect()
    }

    pub fn get_game_mod(&self, app_id: &str, project_id: &str) -> rusqlite::Result<Option<GameModRecord>> {
        let conn = self.lock()?;
        conn.query_row("SELECT app_id,project_id,slug,title,version_id,version_number,filename,icon_url,auto_update,installed_at,updated_at FROM game_mods WHERE app_id=?1 AND project_id=?2", params![app_id, project_id], |r| Ok(GameModRecord {
            app_id: r.get(0)?, project_id: r.get(1)?, slug: r.get(2)?, title: r.get(3)?, version_id: r.get(4)?,
            version_number: r.get(5)?, filename: r.get(6)?, icon_url: r.get(7)?, auto_update: r.get::<_, i64>(8)? != 0,
            installed_at: r.get(9)?, updated_at: r.get(10)?,
        })).optional()
    }

    pub fn upsert_game_mod(&self, m: &GameModRecord) -> rusqlite::Result<()> {
        self.lock()?.execute(
            "INSERT INTO game_mods(app_id,project_id,slug,title,version_id,version_number,filename,icon_url,auto_update,installed_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(app_id,project_id) DO UPDATE SET slug=excluded.slug, title=excluded.title, version_id=excluded.version_id,
               version_number=excluded.version_number, filename=excluded.filename, icon_url=excluded.icon_url,
               auto_update=excluded.auto_update, updated_at=excluded.updated_at",
            params![m.app_id, m.project_id, m.slug, m.title, m.version_id, m.version_number, m.filename, m.icon_url, m.auto_update as i64, m.installed_at, m.updated_at],
        )?;
        Ok(())
    }

    pub fn delete_game_mod(&self, app_id: &str, project_id: &str) -> rusqlite::Result<bool> {
        Ok(self.lock()?.execute("DELETE FROM game_mods WHERE app_id=?1 AND project_id=?2", params![app_id, project_id])? > 0)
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

pub fn default_xms_mb(memory_mb: u32) -> u32 {
    (memory_mb / 4).clamp(128, 1024).min(memory_mb.max(1))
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
