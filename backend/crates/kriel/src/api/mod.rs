pub mod apps;
pub mod games;

use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequest, FromRequestParts, Multipart, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

use crate::auth::{self, SESSION_COOKIE, SESSION_TTL_SECS};
use crate::config::EnvVarSetting;
use crate::crypto::{constant_time_eq, random_id, sha256_hex};
use crate::deploy;
use crate::error::ApiError;
use crate::exec_check;
use crate::models::*;
use crate::state::AppState as ServerState;
use crate::systemd_import;
use crate::update;
use crate::urlfetch;

use apps::*;

#[derive(Clone, Debug)]
pub struct AuthCtx {
    pub actor: String,
    pub is_session: bool,
    pub username: Option<String>,
    pub session_hash: Option<String>,
    pub scopes: Vec<String>,
    pub role: Option<String>,
    pub permissions: UserPermissions,
}

impl FromRequestParts<Arc<ServerState>> for AuthCtx {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _state: &Arc<ServerState>) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<AuthCtx>().cloned().ok_or_else(|| ApiError::unauthorized("authentication required"))
    }
}


/// JSON request extractor that reports malformed bodies using Kriel's error envelope.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned,
{
    type Rejection = ApiError;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(rej) => Err(ApiError::validation(format!("invalid request body: {}", rej.body_text()))),
        }
    }
}

pub fn require_admin(auth: &AuthCtx) -> Result<(), ApiError> {
    if auth.is_session {
        Ok(())
    } else {
        Err(ApiError::forbidden("this endpoint requires a dashboard session; API tokens are limited to deploy routes"))
    }
}

fn require_perm(auth: &AuthCtx, allowed: bool, label: &str) -> Result<(), ApiError> {
    require_admin(auth)?;
    if allowed {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!("this account does not have permission to {label}")))
    }
}

pub fn require_manage_users(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_manage_users, "manage sub-users")
}

pub fn require_delete_services(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_delete_services, "delete services")
}

pub fn require_manage_services(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_manage_services, "create or change services")
}

pub fn require_manage_services_or_token(auth: &AuthCtx) -> Result<(), ApiError> {
    if !auth.is_session {
        return Ok(());
    }
    require_manage_services(auth)
}

pub fn require_manage_game_files(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_manage_game_files, "manage game files, mods and backups")
}

pub fn require_manage_tokens(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_manage_tokens, "manage API tokens")
}

pub fn require_manage_system(auth: &AuthCtx) -> Result<(), ApiError> {
    require_perm(auth, auth.permissions.can_manage_system, "view or change Kriel system settings")
}

fn is_mutating(method: &Method) -> bool {
    matches!(*method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE)
}

fn parse_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for hv in headers.get_all(header::COOKIE).iter() {
        let Ok(s) = hv.to_str() else { continue };
        for part in s.split(';') {
            let part = part.trim();
            if let Some((k, v)) = part.split_once('=') {
                if k.trim() == name {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

fn cookie_value(state: &ServerState, token: &str, max_age_secs: i64) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite={}; Max-Age={max_age_secs}{}",
        state.config.cookie_samesite.as_str(),
        if state.config.cookie_secure { "; Secure" } else { "" }
    )
}

fn clear_cookie_value(state: &ServerState) -> String {
    format!(
        "{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite={}; Max-Age=0{}",
        state.config.cookie_samesite.as_str(),
        if state.config.cookie_secure { "; Secure" } else { "" }
    )
}

fn issue_session(state: &ServerState, username: &str) -> Result<(String, String), ApiError> {
    let token = auth::new_session_token();
    let csrf = auth::new_csrf_token();
    let rec = SessionRecord {
        token_hash: auth::hash_token(&token),
        csrf_token: csrf.clone(),
        username: username.to_string(),
        expires_at: now_ms() + SESSION_TTL_SECS * 1000,
    };
    state.db.create_session(&rec)?;
    Ok((token, csrf))
}

pub fn valid_session(state: &ServerState, headers: &HeaderMap) -> Option<SessionRecord> {
    let token = parse_cookie(headers, SESSION_COOKIE)?;
    let hash = auth::hash_token(&token);
    let sess = state.db.get_session(&hash).ok().flatten()?;
    if sess.expires_at < now_ms() {
        let _ = state.db.delete_session(&hash);
        return None;
    }
    Some(sess)
}

fn deploy_scope_allows(method: &Method, path: &str) -> bool {
    let rest = path.strip_prefix("/api/").unwrap_or("");
    let segs: Vec<&str> = rest.split('/').collect();
    match (method.as_str(), segs.as_slice()) {
        ("POST", ["deploys", "upload"]) => true,
        ("POST", ["deploys", "fetch-url"]) => true,
        ("POST", ["apps", _, "deploys"]) => true,
        ("POST", ["apps", _, "deploys", "path"]) => true,
        ("POST", ["apps", _, "rollback", _]) => true,
        ("GET", ["apps"]) | ("GET", ["meta"]) | ("GET", ["health"]) => true,
        ("GET", ["apps", _]) | ("GET", ["apps", _, "deploys"]) | ("GET", ["apps", _, "deploys", _]) | ("GET", ["apps", _, "releases"]) => true,
        _ => false,
    }
}

fn authenticate(state: &Arc<ServerState>, req: &Request) -> Result<AuthCtx, ApiError> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if let Some(hv) = req.headers().get(header::AUTHORIZATION) {
        let raw = hv.to_str().map_err(|_| ApiError::unauthorized("invalid Authorization header"))?;
        let token = raw
            .strip_prefix("Bearer ")
            .or_else(|| raw.strip_prefix("bearer "))
            .ok_or_else(|| ApiError::unauthorized("Authorization header must use: Bearer <token>"))?
            .trim();
        if token.is_empty() {
            return Err(ApiError::unauthorized("empty bearer token"));
        }
        let hash = auth::hash_token(token);
        let rec = state.db.find_api_token_by_hash(&hash)?.ok_or_else(|| ApiError::unauthorized("invalid API token"))?;
        if !deploy_scope_allows(&method, &path) {
            return Err(ApiError::forbidden(format!(
                "API token '{}' is limited to deploy routes and cannot {} {}",
                rec.name, method, path
            )));
        }
        if !rec.scopes.iter().any(|s| s == "deploy") {
            return Err(ApiError::forbidden("API token has no usable scopes"));
        }
        let _ = state.db.touch_api_token(&rec.id);
        return Ok(AuthCtx {
            actor: format!("token:{}", rec.name),
            is_session: false,
            username: None,
            session_hash: None,
            scopes: rec.scopes,
            role: None,
            permissions: UserPermissions::none(),
        });
    }
    let token = parse_cookie(req.headers(), SESSION_COOKIE).ok_or_else(|| ApiError::unauthorized("authentication required"))?;
    let hash = auth::hash_token(&token);
    let sess = state.db.get_session(&hash)?.ok_or_else(|| ApiError::unauthorized("invalid or expired session"))?;
    if sess.expires_at < now_ms() {
        let _ = state.db.delete_session(&hash);
        return Err(ApiError::unauthorized("session expired; log in again"));
    }
    if is_mutating(&method) {
        let header_csrf = req.headers().get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
        if header_csrf.is_empty() || !constant_time_eq(header_csrf, &sess.csrf_token) {
            return Err(ApiError::new(StatusCode::FORBIDDEN, "csrf_failed", "missing or invalid X-CSRF-Token header"));
        }
    }
    let user = match state.db.get_user(&sess.username)? {
        Some(u) => u,
        None => {
            let _ = state.db.delete_session(&hash);
            return Err(ApiError::unauthorized("account no longer exists"));
        }
    };
    let permissions = user.effective_permissions();
    Ok(AuthCtx {
        actor: sess.username.clone(),
        is_session: true,
        username: Some(sess.username),
        session_hash: Some(hash),
        scopes: vec!["user".into()],
        role: Some(user.role),
        permissions,
    })
}

fn is_public_api(method: &Method, path: &str) -> bool {
    matches!(
        (method, path),
        (&Method::GET, "/api/health")
            | (&Method::GET, "/api/meta")
            | (&Method::GET, "/api/openapi.json")
            | (&Method::POST, "/api/auth/login")
            | (&Method::POST, "/api/auth/setup")
            | (&Method::POST, "/api/auth/logout")
            | (&Method::GET, "/api/auth/me")
    )
}

async fn auth_middleware(State(state): State<Arc<ServerState>>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let is_api = path == "/api" || path.starts_with("/api/");
    if !is_api || req.method() == Method::OPTIONS || is_public_api(req.method(), &path) {
        return next.run(req).await;
    }
    match authenticate(&state, &req) {
        Ok(ctx) => {
            req.extensions_mut().insert(ctx);
            next.run(req).await
        }
        Err(e) => e.into_response(),
    }
}

fn security_headers(resp: &mut Response) {
    let h = resp.headers_mut();
    h.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    h.insert(HeaderName::from_static("referrer-policy"), HeaderValue::from_static("same-origin"));
    h.insert(HeaderName::from_static("x-frame-options"), HeaderValue::from_static("DENY"));
}

async fn cors_middleware(State(state): State<Arc<ServerState>>, req: Request, next: Next) -> Response {
    let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
    let allowed = origin.as_ref().filter(|o| state.config.cors_origins.iter().any(|a| a == *o)).cloned();
    let is_preflight = req.method() == Method::OPTIONS && req.headers().contains_key("access-control-request-method");
    let preflight = is_preflight && allowed.is_some();
    let mut resp = if is_preflight {
        match &allowed {
            Some(o) => {
                let b = Response::builder()
                    .status(StatusCode::NO_CONTENT)
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, o)
                    .header(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true")
                    .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, PUT, PATCH, DELETE, OPTIONS")
                    .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "content-type, x-csrf-token, authorization, accept, cache-control, last-event-id")
                    .header(header::ACCESS_CONTROL_MAX_AGE, "600")
                    .header(header::VARY, "Origin, Access-Control-Request-Method, Access-Control-Request-Headers");
                b.body(axum::body::Body::empty()).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
            }
            None => (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": { "code": "cors_forbidden", "message": "origin is not allowed by KRIEL_CORS_ORIGINS" } })),
            )
                .into_response(),
        }
    } else {
        next.run(req).await
    };
    if !preflight {
        if let Some(o) = &allowed {
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(o) {
                h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
            }
            h.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, HeaderValue::from_static("true"));
            let vary_existing = h.get(header::VARY).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            if !vary_existing.split(',').any(|v| v.trim().eq_ignore_ascii_case("origin")) {
                let new_v = if vary_existing.is_empty() { "Origin".to_string() } else { format!("{vary_existing}, Origin") };
                if let Ok(v) = HeaderValue::from_str(&new_v) {
                    h.insert(header::VARY, v);
                }
            }
        }
    }
    security_headers(&mut resp);
    resp
}

pub fn build_router(state: Arc<ServerState>) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/meta", get(meta))
        .route("/openapi.json", get(openapi_json))
        .route("/auth/setup", post(auth_setup))
        .route("/auth/login", post(auth_login))
        .route("/auth/logout", post(auth_logout))
        .route("/auth/me", get(auth_me))
        .route("/auth/password", post(auth_password))
        .route("/users", get(list_users).post(create_user))
        .route("/users/{username}", patch(update_user).delete(delete_user))
        .route("/apps", get(list_apps).post(create_app))
        .route("/apps/{id}", get(get_app).patch(update_app).delete(delete_app))
        .route("/apps/{id}/start", post(start_app))
        .route("/apps/{id}/stop", post(stop_app))
        .route("/apps/{id}/restart", post(restart_app))
        .route("/apps/{id}/events", get(app_events))
        .route("/apps/{id}/env", get(get_env).put(put_env))
        .route("/apps/{id}/env/import", post(import_env))
        .route("/apps/{id}/env/export", get(export_env))
        .route("/apps/{id}/logs", get(get_logs))
        .route("/apps/{id}/logs/stream", get(stream_logs))
        .route("/apps/{id}/logs/download", get(download_logs))
        .route("/apps/{id}/metrics", get(app_metrics))
        .route("/apps/{id}/deploys", post(deploy_from_upload).get(list_deploys))
        .route("/apps/{id}/deploys/path", post(deploy_from_path))
        .route("/apps/{id}/deploys/{deploy_id}", get(get_deploy))
        .route("/apps/{id}/rollback/{release_id}", post(rollback))
        .route("/apps/{id}/releases", get(list_releases))
        .route("/host/metrics", get(host_metrics))
        .route("/stream", get(stream_events))
        .route("/tokens", get(list_tokens).post(create_token))
        .route("/tokens/{id}", delete(delete_token))
        .route("/audit", get(list_audit))
        .route("/settings/env", get(get_settings_env))
        .route("/update", get(get_update_info))
        .route("/update/check", post(check_update))
        .route("/update/install", post(install_update))
        .route("/fs/list", get(fs_list))
        .route("/fs/check-executable", post(fs_check))
        .route("/deploys/upload", post(upload_handler).layer(DefaultBodyLimit::disable()))
        .route("/deploys/fetch-url", post(fetch_url_handler))
        .route("/import/systemd", get(systemd_scan).post(systemd_import))
        .merge(games::routes());

    let api = api.fallback(api_not_found);
    Router::new()
        .nest("/api", api)
        .fallback(static_handler)
        .layer(DefaultBodyLimit::max(state.config.max_upload_size.min(usize::MAX as u64) as usize + 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .layer(middleware::from_fn_with_state(state.clone(), cors_middleware))
        .with_state(state)
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("API route not found")
}

// ===================== public meta/auth =====================

#[utoipa::path(get, path = "/api/health", responses((status = 200, body = Object)))]
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") }))
}

#[utoipa::path(get, path = "/api/meta", responses((status = 200, body = Meta)))]
pub async fn meta(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Result<Json<Meta>, ApiError> {
    let setup_required = state.setup_required();
    let mut authenticated = false;
    if valid_session(&state, &headers).is_some() {
        authenticated = true;
    } else if let Some(hv) = headers.get(header::AUTHORIZATION) {
        if let Some(tok) = hv.to_str().ok().and_then(|s| s.strip_prefix("Bearer ")) {
            authenticated = state.db.find_api_token_by_hash(&sha256_hex(tok.trim().as_bytes()))?.is_some();
        }
    }
    Ok(Json(Meta {
        version: state.data_version.to_string(),
        setup_required,
        authenticated,
        features: state.features(),
        defaults: MetaDefaults {
            public_port_range: [state.config.public_port_range.0, state.config.public_port_range.1],
            internal_port_range: [state.config.internal_port_range.0, state.config.internal_port_range.1],
            next_public_port: state.manager.next_public_port(&state),
            keep_releases: state.config.keep_releases,
            max_upload_size: state.config.max_upload_size,
            idle_timeout_secs: 600,
            start_timeout_secs: 30,
        },
        firewall: state.firewall_info(),
        env_file_path: state.env_file_path.display().to_string(),
        data_dir: state.config.data_dir.display().to_string(),
    }))
}

fn validate_username(u: &str) -> Result<String, ApiError> {
    let u = u.trim();
    if u.is_empty() || u.len() > 64 || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::validation("username must be 1-64 characters without whitespace"));
    }
    Ok(u.to_string())
}

fn validate_password(p: &str) -> Result<(), ApiError> {
    if p.len() < 8 {
        return Err(ApiError::validation("password must be at least 8 characters"));
    }
    if p.len() > 512 {
        return Err(ApiError::validation("password is too long (max 512)"));
    }
    Ok(())
}

#[utoipa::path(post, path = "/api/auth/login", request_body = LoginRequest, responses((status = 200, body = AuthResponse)))]
pub async fn auth_login(State(state): State<Arc<ServerState>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, ApiJson(req): ApiJson<LoginRequest>) -> Response {
    let ip = peer.ip();
    if let Err(retry) = state.login_limiter.check(ip) {
        let mut resp = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", format!("too many failed login attempts; try again in {retry}s")).into_response();
        if let Ok(v) = HeaderValue::from_str(&retry.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return resp;
    }
    let username = req.username.trim();
    let user = state.db.get_user(username).ok().flatten();
    let valid = user.as_ref().map(|u| auth::verify_password(&req.password, &u.password_hash)).unwrap_or(false);
    if !valid {
        state.login_limiter.record_failure(ip);
        state.audit("anonymous", "auth.login_failed", username, &format!("ip={ip}"));
        return ApiError::unauthorized("invalid username or password").into_response();
    }
    let user = user.expect("verified user exists");
    state.login_limiter.record_success(ip);
    match issue_session(&state, username) {
        Ok((token, csrf)) => {
            state.audit(username, "auth.login", username, &format!("ip={ip}"));
            let mut resp = Json(AuthResponse { user: user.info(), csrf_token: csrf }).into_response();
            if let Ok(v) = HeaderValue::from_str(&cookie_value(&state, &token, SESSION_TTL_SECS)) {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
            resp
        }
        Err(e) => e.into_response(),
    }
}

#[utoipa::path(post, path = "/api/auth/setup", request_body = LoginRequest, responses((status = 200, body = AuthResponse)))]
pub async fn auth_setup(State(state): State<Arc<ServerState>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, ApiJson(req): ApiJson<LoginRequest>) -> Response {
    if !state.setup_required() {
        return ApiError::conflict("setup has already been completed; log in instead").into_response();
    }
    let username = match validate_username(&req.username) {
        Ok(u) => u,
        Err(e) => return e.into_response(),
    };
    if let Err(e) = validate_password(&req.password) {
        return e.into_response();
    }
    let hash = match auth::hash_password(&req.password) {
        Ok(h) => h,
        Err(e) => return ApiError::internal(format!("password hashing failed: {e}")).into_response(),
    };
    if let Err(e) = state.db.create_user(&username, &hash, "admin", &UserPermissions::all()) {
        return if state.setup_required() { ApiError::internal(format!("could not create user: {e}")).into_response() } else { ApiError::conflict("setup has already been completed").into_response() };
    }
    state.audit(&username, "auth.setup", &username, &format!("initial admin account created from {}", peer.ip()));
    match issue_session(&state, &username) {
        Ok((token, csrf)) => {
            let mut resp = Json(AuthResponse {
                user: UserInfo {
                    username,
                    role: "admin".into(),
                    can_manage_users: true,
                    can_delete_services: true,
                    can_manage_services: true,
                    can_manage_game_files: true,
                    can_manage_tokens: true,
                    can_manage_system: true,
                },
                csrf_token: csrf,
            })
            .into_response();
            if let Ok(v) = HeaderValue::from_str(&cookie_value(&state, &token, SESSION_TTL_SECS)) {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
            resp
        }
        Err(e) => e.into_response(),
    }
}

#[utoipa::path(post, path = "/api/auth/logout", responses((status = 200, body = Object)))]
pub async fn auth_logout(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Some(sess) = valid_session(&state, &headers) {
        let _ = state.db.delete_session(&sess.token_hash);
        state.audit(&sess.username, "auth.logout", &sess.username, "");
    }
    let mut resp = Json(json!({})).into_response();
    if let Ok(v) = HeaderValue::from_str(&clear_cookie_value(&state)) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

#[utoipa::path(get, path = "/api/auth/me", responses((status = 200, body = AuthResponse)))]
pub async fn auth_me(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Result<Json<AuthResponse>, ApiError> {
    let sess = valid_session(&state, &headers).ok_or_else(|| ApiError::unauthorized("not logged in"))?;
    let user = state.db.get_user(&sess.username)?.ok_or_else(|| ApiError::unauthorized("account no longer exists"))?;
    Ok(Json(AuthResponse { user: user.info(), csrf_token: sess.csrf_token }))
}

#[utoipa::path(post, path = "/api/auth/password", request_body = PasswordChange, responses((status = 200, body = Object)), security(("session" = [])))]
pub async fn auth_password(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<PasswordChange>) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&auth)?;
    let username = auth.username.clone().ok_or_else(|| ApiError::unauthorized("not logged in"))?;
    validate_password(&req.new_password)?;
    let hash = state.db.get_user(&username)?.ok_or_else(|| ApiError::unauthorized("account not found"))?.password_hash;
    if !auth::verify_password(&req.current_password, &hash) {
        state.audit(&username, "auth.password_change_failed", &username, "wrong current password");
        return Err(ApiError::forbidden("current password is incorrect"));
    }
    if req.new_password == req.current_password {
        return Err(ApiError::validation("new password must be different from the current password"));
    }
    let new_hash = auth::hash_password(&req.new_password).map_err(|e| ApiError::internal(format!("password hashing failed: {e}")))?;
    state.db.update_password(&username, &new_hash)?;
    state.db.delete_sessions_for_user(&username, auth.session_hash.as_deref())?;
    state.audit(&username, "auth.password_changed", &username, "other sessions were signed out");
    Ok(Json(json!({})))
}

// ===================== sub-users =====================

#[utoipa::path(get, path = "/api/users", responses((status = 200, body = Vec<UserAccount>)), security(("session" = [])))]
pub async fn list_users(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<Vec<UserAccount>>, ApiError> {
    require_manage_users(&auth)?;
    Ok(Json(state.db.list_users()?))
}

#[utoipa::path(post, path = "/api/users", request_body = UserCreate, responses((status = 200, body = UserAccount)), security(("session" = [])))]
pub async fn create_user(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<UserCreate>) -> Result<Json<UserAccount>, ApiError> {
    require_manage_users(&auth)?;
    let username = validate_username(&req.username)?;
    validate_password(&req.password)?;
    if state.db.get_user(&username)?.is_some() {
        return Err(ApiError::conflict("username already exists"));
    }
    let perms = UserPermissions {
        can_manage_users: req.can_manage_users,
        can_delete_services: req.can_delete_services,
        can_manage_services: req.can_manage_services,
        can_manage_game_files: req.can_manage_game_files,
        can_manage_tokens: req.can_manage_tokens,
        can_manage_system: req.can_manage_system,
    };
    let hash = auth::hash_password(&req.password).map_err(|e| ApiError::internal(format!("password hashing failed: {e}")))?;
    state.db.create_user(&username, &hash, "subuser", &perms)?;
    let created = state.db.get_user(&username)?.ok_or_else(|| ApiError::internal("created user could not be loaded"))?;
    state.audit(
        &auth.actor,
        "user.created",
        &username,
        &format!(
            "manage_users={} delete_services={} manage_services={} game_files={} tokens={} system={}",
            perms.can_manage_users,
            perms.can_delete_services,
            perms.can_manage_services,
            perms.can_manage_game_files,
            perms.can_manage_tokens,
            perms.can_manage_system
        ),
    );
    Ok(Json(created.account()))
}

#[utoipa::path(patch, path = "/api/users/{username}", params(("username" = String, Path, description = "username")), request_body = UserUpdate, responses((status = 200, body = UserAccount)), security(("session" = [])))]
pub async fn update_user(
    State(state): State<Arc<ServerState>>,
    Path(username): Path<String>,
    auth: AuthCtx,
    ApiJson(req): ApiJson<UserUpdate>,
) -> Result<Json<UserAccount>, ApiError> {
    require_manage_users(&auth)?;
    let target = state.db.get_user(&username)?.ok_or_else(|| ApiError::not_found("user not found"))?;
    if target.role == "admin" {
        return Err(ApiError::forbidden("the admin account cannot be modified here; use Account settings"));
    }
    if auth.username.as_deref() == Some(target.username.as_str()) {
        return Err(ApiError::forbidden("you cannot change your own account here; use Account settings"));
    }
    let perm_fields = [
        req.can_manage_users,
        req.can_delete_services,
        req.can_manage_services,
        req.can_manage_game_files,
        req.can_manage_tokens,
        req.can_manage_system,
    ];
    if req.password.is_none() && perm_fields.iter().all(|v| v.is_none()) {
        return Err(ApiError::validation("provide a new password or at least one permission"));
    }
    let new_hash = match &req.password {
        Some(pw) => {
            validate_password(pw)?;
            Some(auth::hash_password(pw).map_err(|e| ApiError::internal(format!("password hashing failed: {e}")))?)
        }
        None => None,
    };
    let new_perms = if perm_fields.iter().any(|v| v.is_some()) {
        let mut p = target.permissions.clone();
        if let Some(v) = req.can_manage_users { p.can_manage_users = v; }
        if let Some(v) = req.can_delete_services { p.can_delete_services = v; }
        if let Some(v) = req.can_manage_services { p.can_manage_services = v; }
        if let Some(v) = req.can_manage_game_files { p.can_manage_game_files = v; }
        if let Some(v) = req.can_manage_tokens { p.can_manage_tokens = v; }
        if let Some(v) = req.can_manage_system { p.can_manage_system = v; }
        Some(p)
    } else {
        None
    };
    let changed = state.db.update_user(&target.username, new_hash.as_deref(), new_perms.as_ref())?;
    if !changed {
        return Err(ApiError::not_found("user not found"));
    }
    if new_hash.is_some() {
        state.db.delete_sessions_for_user(&target.username, None)?;
    }
    let updated = state.db.get_user(&target.username)?.ok_or_else(|| ApiError::not_found("user not found"))?;
    let mut details = Vec::new();
    if new_hash.is_some() {
        details.push("password reset".to_string());
    }
    if let Some(p) = &new_perms {
        details.push(format!(
            "permissions: manage_users={} delete_services={} manage_services={} game_files={} tokens={} system={}",
            p.can_manage_users,
            p.can_delete_services,
            p.can_manage_services,
            p.can_manage_game_files,
            p.can_manage_tokens,
            p.can_manage_system
        ));
    }
    state.audit(&auth.actor, "user.updated", &target.username, &details.join(" "));
    Ok(Json(updated.account()))
}

#[utoipa::path(delete, path = "/api/users/{username}", params(("username" = String, Path, description = "username")), responses((status = 200, body = Object)), security(("session" = [])))]
pub async fn delete_user(State(state): State<Arc<ServerState>>, Path(username): Path<String>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_manage_users(&auth)?;
    let target = state.db.get_user(&username)?.ok_or_else(|| ApiError::not_found("user not found"))?;
    if target.role == "admin" {
        return Err(ApiError::forbidden("the admin account cannot be deleted"));
    }
    if auth.username.as_deref() == Some(target.username.as_str()) {
        return Err(ApiError::forbidden("you cannot delete your own account"));
    }
    if !state.db.delete_user(&target.username)? {
        return Err(ApiError::not_found("user not found"));
    }
    state.audit(&auth.actor, "user.deleted", &target.username, "sessions revoked");
    Ok(Json(json!({})))
}

// ===================== tokens / audit / settings =====================

#[utoipa::path(get, path = "/api/tokens", responses((status = 200, body = Vec<ApiToken>)), security(("session" = [])))]
pub async fn list_tokens(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<Vec<ApiToken>>, ApiError> {
    require_manage_tokens(&auth)?;
    Ok(Json(state.db.list_api_tokens()?))
}

#[utoipa::path(post, path = "/api/tokens", request_body = ApiTokenCreate, responses((status = 200, body = ApiTokenCreated)), security(("session" = [])))]
pub async fn create_token(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<ApiTokenCreate>) -> Result<Json<ApiTokenCreated>, ApiError> {
    require_manage_tokens(&auth)?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 80 {
        return Err(ApiError::validation("token name must be 1-80 characters"));
    }
    let scopes = req.scopes.unwrap_or_else(|| vec!["deploy".into()]);
    if scopes.is_empty() || scopes.iter().any(|s| s != "deploy") {
        return Err(ApiError::validation("only the 'deploy' scope is supported"));
    }
    let mut scopes = scopes;
    scopes.sort();
    scopes.dedup();
    let token = auth::new_api_token();
    let hash = auth::hash_token(&token);
    let id = random_id("tok");
    let prefix: String = token.chars().take(14).collect();
    let record = state.db.create_api_token(&id, name, &hash, &prefix, &scopes)?;
    state.audit(&auth.actor, "token.created", &record.id, &format!("name={name} scopes={scopes:?}"));
    Ok(Json(ApiTokenCreated { token, record }))
}

#[utoipa::path(delete, path = "/api/tokens/{id}", params(("id" = String, Path, description = "token id")), responses((status = 200, body = Object)), security(("session" = [])))]
pub async fn delete_token(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_manage_tokens(&auth)?;
    if !state.db.delete_api_token(&id)? {
        return Err(ApiError::not_found("token not found"));
    }
    state.audit(&auth.actor, "token.revoked", &id, "");
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
pub struct LimitQuery2 {
    pub limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/audit", responses((status = 200, body = Vec<AuditEntry>)), security(("session" = [])))]
pub async fn list_audit(State(state): State<Arc<ServerState>>, Query(q): Query<LimitQuery2>, auth: AuthCtx) -> Result<Json<Vec<AuditEntry>>, ApiError> {
    require_manage_system(&auth)?;
    Ok(Json(state.db.list_audit(q.limit.unwrap_or(100).clamp(1, 1000))?))
}

#[utoipa::path(get, path = "/api/settings/env", responses((status = 200, body = SettingsEnv)), security(("session" = [])))]
pub async fn get_settings_env(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<SettingsEnv>, ApiError> {
    require_manage_system(&auth)?;
    Ok(Json(state.settings_env()))
}

#[utoipa::path(get, path = "/api/update", responses((status = 200, body = UpdateInfo)), security(("session" = [])))]
pub async fn get_update_info(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<UpdateInfo>, ApiError> {
    require_manage_system(&auth)?;
    Ok(Json(update::status(&state, false).await))
}

#[utoipa::path(post, path = "/api/update/check", responses((status = 200, body = UpdateInfo)), security(("session" = [])))]
pub async fn check_update(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<UpdateInfo>, ApiError> {
    require_manage_system(&auth)?;
    let info = update::status(&state, true).await;
    state.audit(&auth.actor, "system.update_checked", &info.current_version, &format!("latest={} available={}", info.latest_version.as_deref().unwrap_or("unknown"), info.update_available));
    Ok(Json(info))
}

#[utoipa::path(post, path = "/api/update/install", responses((status = 200, body = UpdateInstallResponse)), security(("session" = [])))]
pub async fn install_update(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<UpdateInstallResponse>, ApiError> {
    require_manage_system(&auth)?;
    let resp = update::install_latest(&state, &auth.actor).await?;
    Ok(Json(resp))
}

// ===================== file browser =====================

fn canonical_roots(state: &ServerState) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in &state.config.allowed_roots {
        if let Ok(c) = std::fs::canonicalize(r) {
            if c.is_dir() && !roots.contains(&c) {
                roots.push(c);
            }
        }
    }
    roots
}

fn clean_path(p: &FsPath) -> String {
    let s = p.display().to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s
}

fn within_roots(path: &FsPath, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path.starts_with(r))
}

#[derive(Deserialize, Default)]
pub struct FsQuery {
    pub path: Option<String>,
}

#[utoipa::path(get, path = "/api/fs/list", responses((status = 200, body = FsListing)), security(("session" = [])))]
pub async fn fs_list(State(state): State<Arc<ServerState>>, Query(q): Query<FsQuery>, auth: AuthCtx) -> Result<Json<FsListing>, ApiError> {
    require_manage_services(&auth)?;
    let roots = canonical_roots(&state);
    let roots_display: Vec<String> = roots.iter().map(|r| clean_path(r)).collect();
    let Some(raw) = q.path.filter(|p| !p.trim().is_empty()) else {
        let entries = roots
            .iter()
            .map(|r| FsEntry {
                name: r.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| clean_path(r)),
                path: clean_path(r),
                is_dir: true,
                size: 0,
                executable: false,
            })
            .collect();
        return Ok(Json(FsListing { path: None, parent: None, roots: roots_display, entries }));
    };
    let canon = std::fs::canonicalize(&raw).map_err(|e| ApiError::validation(format!("path '{raw}' is not accessible: {e}")))?;
    if !within_roots(&canon, &roots) {
        return Err(ApiError::forbidden("path is outside KRIEL_ALLOWED_ROOTS"));
    }
    if !canon.is_dir() {
        return Err(ApiError::validation(format!("'{raw}' is not a folder")));
    }
    let parent = if roots.iter().any(|r| r == &canon) {
        None
    } else {
        canon.parent().filter(|p| within_roots(p, &roots)).map(clean_path)
    };
    let mut entries: Vec<FsEntry> = Vec::new();
    let rd = std::fs::read_dir(&canon).map_err(|e| ApiError::validation(format!("cannot list folder: {e}")))?;
    for ent in rd.flatten().take(2000) {
        let p = ent.path();
        let Ok(target) = std::fs::canonicalize(&p) else { continue };
        if !within_roots(&target, &roots) {
            continue; // symlink pointing outside the allowed roots is hidden
        }
        let Ok(meta) = std::fs::metadata(&target) else { continue };
        let is_dir = meta.is_dir();
        if !is_dir && !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            !is_dir && meta.permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let executable = !is_dir;
        entries.push(FsEntry {
            name: ent.file_name().to_string_lossy().to_string(),
            path: clean_path(&p),
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            executable,
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    Ok(Json(FsListing { path: Some(clean_path(&canon)), parent, roots: roots_display, entries }))
}

#[utoipa::path(post, path = "/api/fs/check-executable", request_body = FsCheckRequest, responses((status = 200, body = FsCheckResponse)), security(("session" = [])))]
pub async fn fs_check(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<FsCheckRequest>) -> Result<Json<FsCheckResponse>, ApiError> {
    require_manage_services(&auth)?;
    let roots = canonical_roots(&state);
    let canon = std::fs::canonicalize(req.path.trim()).map_err(|e| ApiError::validation(format!("path '{}' is not accessible: {e}", req.path)))?;
    if !within_roots(&canon, &roots) {
        return Err(ApiError::forbidden("path is outside KRIEL_ALLOWED_ROOTS"));
    }
    if !canon.is_file() {
        return Err(ApiError::validation("path is not a file"));
    }
    let chk = exec_check::inspect_file(&canon).map_err(|e| ApiError::validation(format!("cannot inspect executable: {e}")))?;
    Ok(Json(FsCheckResponse { path: clean_path(&canon), format: chk.format, arch: chk.arch, compatible: chk.compatible, warning: chk.warning }))
}

// ===================== uploads =====================

#[derive(Deserialize, Default)]
pub struct UploadQuery {
    pub filename: Option<String>,
    pub kind: Option<String>,
}

async fn raw_upload(body: axum::body::Body, dest: &FsPath, max: u64) -> Result<u64, ApiError> {
    let mut file = tokio::fs::File::create(dest).await.map_err(|e| ApiError::internal(format!("cannot create upload file: {e}")))?;
    let mut stream = body.into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| ApiError::bad_request(format!("upload stream error: {e}")))?;
        total += bytes.len() as u64;
        if total > max {
            return Err(ApiError::payload_too_large(format!("upload exceeds KRIEL_MAX_UPLOAD_SIZE ({})", crate::config::Config::size_label(max))));
        }
        file.write_all(&bytes).await.map_err(|e| ApiError::internal(format!("cannot write upload: {e}")))?;
    }
    file.flush().await.map_err(|e| ApiError::internal(format!("cannot flush upload: {e}")))?;
    Ok(total)
}

async fn multipart_upload(
    state: &Arc<ServerState>,
    req: Request,
    dest: &FsPath,
    filename: &mut Option<String>,
    kind: &mut Option<String>,
    max: u64,
) -> Result<u64, ApiError> {
    let mut mp = Multipart::from_request(req, state).await.map_err(|e| ApiError::bad_request(format!("invalid multipart request: {e}")))?;
    let mut saw_file = false;
    let mut total = 0u64;
    while let Some(mut field) = mp.next_field().await.map_err(|e| ApiError::bad_request(format!("invalid multipart field: {e}")))? {
        let name = field.name().unwrap_or("").to_string();
        let fname = field.file_name().map(|s| s.to_string());
        if name == "file" || fname.is_some() {
            if saw_file {
                return Err(ApiError::bad_request("only one file field is supported per upload"));
            }
            saw_file = true;
            if filename.is_none() {
                *filename = fname;
            }
            let mut f = tokio::fs::File::create(dest).await.map_err(|e| ApiError::internal(format!("cannot create upload file: {e}")))?;
            while let Some(chunk) = field.chunk().await.map_err(|e| ApiError::bad_request(format!("upload stream error: {e}")))? {
                total += chunk.len() as u64;
                if total > max {
                    return Err(ApiError::payload_too_large(format!("upload exceeds KRIEL_MAX_UPLOAD_SIZE ({})", crate::config::Config::size_label(max))));
                }
                f.write_all(&chunk).await.map_err(|e| ApiError::internal(format!("cannot write upload: {e}")))?;
            }
            f.flush().await.map_err(|e| ApiError::internal(format!("cannot flush upload: {e}")))?;
        } else if name == "kind" || name == "filename" || name == "note" {
            let mut buf: Vec<u8> = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(|e| ApiError::bad_request(format!("invalid multipart field: {e}")))? {
                if buf.len() + chunk.len() > 4096 {
                    return Err(ApiError::validation("form field is too large"));
                }
                buf.extend_from_slice(&chunk);
            }
            let text = String::from_utf8_lossy(&buf).trim().to_string();
            if !text.is_empty() {
                if name == "kind" && kind.is_none() {
                    *kind = Some(text);
                } else if name == "filename" && filename.is_none() {
                    *filename = Some(text);
                }
            }
        } else {
            while field.chunk().await.map_err(|e| ApiError::bad_request(format!("invalid multipart field: {e}")))?.is_some() {}
        }
    }
    if !saw_file {
        return Err(ApiError::bad_request("multipart field 'file' is required"));
    }
    Ok(total)
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FetchUrlRequest {
    /// http:// or https:// URL of a single executable (or archive when kind=archive)
    pub url: String,
    /// Optional filename override; otherwise taken from Content-Disposition / the URL path
    pub filename: Option<String>,
    /// "executable" (default) or "archive"
    pub kind: Option<String>,
}

/// Download a file server-side from http(s):// and stage it exactly like an uploaded file.
/// Used by the dashboard's "fetch from URL" source and by CI/deploy tokens.
#[utoipa::path(post, path = "/api/deploys/fetch-url", request_body = FetchUrlRequest, responses((status = 200, body = UploadInfo)), security(("session" = []), ("bearer" = [])))]
pub async fn fetch_url_handler(
    State(state): State<Arc<ServerState>>,
    auth: AuthCtx,
    ApiJson(req): ApiJson<FetchUrlRequest>,
) -> Result<Json<UploadInfo>, ApiError> {
    require_manage_services_or_token(&auth)?;
    let url = req.url.trim().to_string();
    let upload_id = random_id("upl");
    let dir = state.uploads_dir().join(&upload_id);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| ApiError::internal(format!("cannot create upload staging folder: {e}")))?;
    let incoming = dir.join("incoming");
    let fetched = match urlfetch::fetch_url_to_file(&url, &incoming, state.config.max_upload_size).await {
        Ok(f) => f,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
    };
    if fetched.bytes == 0 {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        return Err(ApiError::validation("the file at that URL is empty"));
    }
    let filename = req
        .filename
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or(fetched.filename.clone())
        .or_else(|| urlfetch::filename_from_url(&fetched.final_url))
        .unwrap_or_else(|| "download".to_string());
    let kind = req.kind.clone().map(|k| k.trim().to_ascii_lowercase()).filter(|k| !k.is_empty());
    match deploy::finalize_upload(state.clone(), upload_id, filename, kind).await {
        Ok(info) => {
            state.audit(&auth.actor, "deploy.fetched_url", &info.upload_id, &format!("url={url} final={} size={}", fetched.final_url, info.size));
            Ok(Json(info))
        }
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            Err(e)
        }
    }
}

#[utoipa::path(post, path = "/api/deploys/upload", params(("filename" = Option<String>, Query, description = "original filename"), ("kind" = Option<String>, Query, description = "executable or archive")), responses((status = 200, body = UploadInfo)), security(("session" = []), ("bearer" = [])))]
pub async fn upload_handler(
    State(state): State<Arc<ServerState>>,
    auth: AuthCtx,
    Query(q): Query<UploadQuery>,
    req: Request,
) -> Result<Json<UploadInfo>, ApiError> {
    require_manage_services_or_token(&auth)?;
    let max = state.config.max_upload_size;
    let upload_id = random_id("upl");
    let dir = state.uploads_dir().join(&upload_id);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| ApiError::internal(format!("cannot create upload staging folder: {e}")))?;
    let incoming = dir.join("incoming");
    let content_type = req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let mut filename = q.filename.clone().filter(|s| !s.trim().is_empty());
    let mut kind = q.kind.clone().filter(|s| !s.trim().is_empty());
    let streamed = if content_type.starts_with("multipart/form-data") {
        multipart_upload(&state, req, &incoming, &mut filename, &mut kind, max).await
    } else {
        raw_upload(req.into_body(), &incoming, max).await
    };
    let size = match streamed {
        Ok(s) => s,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
    };
    if size == 0 {
        let _ = tokio::fs::remove_dir_all(&dir).await;
        return Err(ApiError::validation("uploaded file is empty"));
    }
    let fname = filename.unwrap_or_else(|| "app".to_string());
    match deploy::finalize_upload(state.clone(), upload_id, fname, kind).await {
        Ok(info) => Ok(Json(info)),
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            Err(e)
        }
    }
}

// ===================== deploys / releases =====================

#[utoipa::path(post, path = "/api/apps/{id}/deploys", params(("id" = String, Path, description = "app id")), request_body = DeployFromUpload, responses((status = 202, body = Deploy)), security(("session" = []), ("bearer" = [])))]
pub async fn deploy_from_upload(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<DeployFromUpload>) -> Result<(StatusCode, Json<Deploy>), ApiError> {
    require_manage_services_or_token(&auth)?;
    let d = deploy::deploy_from_upload(state, &id, req, &auth.actor).await?;
    Ok((StatusCode::ACCEPTED, Json(d)))
}

#[utoipa::path(post, path = "/api/apps/{id}/deploys/path", params(("id" = String, Path, description = "app id")), request_body = DeployFromPath, responses((status = 202, body = Deploy)), security(("session" = []), ("bearer" = [])))]
pub async fn deploy_from_path(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<DeployFromPath>) -> Result<(StatusCode, Json<Deploy>), ApiError> {
    require_manage_services_or_token(&auth)?;
    let d = deploy::deploy_from_path(state, &id, req, &auth.actor).await?;
    Ok((StatusCode::ACCEPTED, Json(d)))
}

#[derive(Deserialize)]
pub struct DeployListQuery {
    pub limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/apps/{id}/deploys", params(("id" = String, Path, description = "app id")), responses((status = 200, body = Vec<Deploy>)), security(("session" = []), ("bearer" = [])))]
pub async fn list_deploys(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<DeployListQuery>, _auth: AuthCtx) -> Result<Json<Vec<Deploy>>, ApiError> {
    state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(Json(deploy::deploy_list(&state, &id, q.limit.unwrap_or(50))?))
}

#[utoipa::path(get, path = "/api/apps/{id}/deploys/{deploy_id}", params(("id" = String, Path, description = "app id"), ("deploy_id" = String, Path, description = "deploy id")), responses((status = 200, body = Deploy)), security(("session" = []), ("bearer" = [])))]
pub async fn get_deploy(State(state): State<Arc<ServerState>>, Path((id, deploy_id)): Path<(String, String)>, _auth: AuthCtx) -> Result<Json<Deploy>, ApiError> {
    Ok(Json(deploy::deploy_detail(&state, &id, &deploy_id)?))
}

#[utoipa::path(post, path = "/api/apps/{id}/rollback/{release_id}", params(("id" = String, Path, description = "app id"), ("release_id" = String, Path, description = "release id")), responses((status = 202, body = Deploy)), security(("session" = []), ("bearer" = [])))]
pub async fn rollback(State(state): State<Arc<ServerState>>, Path((id, release_id)): Path<(String, String)>, auth: AuthCtx) -> Result<(StatusCode, Json<Deploy>), ApiError> {
    require_manage_services_or_token(&auth)?;
    let d = deploy::rollback(state, &id, &release_id, &auth.actor).await?;
    Ok((StatusCode::ACCEPTED, Json(d)))
}

#[utoipa::path(get, path = "/api/apps/{id}/releases", params(("id" = String, Path, description = "app id")), responses((status = 200, body = Vec<Release>)), security(("session" = []), ("bearer" = [])))]
pub async fn list_releases(State(state): State<Arc<ServerState>>, Path(id): Path<String>, _auth: AuthCtx) -> Result<Json<Vec<Release>>, ApiError> {
    let app = state.db.get_app(&id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    Ok(Json(deploy::releases_list(&state, &app)?))
}

// ===================== systemd import =====================

fn scan_with_config(state: &Arc<ServerState>, dir: Option<&FsPath>) -> SystemdScan {
    let mut scan = systemd_import::scan_systemd(dir);
    let apps = state.db.list_apps().unwrap_or_default();
    let (pmin, pmax) = state.config.public_port_range;
    for u in scan.units.iter_mut() {
        if !FsPath::new(&u.executable_path).is_file() {
            u.warnings.push(format!("executable {} does not exist on this host", u.executable_path));
        }
        if let Some(p) = u.public_port {
            if let Some(a) = apps.iter().find(|a| a.public_port == p) {
                u.warnings.push(format!("public port {p} is already used by Kriel app '{}'", a.name));
            }
            if p < pmin || p > pmax {
                u.warnings.push(format!("public port {p} is outside KRIEL_PUBLIC_PORT_RANGE {pmin}-{pmax}; the dashboard will show a firewall warning"));
            }
        }
        if apps.iter().any(|a| a.name.eq_ignore_ascii_case(&u.name)) {
            u.warnings.push(format!("an app named '{}' already exists", u.name));
        }
        if u.internal_port.is_none() {
            u.warnings.push("internal port will be auto-assigned from KRIEL_INTERNAL_PORT_RANGE".into());
        }
    }
    scan
}

#[utoipa::path(get, path = "/api/import/systemd", responses((status = 200, body = SystemdScan)), security(("session" = [])))]
pub async fn systemd_scan(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<SystemdScan>, ApiError> {
    require_manage_system(&auth)?;
    Ok(Json(scan_with_config(&state, None)))
}

#[utoipa::path(post, path = "/api/import/systemd", request_body = SystemdImportRequest, responses((status = 200, body = SystemdImportResponse)), security(("session" = [])))]
pub async fn systemd_import(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<SystemdImportRequest>) -> Result<Json<SystemdImportResponse>, ApiError> {
    require_manage_system(&auth)?;
    if req.names.len() > 100 {
        return Err(ApiError::validation("too many units requested (max 100)"));
    }
    Ok(Json(import_systemd_units(state, req.names, &auth.actor, None).await))
}

/// Shared by the API and `kriel import-systemd --apply`.
pub async fn import_systemd_units(state: Arc<ServerState>, names: Vec<String>, actor: &str, dir: Option<&FsPath>) -> SystemdImportResponse {
    let scan = systemd_import::scan_systemd(dir);
    let mut created = Vec::new();
    let mut errors = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(unit) = scan.units.iter().find(|u| u.name == name) else {
            errors.push(SystemdImportError { name, message: "unit was not found in the systemd scan".into() });
            continue;
        };
        let create = systemd_import::base_app_record(unit);
        let app = match apps::create_app_core(&state, create, actor).await {
            Ok(a) => a,
            Err(e) => {
                errors.push(SystemdImportError { name, message: e.message });
                continue;
            }
        };
        // Register the existing executable as release v1.
        let exe_raw = unit.executable_path.trim().to_string();
        let exe = match std::fs::canonicalize(&exe_raw) {
            Ok(p) if p.is_file() => p,
            Ok(_) => {
                apps::rollback_created_app(&state, &app).await;
                errors.push(SystemdImportError { name, message: format!("{exe_raw} is not a file") });
                continue;
            }
            Err(e) => {
                apps::rollback_created_app(&state, &app).await;
                errors.push(SystemdImportError { name, message: format!("executable {exe_raw} is not accessible: {e}") });
                continue;
            }
        };
        let (sha256, size) = match deploy::sha256_file(&exe) {
            Ok(v) => v,
            Err(e) => {
                apps::rollback_created_app(&state, &app).await;
                errors.push(SystemdImportError { name, message: format!("cannot hash executable: {e}") });
                continue;
            }
        };
        let mtime = std::fs::metadata(&exe).ok().and_then(|m| m.modified().ok()).and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
        let release = ReleaseRecord {
            id: rand_id_rel(),
            app_id: app.id.clone(),
            version: 1,
            source_type: SourceType::Path,
            executable_rel: None,
            executable_path: Some(clean_path(&exe)),
            sha256,
            size: size as i64,
            mtime,
            note: Some(format!("imported from systemd units: {}", unit.unit_files.join(", "))),
            created_at: now_ms(),
        };
        if let Err(e) = state.db.insert_release(&release) {
            apps::rollback_created_app(&state, &app).await;
            errors.push(SystemdImportError { name, message: format!("cannot store release: {e}") });
            continue;
        }
        if let Err(e) = state.db.set_current_release(&app.id, Some(&release.id)) {
            apps::rollback_created_app(&state, &app).await;
            errors.push(SystemdImportError { name, message: format!("cannot activate release: {e}") });
            continue;
        }
        let rt = state.manager.ensure_runtime(&app);
        state.manager.set_release_status(&rt, &release, AppState::Asleep, "imported from systemd; idle sleep, waiting for first request", app.internal_port);
        if let Ok(chk) = exec_check::inspect_file(&exe) {
            if let Some(w) = chk.warning {
                tracing::warn!("systemd import '{}': {w}", unit.name);
            }
        }
        state.audit(actor, "systemd.imported", &app.name, &format!("id={} executable={} public_port={} internal_port={}", app.id, release.executable_path.as_deref().unwrap_or(""), app.public_port, app.internal_port));
        if let Ok(Some(fresh)) = state.db.get_app(&app.id) {
            created.push(state.manager.app_summary(&state, &fresh));
        }
    }
    SystemdImportResponse { created, errors }
}

fn rand_id_rel() -> String {
    random_id("rel")
}

// ===================== embedded frontend / OpenAPI =====================

#[derive(RustEmbed)]
#[folder = "../../web-dist/"]
struct FrontendAssets;

const INDEX_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://cdn.modrinth.com; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

async fn static_handler(State(state): State<Arc<ServerState>>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api" || path.starts_with("/api/") {
        return ApiError::not_found("API route not found").into_response();
    }
    if !state.config.serve_frontend {
        return ApiError::not_found("frontend is disabled on this backend (KRIEL_SERVE_FRONTEND=false); host frontend/dist separately").into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let rel = path.trim_start_matches('/');
    if rel.contains("..") || rel.contains('\\') {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let (asset_path, is_index) = if rel.is_empty() {
        ("index.html".to_string(), true)
    } else if let Some(file) = FrontendAssets::get(rel) {
        let _ = file;
        (rel.to_string(), false)
    } else {
        // SPA fallback for client-side routes without a file extension; missing assets stay 404.
        let last = rel.rsplit('/').next().unwrap_or(rel);
        if last.contains('.') {
            return StatusCode::NOT_FOUND.into_response();
        }
        ("index.html".to_string(), true)
    };
    let Some(content) = FrontendAssets::get(&asset_path) else {
        return (StatusCode::NOT_FOUND, "frontend build is missing; rebuild with `npm run build` in frontend/").into_response();
    };
    let mime = if asset_path.ends_with(".html") {
        "text/html; charset=utf-8".to_string()
    } else if asset_path.ends_with(".js") || asset_path.ends_with(".mjs") {
        "text/javascript; charset=utf-8".to_string()
    } else if asset_path.ends_with(".css") {
        "text/css; charset=utf-8".to_string()
    } else if asset_path.ends_with(".svg") {
        "image/svg+xml".to_string()
    } else if asset_path.ends_with(".json") {
        "application/json".to_string()
    } else if asset_path.ends_with(".woff2") {
        "font/woff2".to_string()
    } else if asset_path.ends_with(".woff") {
        "font/woff".to_string()
    } else if asset_path.ends_with(".ico") {
        "image/x-icon".to_string()
    } else if asset_path.ends_with(".png") {
        "image/png".to_string()
    } else if asset_path.ends_with(".jpg") || asset_path.ends_with(".jpeg") {
        "image/jpeg".to_string()
    } else if asset_path.ends_with(".webp") {
        "image/webp".to_string()
    } else if asset_path.ends_with(".txt") {
        "text/plain; charset=utf-8".to_string()
    } else if asset_path.ends_with(".webmanifest") {
        "application/manifest+json".to_string()
    } else {
        mime_guess::from_path(&asset_path).first_or_octet_stream().to_string()
    };
    let cache = if is_index { "no-cache" } else { "public, max-age=31536000, immutable" };
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache)
        .header("x-content-type-options", "nosniff");
    if asset_path.ends_with(".html") {
        builder = builder.header("content-security-policy", INDEX_CSP);
    }
    let mut resp = builder.body(axum::body::Body::from(content.data.into_owned())).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if req.method() == Method::HEAD {
        *resp.body_mut() = axum::body::Body::empty();
    }
    resp
}

struct SecurityAddon;
impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme("session", SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::new(SESSION_COOKIE))));
        components.add_security_scheme("bearer", SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)));
    }
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Kriel API", version = env!("CARGO_PKG_VERSION"), description = "REST API for Kriel, a lightweight self-hosted PaaS for plain processes. Mutating session-authenticated requests need the X-CSRF-Token header returned by login/setup/me. See docs/CONTRACT.md for SSE event formats."),
    paths(
        health, meta, auth_login, auth_setup, auth_logout, auth_me, auth_password,
        list_users, create_user, update_user, delete_user,
        list_tokens, create_token, delete_token, list_audit, get_settings_env, get_update_info, check_update, install_update,
        list_apps, create_app, get_app, update_app, delete_app, start_app, stop_app, restart_app, app_events,
        get_env, put_env, import_env, export_env,
        get_logs, stream_logs, download_logs, app_metrics, host_metrics,
        stream_events,
        fs_list, fs_check, upload_handler, fetch_url_handler, deploy_from_upload, deploy_from_path, list_deploys, get_deploy, rollback, list_releases,
        systemd_scan, systemd_import,
    ),
    components(schemas(
        ErrorEnvelope, ErrorBody, AuthResponse, UserInfo, UserAccount, UserCreate, UserUpdate, LoginRequest, PasswordChange,
        Meta, Features, MetaDefaults, FirewallInfo, FirewallCommand,
        AppSummary, AppDetail, AppCreate, AppUpdate, RuntimeStatus, Limits, FeatureNote, EnvItem, EnvImport, AppEnvUpdate, EnvVar,
        AppState, ProxyMode, HealthType, RestartPolicy, DesiredState, SourceType,
        StateEvent, LogLine, MetricPoint, HostPoint, HostLive, DiskUsage, AppMetricsResponse, HostMetricsResponse,
        UploadInfo, ArchiveFile, ExecutableInfo, Deploy, DeployLogLine, Release, DeployFromUpload, DeployFromPath, FetchUrlRequest,
        ApiToken, ApiTokenCreate, ApiTokenCreated, AuditEntry, SettingsEnv, EnvVarSetting, UpdateInfo, UpdateInstallResponse,
        FsListing, FsEntry, FsCheckRequest, FsCheckResponse, SystemdProposed, SystemdScan, SystemdImportRequest, SystemdImportResponse, SystemdImportError,
    )),
    modifiers(&SecurityAddon)
)]
struct ApiDoc;

pub fn openapi_doc() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

pub async fn openapi_json() -> Json<serde_json::Value> {
    Json(serde_json::to_value(openapi_doc()).unwrap_or_else(|_| json!({})))
}

/// Small helper used by `main` and tests to serve the app on an already-bound listener.
pub async fn serve(state: Arc<ServerState>, listener: tokio::net::TcpListener, shutdown: impl std::future::Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
    let router = build_router(state);
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await
}

/// Unused import guard for Duration; SSE helpers in apps.rs use it.
const _: Option<Duration> = None;
