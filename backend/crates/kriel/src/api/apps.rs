use std::collections::BTreeMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::error::ApiError;
use crate::models::*;
use crate::platform;
use crate::proxy;
use crate::state::AppState as ServerState;

use super::{require_admin, require_delete_services, require_manage_services, ApiJson, AuthCtx};

const MASK: &str = "••••••••";

#[derive(Debug, Clone)]
pub struct BuiltApp {
    pub record: AppRecord,
    pub env: Vec<(String, String, bool)>,
}

fn validate_name(name: &str) -> Result<String, ApiError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 {
        return Err(ApiError::validation("app name must be 1-64 characters"));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) || n.starts_with('.') || n.starts_with('-') {
        return Err(ApiError::validation("app name may only contain letters, digits, '.', '-' and '_' and must start with a letter or digit"));
    }
    Ok(n.to_string())
}

pub fn validate_env_key(k: &str) -> Result<(), ApiError> {
    let mut chars = k.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return Err(ApiError::validation(format!("invalid env var name '{k}': must start with a letter or underscore"))),
    }
    if k.len() > 128 || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(ApiError::validation(format!("invalid env var name '{k}': use letters, digits and underscores only")));
    }
    Ok(())
}

fn validate_env_items(items: &[EnvItem]) -> Result<Vec<(String, String, bool)>, ApiError> {
    let mut map: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for it in items {
        let key = it.key.trim().to_string();
        validate_env_key(&key)?;
        if it.value.len() > 64 * 1024 {
            return Err(ApiError::validation(format!("env var '{key}' is too large (max 64KB)")));
        }
        if it.value.contains('\0') {
            return Err(ApiError::validation(format!("env var '{key}' contains a NUL byte")));
        }
        map.insert(key, (it.value.clone(), it.is_secret));
    }
    Ok(map.into_iter().map(|(k, (v, s))| (k, v, s)).collect())
}

fn validate_common_fields(
    state: &ServerState,
    name: &str,
    public_port: u16,
    internal_port: u16,
    health_type: HealthType,
    health_path: Option<&str>,
    health_interval_secs: u32,
    health_timeout_secs: u32,
    health_failure_threshold: u32,
    idle_timeout_secs: u32,
    start_timeout_secs: u32,
    grace_secs: u32,
    env_port_var: &str,
    args_template: &str,
    run_as_user: Option<&str>,
    limits: &Limits,
    exclude_app: Option<&str>,
) -> Result<(), ApiError> {
    let _ = validate_name(name)?;
    let (pmin, pmax) = state.config.public_port_range;
    let _ = (pmin, pmax); // public ports outside the range are allowed with a dashboard warning
    if public_port == 0 {
        return Err(ApiError::validation("public_port must be 1-65535"));
    }
    let (imin, imax) = state.config.internal_port_range;
    if internal_port < imin || internal_port > imax {
        return Err(ApiError::validation(format!(
            "internal_port {internal_port} is outside KRIEL_INTERNAL_PORT_RANGE {imin}-{imax}"
        )));
    }
    let apps = state.db.list_apps()?;
    for other in apps {
        if Some(other.id.as_str()) == exclude_app {
            continue;
        }
        if other.public_port == public_port {
            return Err(ApiError::conflict(format!("public port {public_port} is already assigned to app '{}'", other.name)));
        }
        if other.internal_port == public_port {
            return Err(ApiError::conflict(format!("public port {public_port} is already used as the internal port of app '{}'", other.name)));
        }
        if other.internal_port == internal_port {
            return Err(ApiError::conflict(format!("internal port {internal_port} is already assigned to app '{}'", other.name)));
        }
        if other.public_port == internal_port {
            return Err(ApiError::conflict(format!("internal port {internal_port} is already used as the public port of app '{}'", other.name)));
        }
    }
    // The internal port must really be free unless this app already owns it (update without changing it).
    let own_internal = exclude_app.and_then(|id| state.db.get_app(id).ok().flatten()).map(|a| a.internal_port == internal_port).unwrap_or(false);
    if !own_internal && std::net::TcpListener::bind(("127.0.0.1", internal_port)).is_err() {
        return Err(ApiError::port_in_use(format!(
            "internal port {internal_port} is already in use by another program (it must be free on 127.0.0.1)"
        )));
    }
    if health_type == HealthType::Http {
        let p = health_path.unwrap_or("");
        if !p.starts_with('/') {
            return Err(ApiError::validation("health_path must start with '/' when health_type is http"));
        }
    } else if let Some(p) = health_path {
        if !p.is_empty() && !p.starts_with('/') {
            return Err(ApiError::validation("health_path must start with '/'"));
        }
    }
    if let Some(p) = health_path {
        if p.len() > 512 || p.contains('\0') || p.chars().any(|c| c.is_whitespace()) {
            return Err(ApiError::validation("health_path must be at most 512 characters without whitespace"));
        }
    }
    if !(1..=86400).contains(&health_interval_secs) {
        return Err(ApiError::validation("health_interval_secs must be between 1 and 86400"));
    }
    if !(1..=300).contains(&health_timeout_secs) {
        return Err(ApiError::validation("health_timeout_secs must be between 1 and 300"));
    }
    if !(1..=100).contains(&health_failure_threshold) {
        return Err(ApiError::validation("health_failure_threshold must be between 1 and 100"));
    }
    if !(1..=2_592_000).contains(&idle_timeout_secs) {
        return Err(ApiError::validation("idle_timeout_secs must be between 1 and 2592000 (30 days)"));
    }
    if !(1..=600).contains(&start_timeout_secs) {
        return Err(ApiError::validation("start_timeout_secs must be between 1 and 600"));
    }
    if !(1..=300).contains(&grace_secs) {
        return Err(ApiError::validation("grace_secs must be between 1 and 300"));
    }
    validate_env_key(env_port_var)?;
    if args_template.len() > 4096 || args_template.contains('\0') {
        return Err(ApiError::validation("args_template must be at most 4096 characters without NUL bytes"));
    }
    if let Some(u) = run_as_user {
        if !platform::RUN_AS_SUPPORTED {
            return Err(ApiError::validation(platform::features().run_as_user_note.unwrap_or_else(|| "run-as user is not supported on this platform".into())));
        }
        if u.is_empty() || u.len() > 64 || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ApiError::validation("run_as_user must be 1-64 characters without whitespace"));
        }
        if let Err(e) = platform::validate_run_as_user(u) {
            return Err(ApiError::validation(format!("run_as_user '{u}' is not usable: {e}")));
        }
    }
    if limits.memory_mb.is_some() || limits.cpu_quota_pct.is_some() {
        if !platform::LIMITS_SUPPORTED {
            return Err(ApiError::validation(platform::features().resource_limits_note.unwrap_or_else(|| "resource limits are not supported on this platform".into())));
        }
        if let Some(m) = limits.memory_mb {
            if m == 0 || m > 1_048_576 {
                return Err(ApiError::validation("limits.memory_mb must be between 1 and 1048576"));
            }
        }
        let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1).max(1);
        if let Some(c) = limits.cpu_quota_pct {
            if c == 0 || c as u64 > 100 * cores * 4 {
                return Err(ApiError::validation(format!("limits.cpu_quota_pct must be between 1 and {}", 100 * cores * 4)));
            }
        }
    }
    Ok(())
}

fn resolve_storage_path(state: &ServerState, p: &str) -> Result<PathBuf, ApiError> {
    let pb = PathBuf::from(p.trim());
    if pb.as_os_str().is_empty() {
        return Err(ApiError::validation("path must not be empty"));
    }
    if pb.is_absolute() {
        Ok(pb)
    } else {
        Ok(state.config.data_dir.join(pb))
    }
}

fn normalized_opt(s: &Option<String>) -> Option<String> {
    s.as_ref().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Optional app website. Empty clears it; bare hosts get `https://`; only http(s) URLs are accepted.
fn normalize_website(input: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(raw) = input else { return Ok(None) };
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if s.len() > 2048 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::validation("website must be at most 2048 characters without whitespace"));
    }
    let candidate = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let lower = candidate.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(ApiError::validation("website must be an http:// or https:// URL (for example https://example.com)"));
    }
    let rest = candidate.split_once("://").map(|(_, r)| r).unwrap_or("");
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with(':') {
        return Err(ApiError::validation("website must include a host, for example https://example.com"));
    }
    Ok(Some(candidate))
}

pub fn build_create_record(state: &ServerState, input: AppCreate) -> Result<BuiltApp, ApiError> {
    let name = validate_name(&input.name)?;
    let apps = state.db.list_apps()?;
    if apps.iter().any(|a| a.name.eq_ignore_ascii_case(&name)) {
        return Err(ApiError::conflict(format!("an app named '{name}' already exists")));
    }
    let public_port = match input.public_port {
        Some(p) => p,
        None => state.manager.next_public_port(state).ok_or_else(|| ApiError::validation("no free public port in KRIEL_PUBLIC_PORT_RANGE"))?,
    };
    let internal_port = match input.internal_port {
        Some(p) => p,
        None => state.manager.next_internal_port(state, &[public_port]).ok_or_else(|| ApiError::validation("no free internal port in KRIEL_INTERNAL_PORT_RANGE"))?,
    };
    let proxy_mode = input.proxy_mode.unwrap_or(ProxyMode::Http);
    let idle_sleep = input.idle_sleep.unwrap_or(true);
    let idle_timeout_secs = input.idle_timeout_secs.unwrap_or(600);
    let health_type = input.health_type.unwrap_or(HealthType::Tcp);
    let health_path = normalized_opt(&input.health_path).or_else(|| if health_type == HealthType::Http { Some("/health".into()) } else { None });
    let health_interval_secs = input.health_interval_secs.unwrap_or(15);
    let health_timeout_secs = input.health_timeout_secs.unwrap_or(3);
    let health_failure_threshold = input.health_failure_threshold.unwrap_or(3);
    let restart_policy = input.restart_policy.unwrap_or(RestartPolicy::OnFailure);
    let start_timeout_secs = input.start_timeout_secs.unwrap_or(30);
    let grace_secs = input.grace_secs.unwrap_or(10);
    let env_port_var = input.env_port_var.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "PORT".into());
    let args_template = input.args_template.unwrap_or_default();
    let command = normalized_opt(&input.command);
    let working_dir = normalized_opt(&input.working_dir);
    let run_as_user = normalized_opt(&input.run_as_user);
    let limits = input.limits.unwrap_or_default();
    let website = normalize_website(input.website.as_deref())?;
    validate_common_fields(
        state,
        &name,
        public_port,
        internal_port,
        health_type,
        health_path.as_deref(),
        health_interval_secs,
        health_timeout_secs,
        health_failure_threshold,
        idle_timeout_secs,
        start_timeout_secs,
        grace_secs,
        &env_port_var,
        &args_template,
        run_as_user.as_deref(),
        &limits,
        None,
    )?;
    if let Some(wd) = &working_dir {
        if !FsPath::new(wd).is_dir() {
            return Err(ApiError::validation(format!("working_dir '{wd}' does not exist or is not a folder")));
        }
    }
    let id = crate::crypto::random_id("app");
    let data_dir = match normalized_opt(&input.data_dir) {
        Some(d) => resolve_storage_path(state, &d)?,
        None => state.app_data_root().join(&id),
    };
    let env = validate_env_items(&input.env)?;
    std::fs::create_dir_all(&data_dir).map_err(|e| ApiError::validation(format!("cannot create data folder {}: {e}", data_dir.display())))?;
    let now = now_ms();
    let record = AppRecord {
        id,
        kind: "app".into(),
        name,
        public_port,
        internal_port,
        host_bind: "0.0.0.0".into(),
        proxy_mode,
        idle_sleep,
        idle_timeout_secs,
        health_type,
        health_path,
        health_interval_secs,
        health_timeout_secs,
        health_failure_threshold,
        restart_policy,
        start_timeout_secs,
        grace_secs,
        env_port_var,
        args_template,
        command,
        working_dir,
        data_dir: data_dir.display().to_string(),
        run_as_user,
        limits,
        desired_state: DesiredState::Running,
        current_release_id: None,
        website,
        created_at: now,
        updated_at: now,
    };
    Ok(BuiltApp { record, env })
}

fn insert_env(state: &ServerState, app_id: &str, env: &[(String, String, bool)]) -> Result<(), ApiError> {
    let encrypted: Vec<(String, String, bool)> = env.iter().map(|(k, v, s)| (k.clone(), state.crypto.encrypt(v), *s)).collect();
    state.db.replace_app_env(app_id, &encrypted)?;
    Ok(())
}

/// Core app creation used by the API and the systemd importer: validates, stores, binds the proxy
/// and creates the runtime. Rolls back everything if the public port cannot be bound.
pub async fn create_app_core(state: &Arc<ServerState>, input: AppCreate, actor: &str) -> Result<AppRecord, ApiError> {
    create_app_core_kind(state, input, actor, "app").await
}

/// Same as `create_app_core` but records the service kind ("app" or "game").
pub async fn create_app_core_kind(state: &Arc<ServerState>, input: AppCreate, actor: &str, kind: &str) -> Result<AppRecord, ApiError> {
    let built = build_create_record(state, input)?;
    let mut record = built.record.clone();
    record.kind = kind.to_string();
    state.db.insert_app(&record)?;
    if let Err(e) = insert_env(state, &record.id, &built.env) {
        let _ = state.db.delete_app(&record.id);
        return Err(e);
    }
    let rt = state.manager.ensure_runtime(&record);
    match proxy::bind_proxy(state, &rt, &record.host_bind, record.public_port, record.proxy_mode, rt.target_port.clone()).await {
        Ok(handle) => {
            *rt.proxy.lock().await = Some(handle);
        }
        Err(e) => {
            state.manager.remove_app_runtime(&record.id).await;
            let _ = state.db.delete_app(&record.id);
            if record.data_dir.starts_with(state.app_data_root().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_dir_all(&record.data_dir);
            }
            return Err(ApiError::port_in_use(format!(
                "cannot bind public port {} on {}: {} (choose another port)",
                record.public_port, record.host_bind, e.message
            )));
        }
    }
    state.manager.initialize_state(&rt, AppState::Stopped, "created; waiting for first deploy");
    state.audit(actor, "app.created", &record.name, &format!("id={} public_port={} internal_port={} proxy_mode={}", record.id, record.public_port, record.internal_port, record.proxy_mode.as_str()));
    Ok(record)
}

/// Remove a just-created app completely (used when an import step fails after creation).
pub async fn rollback_created_app(state: &Arc<ServerState>, app: &AppRecord) {
    state.manager.remove_app_runtime(&app.id).await;
    let _ = state.db.delete_app(&app.id);
    let _ = std::fs::remove_dir_all(state.releases_dir().join(&app.id));
    if app.data_dir.starts_with(state.app_data_root().to_string_lossy().as_ref()) {
        let _ = std::fs::remove_dir_all(&app.data_dir);
    }
}

fn ensure_plain_app(state: &ServerState, app_id: &str) -> Result<AppRecord, ApiError> {
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    if app.kind != "app" {
        return Err(ApiError::validation("this is a game service; manage it from the Game Service endpoints (/api/games)"));
    }
    Ok(app)
}

fn detail_for(state: &ServerState, app_id: &str) -> Result<AppDetail, ApiError> {
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(state.manager.app_detail(state, &app))
}

// ===================== app CRUD / lifecycle handlers =====================

#[utoipa::path(get, path = "/api/apps", responses((status = 200, body = Vec<AppSummary>)), security(("session" = []), ("bearer" = [])))]
pub async fn list_apps(State(state): State<Arc<ServerState>>, _auth: AuthCtx) -> Result<Json<Vec<AppSummary>>, ApiError> {
    let apps = state.db.list_apps_kind("app")?;
    Ok(Json(apps.iter().map(|a| state.manager.app_summary(&state, a)).collect()))
}

#[utoipa::path(post, path = "/api/apps", request_body = AppCreate, responses((status = 201, body = AppDetail)), security(("session" = [])))]
pub async fn create_app(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(input): ApiJson<AppCreate>) -> Result<(StatusCode, Json<AppDetail>), ApiError> {
    require_manage_services(&auth)?;
    let app = create_app_core(&state, input, &auth.actor).await?;
    Ok((StatusCode::CREATED, Json(state.manager.app_detail(&state, &app))))
}

#[utoipa::path(get, path = "/api/apps/{id}", params(("id" = String, Path, description = "app id")), responses((status = 200, body = AppDetail)), security(("session" = []), ("bearer" = [])))]
pub async fn get_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, _auth: AuthCtx) -> Result<Json<AppDetail>, ApiError> {
    Ok(Json(detail_for(&state, &id)?))
}

pub(crate) fn validate_update(state: &ServerState, old: &AppRecord, upd: &AppUpdate) -> Result<AppRecord, ApiError> {
    let mut new = old.clone();
    if let Some(n) = &upd.name {
        let n = validate_name(n)?;
        if !n.eq_ignore_ascii_case(&old.name) {
            let apps = state.db.list_apps()?;
            if apps.iter().any(|a| a.id != old.id && a.name.eq_ignore_ascii_case(&n)) {
                return Err(ApiError::conflict(format!("an app named '{n}' already exists")));
            }
        }
        new.name = n;
    }
    if let Some(p) = upd.public_port {
        new.public_port = p;
    }
    if let Some(p) = upd.internal_port {
        new.internal_port = p;
    }
    if let Some(m) = upd.proxy_mode {
        new.proxy_mode = m;
    }
    if let Some(v) = upd.idle_sleep {
        new.idle_sleep = v;
    }
    if let Some(v) = upd.idle_timeout_secs {
        new.idle_timeout_secs = v;
    }
    if let Some(v) = upd.health_type {
        new.health_type = v;
    }
    if let Some(v) = &upd.health_path {
        let t = v.trim();
        new.health_path = if t.is_empty() { None } else { Some(t.to_string()) };
    }
    if new.health_type == HealthType::Http && new.health_path.is_none() {
        new.health_path = Some("/health".into());
    }
    if let Some(v) = upd.health_interval_secs {
        new.health_interval_secs = v;
    }
    if let Some(v) = upd.health_timeout_secs {
        new.health_timeout_secs = v;
    }
    if let Some(v) = upd.health_failure_threshold {
        new.health_failure_threshold = v;
    }
    if let Some(v) = upd.restart_policy {
        new.restart_policy = v;
    }
    if let Some(v) = upd.start_timeout_secs {
        new.start_timeout_secs = v;
    }
    if let Some(v) = upd.grace_secs {
        new.grace_secs = v;
    }
    if let Some(v) = &upd.env_port_var {
        if v.trim().is_empty() {
            return Err(ApiError::validation("env_port_var must not be empty (use PORT)"));
        }
        new.env_port_var = v.trim().to_string();
    }
    if let Some(v) = &upd.args_template {
        new.args_template = v.clone();
    }
    if let Some(v) = &upd.command {
        new.command = Some(v.trim().to_string()).filter(|s| !s.is_empty());
    }
    if let Some(v) = &upd.working_dir {
        let t = v.trim();
        if !t.is_empty() && !FsPath::new(t).is_dir() {
            return Err(ApiError::validation(format!("working_dir '{t}' does not exist or is not a folder")));
        }
        new.working_dir = if t.is_empty() { None } else { Some(t.to_string()) };
    }
    if let Some(v) = &upd.data_dir {
        let t = v.trim();
        if t.is_empty() {
            return Err(ApiError::validation("data_dir cannot be empty"));
        }
        let p = resolve_storage_path(state, t)?;
        std::fs::create_dir_all(&p).map_err(|e| ApiError::validation(format!("cannot create data folder {}: {e}", p.display())))?;
        new.data_dir = p.display().to_string();
    }
    if let Some(v) = &upd.run_as_user {
        new.run_as_user = Some(v.trim().to_string()).filter(|s| !s.is_empty());
    }
    if let Some(l) = &upd.limits {
        new.limits = l.clone();
    }
    if let Some(v) = &upd.website {
        new.website = normalize_website(Some(v.as_str()))?;
    }
    validate_common_fields(
        state,
        &new.name,
        new.public_port,
        new.internal_port,
        new.health_type,
        new.health_path.as_deref(),
        new.health_interval_secs,
        new.health_timeout_secs,
        new.health_failure_threshold,
        new.idle_timeout_secs,
        new.start_timeout_secs,
        new.grace_secs,
        &new.env_port_var,
        &new.args_template,
        new.run_as_user.as_deref(),
        &new.limits,
        Some(&old.id),
    )?;
    new.updated_at = now_ms();
    Ok(new)
}

#[utoipa::path(patch, path = "/api/apps/{id}", params(("id" = String, Path, description = "app id")), request_body = AppUpdate, responses((status = 200, body = AppDetail)), security(("session" = [])))]
pub async fn update_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(upd): ApiJson<AppUpdate>) -> Result<Json<AppDetail>, ApiError> {
    require_manage_services(&auth)?;
    let old = ensure_plain_app(&state, &id)?;
    let new = validate_update(&state, &old, &upd)?;
    let process_changed = old.internal_port != new.internal_port
        || old.env_port_var != new.env_port_var
        || old.args_template != new.args_template
        || old.command != new.command
        || old.working_dir != new.working_dir
        || old.data_dir != new.data_dir
        || old.run_as_user != new.run_as_user
        || old.limits != new.limits;
    state.db.update_app(&new)?;
    state.manager.apply_updated_app(&state, &old, &new, process_changed).await?;
    state.audit(&auth.actor, "app.updated", &new.id, &format!("name={} public_port={} internal_port={} proxy_mode={}", new.name, new.public_port, new.internal_port, new.proxy_mode.as_str()));
    detail_for(&state, &id).map(Json)
}

#[utoipa::path(delete, path = "/api/apps/{id}", params(("id" = String, Path, description = "app id")), responses((status = 200, body = Object)), security(("session" = [])))]
pub async fn delete_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_delete_services(&auth)?;
    let app = ensure_plain_app(&state, &id)?;
    state.manager.remove_app_runtime(&id).await;
    state.db.delete_app(&id)?;
    let releases = state.releases_dir().join(&id);
    let _ = std::fs::remove_dir_all(&releases);
    // Only remove a data folder we manage (inside KRIEL_DATA_DIR) so a custom shared folder is never wiped.
    let data = PathBuf::from(&app.data_dir);
    let managed_root = state.app_data_root();
    if data.starts_with(&managed_root) && data != managed_root {
        let _ = std::fs::remove_dir_all(&data);
    }
    state.audit(&auth.actor, "app.deleted", &app.name, &format!("id={} data_dir={} (custom data dirs outside KRIEL_DATA_DIR/app-data are kept)", app.id, app.data_dir));
    Ok(Json(json!({})))
}

async fn lifecycle(state: Arc<ServerState>, auth: AuthCtx, id: String, action: &str) -> Result<Json<AppDetail>, ApiError> {
    require_manage_services(&auth)?;
    let app = ensure_plain_app(&state, &id)?;
    match action {
        "start" => state.manager.start_app(&id).await?,
        "stop" => state.manager.stop_app(&id).await?,
        "restart" => state.manager.restart_app(&id).await?,
        _ => {}
    }
    state.audit(&auth.actor, &format!("app.{action}"), &app.name, &format!("id={}", app.id));
    detail_for(&state, &id).map(Json)
}

#[utoipa::path(post, path = "/api/apps/{id}/start", params(("id" = String, Path, description = "app id")), responses((status = 200, body = AppDetail)), security(("session" = [])))]
pub async fn start_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<AppDetail>, ApiError> {
    lifecycle(state, auth, id, "start").await
}

#[utoipa::path(post, path = "/api/apps/{id}/stop", params(("id" = String, Path, description = "app id")), responses((status = 200, body = AppDetail)), security(("session" = [])))]
pub async fn stop_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<AppDetail>, ApiError> {
    lifecycle(state, auth, id, "stop").await
}

#[utoipa::path(post, path = "/api/apps/{id}/restart", params(("id" = String, Path, description = "app id")), responses((status = 200, body = AppDetail)), security(("session" = [])))]
pub async fn restart_app(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<AppDetail>, ApiError> {
    lifecycle(state, auth, id, "restart").await
}

#[derive(Deserialize)]
pub struct LimitQuery {
    pub limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/apps/{id}/events", params(("id" = String, Path, description = "app id")), responses((status = 200, body = Vec<StateEvent>)), security(("session" = [])))]
pub async fn app_events(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<LimitQuery>, _auth: AuthCtx) -> Result<Json<Vec<StateEvent>>, ApiError> {
    state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(Json(state.db.list_state_events(&id, q.limit.unwrap_or(100).clamp(1, 1000))?))
}

// ===================== env vars =====================

fn read_data_env_file(data_dir: &str) -> BTreeMap<String, String> {
    let path = FsPath::new(data_dir).join(".env");
    let mut map = BTreeMap::new();
    if !path.is_file() {
        return map;
    }
    if let Ok(iter) = dotenvy::from_path_iter(&path) {
        for item in iter.flatten() {
            map.insert(item.0, item.1);
        }
    }
    map
}

fn list_env_impl(state: &ServerState, app: &AppRecord, reveal: bool) -> Result<Vec<EnvVar>, ApiError> {
    let file_env = read_data_env_file(&app.data_dir);
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (k, enc, secret) in state.db.get_app_env(&app.id)? {
        let val = state.crypto.decrypt(&enc).ok_or_else(|| ApiError::internal(format!("cannot decrypt env var '{k}' (wrong KRIEL_SECRET_KEY?)")))?;
        let in_file = file_env.contains_key(&k);
        let hide = secret && !reveal;
        out.push(EnvVar {
            key: k.clone(),
            value: if hide { MASK.to_string() } else { val },
            is_secret: secret,
            masked: hide,
            source: if in_file { "both".into() } else { "dashboard".into() },
        });
        seen.insert(k);
    }
    for (k, v) in file_env {
        if !seen.contains(&k) {
            out.push(EnvVar { key: k, value: v, is_secret: false, masked: false, source: "data_file".into() });
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

#[derive(Deserialize, Default)]
pub struct EnvRevealQuery {
    pub reveal: Option<String>,
}

/// List an app's env vars. Secret dashboard values are returned masked unless `?reveal=true`
/// (or `?reveal=1`) is passed by an authenticated admin session; revealing is audited.
#[utoipa::path(get, path = "/api/apps/{id}/env", params(("id" = String, Path, description = "app id"), ("reveal" = Option<String>, Query, description = "true/1 reveals plaintext secret values (admin session, audited)")), responses((status = 200, body = Vec<EnvVar>)), security(("session" = [])))]
pub async fn get_env(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<EnvRevealQuery>, auth: AuthCtx) -> Result<Json<Vec<EnvVar>>, ApiError> {
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let reveal = matches!(q.reveal.as_deref().map(str::trim), Some("true") | Some("1") | Some("yes"));
    if reveal {
        require_manage_services(&auth)?;
        state.audit(&auth.actor, "env.revealed", &app.name, "revealed plaintext secret environment variables via GET /env?reveal=true");
        Ok(Json(list_env_impl(&state, &app, true)?))
    } else {
        Ok(Json(list_env_impl(&state, &app, false)?))
    }
}

#[utoipa::path(put, path = "/api/apps/{id}/env", params(("id" = String, Path, description = "app id")), request_body = AppEnvUpdate, responses((status = 200, body = Vec<EnvVar>)), security(("session" = [])))]
pub async fn put_env(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(body): ApiJson<AppEnvUpdate>) -> Result<Json<Vec<EnvVar>>, ApiError> {
    require_manage_services(&auth)?;
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let old: BTreeMap<String, String> = state.db.get_app_env(&id)?.into_iter().map(|(k, enc, _)| (k, enc)).collect();
    let mut items = validate_env_items(&body.items)?;
    for (k, v, _s) in items.iter_mut() {
        if v == MASK {
            let Some(enc) = old.get(k) else {
                return Err(ApiError::validation(format!("env var '{k}' is a new secret: provide its value instead of the mask")));
            };
            *v = state.crypto.decrypt(enc).ok_or_else(|| ApiError::internal(format!("cannot decrypt env var '{k}' (wrong KRIEL_SECRET_KEY?)")))?;
        }
    }
    insert_env(&state, &id, &items)?;
    state.audit(&auth.actor, "env.updated", &app.name, &format!("{} dashboard variable(s)", items.len()));
    if let Err(e) = state.manager.restart_if_active(&id).await {
        tracing::warn!("env saved but app '{}' failed to restart: {e}", app.name);
    }
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(Json(list_env_impl(&state, &app, false)?))
}

#[utoipa::path(post, path = "/api/apps/{id}/env/import", params(("id" = String, Path, description = "app id")), request_body = EnvImport, responses((status = 200, body = Vec<EnvVar>)), security(("session" = [])))]
pub async fn import_env(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(body): ApiJson<EnvImport>) -> Result<Json<Vec<EnvVar>>, ApiError> {
    require_manage_services(&auth)?;
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let parsed: Vec<(String, String)> = dotenvy::from_read_iter(body.content.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ApiError::validation(format!("could not parse .env content: {e}")))?;
    if parsed.len() > 500 {
        return Err(ApiError::validation("too many variables in .env content (max 500)"));
    }
    let old_items: Vec<(String, String, bool)> = state.db.get_app_env(&id)?;
    let old_map: BTreeMap<String, (String, bool)> = old_items.into_iter().map(|(k, enc, s)| (k, (enc, s))).collect();
    let mut merged: BTreeMap<String, (String, bool)> = BTreeMap::new();
    if !body.replace {
        for (k, (enc, s)) in &old_map {
            let v = state.crypto.decrypt(enc).ok_or_else(|| ApiError::internal(format!("cannot decrypt env var '{k}'")))?;
            merged.insert(k.clone(), (v, *s));
        }
    }
    for (k, v) in parsed {
        validate_env_key(k.trim())?;
        let key = k.trim().to_string();
        if v.len() > 64 * 1024 || v.contains('\0') {
            return Err(ApiError::validation(format!("env var '{key}' has an invalid value")));
        }
        let secret = if body.replace { body.secrets } else { old_map.get(&key).map(|(_, s)| *s).unwrap_or(body.secrets) };
        merged.insert(key, (v, secret));
    }
    let final_items: Vec<(String, String, bool)> = merged.into_iter().map(|(k, (v, s))| (k, v, s)).collect();
    insert_env(&state, &id, &final_items)?;
    state.audit(&auth.actor, "env.imported", &app.name, &format!("{} variable(s), replace={}", final_items.len(), body.replace));
    if let Err(e) = state.manager.restart_if_active(&id).await {
        tracing::warn!("env imported but app '{}' failed to restart: {e}", app.name);
    }
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(Json(list_env_impl(&state, &app, false)?))
}

fn format_env_value(v: &str) -> String {
    let plain = !v.is_empty()
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '+' | ',' | '='));
    if plain {
        v.to_string()
    } else {
        let mut out = String::from("\"");
        for c in v.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '$' => out.push_str("\\$"),
                other => out.push(other),
            }
        }
        out.push('"');
        out
    }
}

#[utoipa::path(get, path = "/api/apps/{id}/env/export", params(("id" = String, Path, description = "app id")), responses((status = 200, body = String)), security(("session" = [])))]
pub async fn export_env(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Response, ApiError> {
    require_admin(&auth)?;
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let mut vars = read_data_env_file(&app.data_dir);
    for (k, enc, _) in state.db.get_app_env(&id)? {
        let v = state.crypto.decrypt(&enc).ok_or_else(|| ApiError::internal(format!("cannot decrypt env var '{k}'")))?;
        vars.insert(k, v);
    }
    let mut text = format!("# Kriel env export for app '{}' (dashboard values override <data_dir>/.env)\n", app.name);
    for (k, v) in vars {
        if validate_env_key(&k).is_ok() {
            text.push_str(&format!("{k}={}\n", format_env_value(&v)));
        }
    }
    state.audit(&auth.actor, "env.exported", &app.name, "exported all env vars including secrets in plain text");
    let filename = format!("{}.env", app.name);
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        text,
    )
        .into_response())
}

// ===================== logs =====================

#[derive(Deserialize, Default)]
pub struct LogQuery {
    pub stream: Option<String>,
    pub search: Option<String>,
    pub limit: Option<usize>,
    pub since_seq: Option<u64>,
}

#[utoipa::path(get, path = "/api/apps/{id}/logs", params(("id" = String, Path, description = "app id")), responses((status = 200, body = Vec<LogLine>)), security(("session" = [])))]
pub async fn get_logs(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<LogQuery>, _auth: AuthCtx) -> Result<Json<Vec<LogLine>>, ApiError> {
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let _ = app;
    let rt = state.manager.get_runtime(&id).ok_or_else(|| ApiError::not_found("app runtime not found"))?;
    Ok(Json(rt.logs.tail(q.stream.as_deref(), q.search.as_deref(), q.limit.unwrap_or(500), q.since_seq)))
}

#[utoipa::path(get, path = "/api/apps/{id}/logs/stream", params(("id" = String, Path, description = "app id")), responses((status = 200, description = "SSE stream: event ready, then event log with LogLine data")), security(("session" = [])))]
pub async fn stream_logs(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<LogQuery>, _auth: AuthCtx) -> Result<Response, ApiError> {
    state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let rt = state.manager.get_runtime(&id).ok_or_else(|| ApiError::not_found("app runtime not found"))?;
    let mut rx = rt.logs.subscribe();
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let stream_filter = q.stream.clone().unwrap_or_default();
    let search = q.search.clone().unwrap_or_default().to_ascii_lowercase();
    let initial = rt.logs.tail(q.stream.as_deref(), q.search.as_deref(), 500, None);
    let stream = async_stream::stream! {
        yield Ok::<Event, std::convert::Infallible>(Event::default().event("ready").data("{}"));
        for line in initial {
            let data = serde_json::to_string(&line).unwrap_or_else(|_| "{}".into());
            yield Ok(Event::default().event("log").data(data));
        }
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                msg = rx.recv() => match msg {
                    Ok(line) => {
                        if !stream_filter.is_empty() && stream_filter != "all" && line.stream != stream_filter {
                            continue;
                        }
                        if !search.is_empty() && !line.line.to_ascii_lowercase().contains(&search) {
                            continue;
                        }
                        let data = serde_json::to_string(&line).unwrap_or_else(|_| "{}".into());
                        yield Ok(Event::default().event("log").data(data));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keep-alive")).into_response())
}

#[utoipa::path(get, path = "/api/apps/{id}/logs/download", params(("id" = String, Path, description = "app id")), responses((status = 200, body = String)), security(("session" = [])))]
pub async fn download_logs(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<LogQuery>, auth: AuthCtx) -> Result<Response, ApiError> {
    require_admin(&auth)?;
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let rt = state.manager.get_runtime(&id).ok_or_else(|| ApiError::not_found("app runtime not found"))?;
    let text = crate::logs::log_download_text(&rt.logs, q.stream.as_deref(), q.search.as_deref());
    let filename = format!("{}.log", app.name);
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        text,
    )
        .into_response())
}

// ===================== metrics =====================

#[derive(Deserialize, Default)]
pub struct RangeQuery {
    pub range: Option<String>,
}

#[utoipa::path(get, path = "/api/apps/{id}/metrics", params(("id" = String, Path, description = "app id")), responses((status = 200, body = AppMetricsResponse)), security(("session" = [])))]
pub async fn app_metrics(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<RangeQuery>, _auth: AuthCtx) -> Result<Json<AppMetricsResponse>, ApiError> {
    state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    let range = q.range.as_deref().unwrap_or("15m");
    let (_r, dur_ms, res) = crate::metrics::parse_range(range)?;
    let to = now_ms();
    let from = to - dur_ms;
    let app = state.db.query_metrics(&id, res, from, to)?;
    let host = state.db.query_host_metrics(res, from, to)?;
    Ok(Json(AppMetricsResponse { app_id: id, resolution: res, from, to, app, host }))
}

#[utoipa::path(get, path = "/api/host/metrics", responses((status = 200, body = HostMetricsResponse)), security(("session" = [])))]
pub async fn host_metrics(State(state): State<Arc<ServerState>>, Query(q): Query<RangeQuery>, _auth: AuthCtx) -> Result<Json<HostMetricsResponse>, ApiError> {
    let range = q.range.as_deref().unwrap_or("15m");
    let (_r, dur_ms, res) = crate::metrics::parse_range(range)?;
    let to = now_ms();
    let from = to - dur_ms;
    let host = state.db.query_host_metrics(res, from, to)?;
    Ok(Json(HostMetricsResponse { resolution: res, from, to, host }))
}

/// Unified live SSE stream for the dashboard: snapshot immediately and every 2s, state changes,
/// and deploy status events.
#[utoipa::path(get, path = "/api/stream", responses((status = 200, description = "SSE stream with events snapshot, state and deploy")), security(("session" = [])))]
pub async fn stream_events(State(state): State<Arc<ServerState>>, _auth: AuthCtx) -> Response {
    let mut rx = state.events_tx.subscribe();
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let state2 = state.clone();
    let snapshot = move |st: &Arc<ServerState>| -> String {
        let apps = st.db.list_apps_kind("app").unwrap_or_default();
        let summaries: Vec<AppSummary> = apps.iter().map(|a| st.manager.app_summary(st, a)).collect();
        let host = st.host_live();
        serde_json::to_string(&json!({ "host": host, "apps": summaries })).unwrap_or_else(|_| "{}".into())
    };
    let initial = snapshot(&state);
    let stream = async_stream::stream! {
        yield Ok::<Event, std::convert::Infallible>(Event::default().event("snapshot").data(initial));
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticker.tick().await;
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let data = snapshot(&state2);
                    yield Ok(Event::default().event("snapshot").data(data));
                }
                ev = rx.recv() => {
                    match ev {
                        Ok(crate::state::ServerEvent::State(se)) => {
                            let data = serde_json::to_string(&se).unwrap_or_else(|_| "{}".into());
                            yield Ok(Event::default().event("state").data(data));
                        }
                        Ok(crate::state::ServerEvent::Deploy { app_id, deploy_id, status }) => {
                            let data = serde_json::to_string(&json!({"app_id": app_id, "deploy_id": deploy_id, "status": status})).unwrap_or_else(|_| "{}".into());
                            yield Ok(Event::default().event("deploy").data(data));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let data = snapshot(&state2);
                            yield Ok(Event::default().event("snapshot").data(data));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("keep-alive")).into_response()
}

/// Helper for tests/tools: force a metrics flush through the DB without waiting for the loop is not
/// exposed over HTTP; metrics are collected every 10 seconds by the background collector.
pub fn _unused_headers(_h: &HeaderMap) {}
