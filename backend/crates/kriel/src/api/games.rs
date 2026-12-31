use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use crate::error::ApiError;
use crate::game;
use crate::game_backup;
use crate::game_files;
use crate::game_mods;
use crate::models::*;
use crate::state::AppState as ServerState;

use super::{require_admin, require_delete_services, require_manage_game_files, require_manage_services, ApiJson, AuthCtx};

#[derive(Deserialize, Default)]
pub struct PathQuery {
    pub path: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct ModsQuery {
    pub check: Option<String>,
}

#[derive(Deserialize)]
pub struct ModSearchQuery {
    pub q: Option<String>,
    pub limit: Option<usize>,
    pub all: Option<String>,
}

#[derive(Deserialize)]
pub struct UploadQuery {
    pub path: Option<String>,
    pub filename: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct WorldQuery {
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub struct ModAutoUpdate {
    pub auto_update: bool,
}

#[derive(Deserialize, Default)]
pub struct HorizonUpdateRequest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub release: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct EasyHorizonVersionsQuery {
    pub refresh: Option<String>,
}

pub fn routes() -> Router<Arc<ServerState>> {
    Router::new()
        .route("/games/meta", get(game_meta))
        .route("/games/minecraft/versions", get(mc_versions))
        .route("/games/minecraft/versions/{version}/loaders", get(mc_loaders))
        .route("/games/easy-horizon/versions", get(easy_horizon_versions))
        .route("/games", get(list_games).post(create_game))
        .route("/games/{id}", get(get_game).patch(update_game).delete(delete_game))
        .route("/games/{id}/start", post(start_game))
        .route("/games/{id}/stop", post(stop_game))
        .route("/games/{id}/restart", post(restart_game))
        .route("/games/{id}/kill", post(kill_game))
        .route("/games/{id}/update-horizon", post(update_horizon))
        .route("/games/{id}/console", post(send_console))
        .route("/games/{id}/backups", get(list_backups).post(run_backup))
        .route("/games/{id}/backups/{filename}/download", get(download_backup))
        .route("/games/{id}/backups/{filename}", delete(delete_backup))
        .route("/games/{id}/mods", get(list_mods).post(install_mod))
        .route("/games/{id}/mods/search", get(search_mods))
        .route("/games/{id}/mods/update", post(update_mods))
        .route("/games/{id}/mods/upload", post(upload_mod).layer(DefaultBodyLimit::disable()))
        .route("/games/{id}/mods/{project_id}", delete(delete_mod).patch(patch_mod))
        .route("/games/{id}/files", get(list_files).delete(delete_file))
        .route("/games/{id}/files/read", get(read_file))
        .route("/games/{id}/files/write", axum::routing::put(write_file))
        .route("/games/{id}/files/mkdir", post(mkdir))
        .route("/games/{id}/files/rename", post(rename_file))
        .route("/games/{id}/files/extract", post(extract_file))
        .route("/games/{id}/files/download", get(download_file))
        .route("/games/{id}/files/upload", post(upload_file).layer(DefaultBodyLimit::disable()))
        .route("/games/{id}/world", post(upload_world).layer(DefaultBodyLimit::disable()))
}

async fn game_meta(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<GameMeta>, ApiError> {
    require_admin(&auth)?;
    Ok(Json(game::game_meta(&state)))
}

async fn mc_versions(State(_state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<McVersionsResponse>, ApiError> {
    require_admin(&auth)?;
    Ok(Json(game::mc_versions().await?))
}

async fn mc_loaders(State(_state): State<Arc<ServerState>>, Path(version): Path<String>, auth: AuthCtx) -> Result<Json<LoaderVersionsResponse>, ApiError> {
    require_admin(&auth)?;
    Ok(Json(game::loader_versions(&version).await?))
}

async fn easy_horizon_versions(
    State(_state): State<Arc<ServerState>>,
    Query(q): Query<EasyHorizonVersionsQuery>,
    auth: AuthCtx,
) -> Result<Json<EasyHorizonVersionsResponse>, ApiError> {
    require_admin(&auth)?;
    let refresh = matches!(q.refresh.as_deref().map(str::trim), Some("1" | "true" | "yes"));
    Ok(Json(game::easy_horizon_versions(refresh).await?))
}

async fn list_games(State(state): State<Arc<ServerState>>, auth: AuthCtx) -> Result<Json<Vec<GameServerSummary>>, ApiError> {
    require_admin(&auth)?;
    Ok(Json(game::list(&state)?))
}

async fn create_game(State(state): State<Arc<ServerState>>, auth: AuthCtx, ApiJson(req): ApiJson<GameCreate>) -> Result<(StatusCode, Json<GameServerDetail>), ApiError> {
    require_manage_services(&auth)?;
    let detail = game::create(&state, req, &auth.actor).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn get_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameServerDetail>, ApiError> {
    require_admin(&auth)?;
    Ok(Json(game::detail(&state, &id)?))
}

async fn update_game(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    auth: AuthCtx,
    ApiJson(req): ApiJson<GameUpdate>,
) -> Result<Json<GameServerDetail>, ApiError> {
    let backup_only = req.name.is_none()
        && req.memory_mb.is_none()
        && req.xms_mb.is_none()
        && req.custom_args.is_none()
        && req.public_port.is_none()
        && req.internal_port.is_none()
        && req.motd.is_none()
        && req.mc_version.is_none()
        && req.loader_version.is_none();
    if backup_only && auth.permissions.can_manage_game_files {
        require_manage_game_files(&auth)?;
    } else {
        require_manage_services(&auth)?;
    }
    Ok(Json(game::update(&state, &id, req, &auth.actor).await?))
}

async fn delete_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_delete_services(&auth)?;
    game::delete(&state, &id, &auth.actor).await?;
    Ok(Json(serde_json::json!({})))
}

async fn ensure_installed(state: &ServerState, id: &str) -> Result<(), ApiError> {
    let game = state.db.get_game(id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    if game.install_state != "ready" {
        return Err(ApiError::validation(if game.install_state == "failed" {
            "installation failed; delete this server and create it again"
        } else {
            "server is still installing; wait for installation to finish"
        }));
    }
    Ok(())
}

async fn start_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameServerDetail>, ApiError> {
    require_manage_services(&auth)?;
    ensure_installed(&state, &id).await?;
    state.manager.start_app(&id).await?;
    state.audit(&auth.actor, "game.started", &id, "");
    Ok(Json(game::detail(&state, &id)?))
}

async fn stop_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameServerDetail>, ApiError> {
    require_manage_services(&auth)?;
    state.manager.stop_app(&id).await?;
    state.audit(&auth.actor, "game.stopped", &id, "");
    Ok(Json(game::detail(&state, &id)?))
}

async fn restart_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameServerDetail>, ApiError> {
    require_manage_services(&auth)?;
    ensure_installed(&state, &id).await?;
    state.manager.restart_app(&id).await?;
    state.audit(&auth.actor, "game.restarted", &id, "");
    Ok(Json(game::detail(&state, &id)?))
}

async fn kill_game(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameServerDetail>, ApiError> {
    require_manage_services(&auth)?;
    state.db.get_game(&id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    state.manager.kill_app(&id).await?;
    state.audit(&auth.actor, "game.killed", &id, "");
    Ok(Json(game::detail(&state, &id)?))
}

async fn update_horizon(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    auth: AuthCtx,
    ApiJson(req): ApiJson<HorizonUpdateRequest>,
) -> Result<Json<GameServerDetail>, ApiError> {
    require_manage_services(&auth)?;
    Ok(Json(game::start_horizon_update(&state, &id, &auth.actor, req.version, req.release).await?))
}

async fn send_console(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<ConsoleCommand>) -> Result<Json<serde_json::Value>, ApiError> {
    require_manage_services(&auth)?;
    game::send_console(&state, &id, &req.command).await?;
    Ok(Json(serde_json::json!({})))
}

// ---------------- mods ----------------

async fn list_mods(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<ModsQuery>, auth: AuthCtx) -> Result<Json<Vec<GameModInfo>>, ApiError> {
    require_manage_game_files(&auth)?;
    let check = matches!(q.check.as_deref().map(str::trim), Some("1") | Some("true") | Some("yes"));
    Ok(Json(game_mods::list(&state, &id, check).await?))
}

async fn search_mods(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<ModSearchQuery>, auth: AuthCtx) -> Result<Json<ModSearchResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let all = matches!(q.all.as_deref().map(str::trim), Some("1") | Some("true") | Some("yes"));
    Ok(Json(game_mods::search(&state, &id, q.q.as_deref().unwrap_or(""), q.limit.unwrap_or(20), all).await?))
}

async fn install_mod(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<ModInstallRequest>) -> Result<(StatusCode, Json<GameModInfo>), ApiError> {
    require_manage_game_files(&auth)?;
    let info = game_mods::install(&state, &id, &req.project_id).await?;
    state.audit(&auth.actor, "game.mod_installed", &id, &format!("project={} version={} file={}", info.project_id, info.version_number, info.filename));
    Ok((StatusCode::CREATED, Json(info)))
}

async fn update_mods(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<ModUpdateRequest>) -> Result<Json<ModsUpdateResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let explicit = req.project_ids.is_some();
    let resp = game_mods::update_mods(&state, &id, req.project_ids, !explicit).await?;
    state.audit(&auth.actor, "game.mods_updated", &id, &format!("updated={:?} failed={}", resp.updated, resp.failed.len()));
    Ok(Json(resp))
}

async fn delete_mod(State(state): State<Arc<ServerState>>, Path((id, project_id)): Path<(String, String)>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_manage_game_files(&auth)?;
    game_mods::delete_mod(&state, &id, &project_id)?;
    state.audit(&auth.actor, "game.mod_deleted", &id, &format!("project={project_id}"));
    Ok(Json(serde_json::json!({})))
}

async fn patch_mod(State(state): State<Arc<ServerState>>, Path((id, project_id)): Path<(String, String)>, auth: AuthCtx, ApiJson(req): ApiJson<ModAutoUpdate>) -> Result<Json<GameModInfo>, ApiError> {
    require_manage_game_files(&auth)?;
    Ok(Json(game_mods::set_auto_update(&state, &id, &project_id, req.auto_update).await?))
}

// ---------------- files ----------------

async fn list_files(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<PathQuery>, auth: AuthCtx) -> Result<Json<GameFileListing>, ApiError> {
    require_manage_game_files(&auth)?;
    Ok(Json(game_files::list_files(&state, &id, q.path.as_deref().unwrap_or(""))?))
}

async fn read_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<PathQuery>, auth: AuthCtx) -> Result<Json<GameFileRead>, ApiError> {
    require_manage_game_files(&auth)?;
    let p = q.path.as_deref().unwrap_or("");
    if p.trim().is_empty() {
        return Err(ApiError::validation("path is required"));
    }
    let st = state.clone();
    let id2 = id.clone();
    let p2 = p.to_string();
    tokio::task::spawn_blocking(move || game_files::read_file(&st, &id2, &p2))
        .await
        .map_err(|e| ApiError::internal(format!("read task failed: {e}")))?
        .map(Json)
}

async fn write_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<GameFileWrite>) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let st = state.clone();
    let id2 = id.clone();
    let res = tokio::task::spawn_blocking(move || game_files::write_file(&st, &id2, &req.path, &req.content))
        .await
        .map_err(|e| ApiError::internal(format!("write task failed: {e}")))??;
    state.audit(&auth.actor, "game.file_written", &id, &format!("path={}", res.path));
    Ok(Json(res))
}

async fn mkdir(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<GameFilePath>) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let st = state.clone();
    let id2 = id.clone();
    let res = tokio::task::spawn_blocking(move || game_files::make_dir(&st, &id2, &req.path))
        .await
        .map_err(|e| ApiError::internal(format!("mkdir task failed: {e}")))??;
    state.audit(&auth.actor, "game.folder_created", &id, &format!("path={}", res.path));
    Ok(Json(res))
}

async fn rename_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<GameFileRename>) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let st = state.clone();
    let id2 = id.clone();
    let from_log = req.from.clone();
    let res = tokio::task::spawn_blocking(move || game_files::rename_path(&st, &id2, &req.from, &req.to))
        .await
        .map_err(|e| ApiError::internal(format!("rename task failed: {e}")))??;
    state.audit(&auth.actor, "game.file_renamed", &id, &format!("{} -> {}", from_log, res.path));
    Ok(Json(res))
}

async fn delete_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<PathQuery>, auth: AuthCtx) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let p = q.path.clone().unwrap_or_default();
    if p.trim().is_empty() {
        return Err(ApiError::validation("path is required"));
    }
    let st = state.clone();
    let id2 = id.clone();
    let res = tokio::task::spawn_blocking(move || game_files::delete_path(&st, &id2, &p))
        .await
        .map_err(|e| ApiError::internal(format!("delete task failed: {e}")))??;
    state.audit(&auth.actor, "game.file_deleted", &id, &format!("path={}", res.path));
    Ok(Json(res))
}

async fn extract_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx, ApiJson(req): ApiJson<GameFileExtract>) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let st = state.clone();
    let id2 = id.clone();
    let res = tokio::task::spawn_blocking(move || game_files::extract_archive(&st, &id2, &req.path, req.target.as_deref()))
        .await
        .map_err(|e| ApiError::internal(format!("extract task failed: {e}")))??;
    state.audit(&auth.actor, "game.archive_extracted", &id, &format!("path={}", res.path));
    Ok(Json(res))
}

async fn download_file(State(state): State<Arc<ServerState>>, Path(id): Path<String>, Query(q): Query<PathQuery>, auth: AuthCtx) -> Result<Response, ApiError> {
    require_manage_game_files(&auth)?;
    let p = q.path.clone().unwrap_or_default();
    if p.trim().is_empty() {
        return Err(ApiError::validation("path is required"));
    }
    let (game, _app) = game::load_pair(&state, &id)?;
    let root = std::fs::canonicalize(&game.server_dir).map_err(|e| ApiError::validation(format!("server folder is not accessible: {e}")))?;
    let cleaned = p.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for comp in cleaned.trim_start_matches('/').split('/') {
        match comp {
            "" | "." => continue,
            ".." => return Err(ApiError::forbidden("path escapes the server folder")),
            c => parts.push(c),
        }
    }
    let mut target = root.clone();
    for part in parts {
        target = target.join(part);
    }
    let canon = std::fs::canonicalize(&target).map_err(|_| ApiError::not_found("file not found"))?;
    if canon != root && !canon.starts_with(&root) {
        return Err(ApiError::forbidden("path resolves outside the server folder"));
    }
    if !canon.is_file() {
        return Err(ApiError::validation("path is not a file"));
    }
    let meta = std::fs::metadata(&canon).map_err(|e| ApiError::validation(format!("cannot read file: {e}")))?;
    let filename = canon.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "download".into());
    let safe_name: String = filename.chars().filter(|c| *c != '"' && *c != '\r' && *c != '\n').collect();
    let mime = mime_guess::from_path(&canon).first_or_octet_stream().to_string();
    let file = tokio::fs::File::open(&canon).await.map_err(|e| ApiError::internal(format!("cannot open file: {e}")))?;
    let stream = ReaderStream::new(file);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{safe_name}\""))
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError::internal(format!("response error: {e}")))
        .map(|r| r.into_response())
}

async fn upload_file(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Query(q): Query<UploadQuery>,
    auth: AuthCtx,
    req: Request,
) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let filename = q.filename.as_deref().unwrap_or("").trim();
    if filename.is_empty() {
        return Err(ApiError::validation("filename query parameter is required"));
    }
    let (dest, rel) = game_files::upload_destination(&state, &id, q.path.as_deref().unwrap_or(""), filename)?;
    let max = state.config.max_upload_size;
    let parent = dest.parent().ok_or_else(|| ApiError::internal("invalid upload destination"))?.to_path_buf();
    let tmp = parent.join(format!(".kriel-upload-{}", crate::crypto::random_id("tmp")));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .await
        .map_err(|e| ApiError::internal(format!("cannot create upload temp file: {e}")))?;
    let mut stream = req.into_body().into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(ApiError::bad_request(format!("upload stream error: {e}")));
            }
        };
        total += bytes.len() as u64;
        if total > max {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::payload_too_large(format!("upload exceeds KRIEL_MAX_UPLOAD_SIZE ({})", crate::config::Config::size_label(max))));
        }
        if let Err(e) = file.write_all(&bytes).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::internal(format!("cannot write upload: {e}")));
        }
    }
    if let Err(e) = file.flush().await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(format!("cannot flush upload: {e}")));
    }
    drop(file);
    if total == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::validation("uploaded file is empty"));
    }
    let dest2 = dest.clone();
    let tmp2 = tmp.clone();
    tokio::task::spawn_blocking(move || game_files::replace_upload_file(&tmp2, &dest2))
        .await
        .map_err(|e| ApiError::internal(format!("upload finalize task failed: {e}")))??;
    state.audit(&auth.actor, "game.file_uploaded", &id, &format!("path={rel} size={total}"));
    Ok(Json(GameFileActionResponse { path: rel.clone(), message: format!("Uploaded {rel} ({total} bytes)") }))
}


async fn upload_world(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Query(q): Query<WorldQuery>,
    auth: AuthCtx,
    req: Request,
) -> Result<Json<GameFileActionResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let (game, app) = game::load_pair(&state, &id)?;
    if game.install_state != "ready" {
        return Err(ApiError::validation("wait for the server installation to finish before uploading a world"));
    }
    let live = state.manager.runtime_status(&id);
    if app.desired_state != crate::models::DesiredState::Stopped || live.pid.is_some() || live.state.is_active() || live.state == crate::models::AppState::Starting {
        return Err(ApiError::validation("stop the server before uploading a world"));
    }
    let rt = state.manager.get_runtime(&id).ok_or_else(|| ApiError::not_found("game server runtime not found"))?;
    let _op = rt.op_lock.lock().await;
    // Re-check after acquiring the lifecycle lock so the server cannot be started mid-upload.
    let (_g2, app2) = game::load_pair(&state, &id)?;
    let live2 = state.manager.runtime_status(&id);
    if app2.desired_state != crate::models::DesiredState::Stopped || live2.pid.is_some() || live2.state.is_active() || live2.state == crate::models::AppState::Starting {
        return Err(ApiError::validation("stop the server before uploading a world"));
    }
    let world_name = game_files::sanitize_world_name(q.name.as_deref().unwrap_or("world"))?;
    let tmp = state.uploads_dir().join(format!("{}.zip", crate::crypto::random_id("world")));
    let max = state.config.max_upload_size;
    let mut file = tokio::fs::File::create(&tmp).await.map_err(|e| ApiError::internal(format!("cannot create world upload file: {e}")))?;
    let mut stream = req.into_body().into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(ApiError::bad_request(format!("world upload stream error: {e}")));
            }
        };
        total += bytes.len() as u64;
        if total > max {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::payload_too_large(format!(
                "world upload exceeds KRIEL_MAX_UPLOAD_SIZE ({})",
                crate::config::Config::size_label(max)
            )));
        }
        if let Err(e) = file.write_all(&bytes).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::internal(format!("cannot write world upload: {e}")));
        }
    }
    let _ = file.flush().await;
    drop(file);
    if total == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::validation("uploaded world zip is empty"));
    }
    // Quick ZIP signature check (read only the first 2 bytes).
    let is_zip = {
        use tokio::io::AsyncReadExt;
        let mut head = [0u8; 2];
        match tokio::fs::File::open(&tmp).await {
            Ok(mut f) => f.read_exact(&mut head).await.is_ok() && &head == b"PK",
            Err(_) => false,
        }
    };
    if !is_zip {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::validation("world upload must be a .zip archive"));
    }
    let st = state.clone();
    let id2 = id.clone();
    let tmp2 = tmp.clone();
    let world2 = world_name.clone();
    let res = tokio::task::spawn_blocking(move || game_files::import_world(&st, &id2, &tmp2, &world2))
        .await
        .map_err(|e| ApiError::internal(format!("world import task failed: {e}")))?;
    let _ = tokio::fs::remove_file(&tmp).await;
    let resp = res?;
    state.audit(&auth.actor, "game.world_uploaded", &id, &format!("world={world_name} bytes={total}"));
    Ok(Json(resp))
}


// ---------------- backups ----------------

async fn list_backups(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameBackupsResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    Ok(Json(game_backup::list(&state, &id)?))
}

async fn run_backup(State(state): State<Arc<ServerState>>, Path(id): Path<String>, auth: AuthCtx) -> Result<Json<GameBackupsResponse>, ApiError> {
    require_manage_game_files(&auth)?;
    let resp = game_backup::run(state.clone(), &id, &auth.actor, false).await?;
    Ok(Json(resp))
}

async fn delete_backup(State(state): State<Arc<ServerState>>, Path((id, filename)): Path<(String, String)>, auth: AuthCtx) -> Result<Json<serde_json::Value>, ApiError> {
    require_manage_game_files(&auth)?;
    game_backup::delete_backup(&state, &id, &filename)?;
    state.audit(&auth.actor, "game.backup_deleted", &id, &format!("filename={filename}"));
    Ok(Json(serde_json::json!({})))
}

async fn download_backup(State(state): State<Arc<ServerState>>, Path((id, filename)): Path<(String, String)>, auth: AuthCtx) -> Result<Response, ApiError> {
    require_manage_game_files(&auth)?;
    let path = game_backup::backup_file_path(&state, &id, &filename)?;
    let meta = tokio::fs::metadata(&path).await.map_err(|e| ApiError::internal(format!("cannot read backup metadata: {e}")))?;
    let file = tokio::fs::File::open(&path).await.map_err(|e| ApiError::internal(format!("cannot open backup: {e}")))?;
    let stream = ReaderStream::new(file);
    let filename = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| filename.clone());
    let safe_name: String = filename.chars().filter(|c| *c != '"' && *c != '\r' && *c != '\n').collect();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/gzip")
        .header(header::CONTENT_LENGTH, meta.len().to_string())
        .header(header::CONTENT_DISPOSITION, format!("attachment; filename=\"{safe_name}\""))
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError::internal(format!("response error: {e}")))
        .map(|r| r.into_response())
}


async fn upload_mod(
    State(state): State<Arc<ServerState>>,
    Path(id): Path<String>,
    Query(q): Query<WorldQuery>,
    auth: AuthCtx,
    req: Request,
) -> Result<(StatusCode, Json<GameModInfo>), ApiError> {
    require_manage_game_files(&auth)?;
    let (game_rec, _) = game::load_pair(&state, &id)?;
    let mut filename = game_mods::validate_local_mod_name(&game_rec.loader, q.name.as_deref().unwrap_or(""))?;
    let mods_dir = game_mods::mods_dir_for(&state, &id)?;
    tokio::fs::create_dir_all(&mods_dir)
        .await
        .map_err(|e| ApiError::internal(format!("cannot create mods folder: {e}")))?;
    let tmp = mods_dir.join(format!(".kriel-mod-{}.part", crate::crypto::random_id("tmp")));
    let max = state.config.max_upload_size;
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .await
        .map_err(|e| ApiError::internal(format!("cannot create mod uploaded file: {e}")))?;
    let mut stream = req.into_body().into_data_stream();
    let mut total = 0u64;
    while let Some(chunk) = stream.next().await {
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(ApiError::bad_request(format!("mod upload stream error: {e}")));
            }
        };
        total += bytes.len() as u64;
        if total > max {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::payload_too_large(format!(
                "mod upload exceeds KRIEL_MAX_UPLOAD_SIZE ({})",
                crate::config::Config::size_label(max)
            )));
        }
        if let Err(e) = file.write_all(&bytes).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::internal(format!("cannot write mod upload: {e}")));
        }
    }
    if let Err(e) = file.flush().await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(format!("cannot flush mod upload: {e}")));
    }
    drop(file);
    if total == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::validation("uploaded mod file is empty"));
    }
    // Basic ZIP/JAR signature check (PK).
    let is_jar = {
        use tokio::io::AsyncReadExt;
        let mut head = [0u8; 2];
        match tokio::fs::File::open(&tmp).await {
            Ok(mut f) => f.read_exact(&mut head).await.is_ok() && &head == b"PK",
            Err(_) => false,
        }
    };
    if !is_jar {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::validation("uploaded mod must be a .jar or .hmod (ZIP) file"));
    }
    if game_rec.loader == game::LOADER_EASY_HORIZON {
        match game_mods::validate_hmod_upload(&tmp) {
            Ok(storage_name) => filename = storage_name,
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(e);
            }
        }
    }
    let dest = mods_dir.join(&filename);
    if let Ok(sm) = std::fs::symlink_metadata(&dest) {
        if sm.file_type().is_symlink() {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
        }
    }
    #[cfg(windows)]
    if dest.exists() {
        let _ = tokio::fs::remove_file(&dest);
    }
    if let Err(e) = tokio::fs::rename(&tmp, &dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(format!("cannot store mod file: {e}")));
    }
    let info = match game_mods::register_local_mod(state.clone(), &id, &filename) {
        Ok(info) => info,
        Err(e) => {
            let _ = tokio::fs::remove_file(&dest).await;
            return Err(e);
        }
    };
    state.audit(&auth.actor, "game.mod_uploaded", &id, &format!("filename={filename} size={total}"));
    Ok((StatusCode::CREATED, Json(info)))
}
