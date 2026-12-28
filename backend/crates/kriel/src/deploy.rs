use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::archive::{self, ArchiveFormat, ExtractLimits};
use crate::error::ApiError;
use crate::exec_check;
use crate::logs::format_ts;
use crate::models::*;
use crate::state::{AppState as ServerState, ServerEvent};

pub fn sha256_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

fn sanitize_executable_name(filename: &str) -> String {
    let base = filename.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or(base.as_str());
    let cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
        .take(120)
        .collect();
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() {
        "app".to_string()
    } else {
        cleaned
    }
}

fn write_meta(upload_dir: &Path, info: &UploadInfo) -> Result<(), String> {
    let tmp = upload_dir.join("meta.json.tmp");
    let final_path = upload_dir.join("meta.json");
    let data = serde_json::to_vec_pretty(info).map_err(|e| e.to_string())?;
    fs::write(&tmp, data).map_err(|e| format!("cannot write upload metadata: {e}"))?;
    fs::rename(&tmp, &final_path).map_err(|e| format!("cannot store upload metadata: {e}"))?;
    Ok(())
}

fn validate_upload_id(upload_id: &str) -> Result<(), ApiError> {
    if upload_id.starts_with("upl_") && upload_id.len() <= 48 && upload_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(())
    } else {
        Err(ApiError::validation("invalid upload_id"))
    }
}

pub fn read_upload_info(state: &ServerState, upload_id: &str) -> Result<(UploadInfo, PathBuf), ApiError> {
    validate_upload_id(upload_id)?;
    let dir = state.uploads_dir().join(upload_id);
    let meta = dir.join("meta.json");
    let data = fs::read(&meta).map_err(|_| ApiError::not_found("upload not found or already deployed (uploads expire after 24h)"))?;
    let info: UploadInfo = serde_json::from_slice(&data).map_err(|e| ApiError::internal(format!("invalid upload metadata: {e}")))?;
    Ok((info, dir))
}

/// Convert an uploaded file that was streamed to `<uploads>/<id>/incoming` into an inspectable
/// upload: extract archives safely (or place the executable) and return the listing used by the UI.
pub async fn finalize_upload(state: Arc<ServerState>, upload_id: String, filename: String, kind: Option<String>) -> Result<UploadInfo, ApiError> {
    let state2 = state.clone();
    let res = tokio::task::spawn_blocking(move || finalize_upload_blocking(&state2, &upload_id, &filename, kind.as_deref())).await;
    match res {
        Ok(r) => r,
        Err(e) => Err(ApiError::internal(format!("upload processing task failed: {e}"))),
    }
}

fn finalize_upload_blocking(state: &ServerState, upload_id: &str, filename: &str, kind_arg: Option<&str>) -> Result<UploadInfo, ApiError> {
    validate_upload_id(upload_id)?;
    let upload_dir = state.uploads_dir().join(upload_id);
    let incoming = upload_dir.join("incoming");
    let cleanup = || {
        let _ = fs::remove_dir_all(&upload_dir);
    };
    if !incoming.is_file() {
        return Err(ApiError::bad_request("upload data is missing"));
    }
    let filename_clean: String = filename.chars().filter(|c| !c.is_control()).take(200).collect();
    let fmt = archive::format_from_filename(&filename_clean);
    let (kind, fmt): (&str, Option<ArchiveFormat>) = match kind_arg.map(|k| k.trim().to_ascii_lowercase()).as_deref() {
        Some("executable") | Some("binary") => ("executable", None),
        Some("archive") => match fmt {
            Some(f) => ("archive", Some(f)),
            None => {
                cleanup();
                return Err(ApiError::validation("unsupported archive type: use .zip, .tar.gz, .tgz, .tar.xz or .txz"));
            }
        },
        Some(other) => {
            cleanup();
            return Err(ApiError::validation(format!("invalid kind '{other}': expected 'executable' or 'archive'")));
        }
        None => match fmt {
            Some(f) => ("archive", Some(f)),
            None => ("executable", None),
        },
    };
    let (sha256, size) = match sha256_file(&incoming) {
        Ok(v) => v,
        Err(e) => {
            cleanup();
            return Err(ApiError::internal(format!("cannot read uploaded file: {e}")));
        }
    };
    let content_dir = upload_dir.join("content");
    if let Err(e) = fs::create_dir_all(&content_dir) {
        cleanup();
        return Err(ApiError::internal(format!("cannot create upload staging folder: {e}")));
    }
    let result: Result<UploadInfo, ApiError> = match kind {
        "executable" => (|| {
            let name = sanitize_executable_name(&filename_clean);
            let dest = content_dir.join(&name);
            fs::rename(&incoming, &dest).map_err(|e| ApiError::internal(format!("cannot store uploaded executable: {e}")))?;
            crate::platform::make_executable(&dest).map_err(|e| ApiError::internal(format!("cannot set executable bit: {e}")))?;
            let chk = exec_check::inspect_file(&dest).map_err(|e| ApiError::internal(format!("cannot inspect executable: {e}")))?;
            let info = UploadInfo {
                upload_id: upload_id.to_string(),
                kind: "executable".into(),
                filename: name.clone(),
                size,
                sha256: sha256.clone(),
                files: vec![ArchiveFile { path: name.clone(), size, kind: "file".into(), executable: true }],
                executables: vec![ExecutableInfo {
                    path: name.clone(),
                    format: chk.format,
                    arch: chk.arch,
                    compatible: chk.compatible,
                    recommended: chk.compatible,
                    warning: chk.warning,
                }],
                suggested_entrypoint: Some(name),
            };
            Ok(info)
        })(),
        "archive" => (|| {
            let fmt = fmt.expect("archive format checked");
            let max_total = state.config.max_upload_size.saturating_mul(4).max(256 * 1024 * 1024).min(4 * 1024 * 1024 * 1024);
            let limits = ExtractLimits { max_total_bytes: max_total, max_files: 10_000 };
            let entries = archive::extract_archive(&incoming, &content_dir, fmt, limits)
                .map_err(|e| ApiError::validation(format!("archive rejected: {e}")))?;
            let _ = fs::remove_file(&incoming);
            let inspected = archive::inspect_extracted(entries, &content_dir);
            Ok(UploadInfo {
                upload_id: upload_id.to_string(),
                kind: "archive".into(),
                filename: filename_clean.clone(),
                size,
                sha256: sha256.clone(),
                files: inspected.files,
                executables: inspected.executables,
                suggested_entrypoint: inspected.suggested_entrypoint,
            })
        })(),
        _ => unreachable!(),
    };
    match result {
        Ok(info) => {
            if let Err(e) = write_meta(&upload_dir, &info) {
                cleanup();
                return Err(ApiError::internal(e));
            }
            Ok(info)
        }
        Err(e) => {
            cleanup();
            Err(e)
        }
    }
}

fn entrypoint_required(state: &ServerState, info: &UploadInfo, message: &str) -> ApiError {
    let _ = state;
    ApiError::new(StatusCode::BAD_REQUEST, "entrypoint_required", message).with_details(json!({
        "upload_id": info.upload_id,
        "executables": info.executables,
    }))
}

fn choose_entrypoint(state: &ServerState, info: &UploadInfo, requested: Option<&str>) -> Result<String, ApiError> {
    if info.kind == "executable" {
        return info
            .executables
            .first()
            .map(|e| e.path.clone())
            .or_else(|| info.files.first().map(|f| f.path.clone()))
            .ok_or_else(|| ApiError::validation("upload has no executable"));
    }
    if info.executables.is_empty() {
        return Err(ApiError::validation(
            "archive contains no recognized executable (ELF, Mach-O or PE); add a compiled executable or use the 'command override' setting",
        ));
    }
    if let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let req = req.trim_start_matches("./").replace('\\', "/");
        if let Some(e) = info.executables.iter().find(|e| e.path == req) {
            return Ok(e.path.clone());
        }
        return Err(ApiError::validation(format!(
            "entrypoint '{req}' is not a recognized executable in this archive; choose one of: {}",
            info.executables.iter().map(|e| e.path.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    let compatible: Vec<&ExecutableInfo> = info.executables.iter().filter(|e| e.compatible).collect();
    if compatible.len() == 1 {
        return Ok(compatible[0].path.clone());
    }
    if compatible.len() > 1 {
        return Err(entrypoint_required(state, info, "archive contains multiple compatible executables; choose an entrypoint"));
    }
    if info.executables.len() == 1 {
        // Incompatible format/arch: allowed with a warning (logged during deploy).
        return Ok(info.executables[0].path.clone());
    }
    Err(entrypoint_required(state, info, "archive contains no executable matching this host and more than one candidate; choose an entrypoint"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_symlink() {
            #[cfg(unix)]
            {
                let target = fs::read_link(entry.path())?;
                std::os::unix::fs::symlink(target, &to)?;
            }
        } else if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn commit_upload_blocking(state: &ServerState, app: &AppRecord, info: &UploadInfo, entrypoint: &str, note: Option<String>) -> Result<ReleaseRecord, ApiError> {
    let upload_dir = state.uploads_dir().join(&info.upload_id);
    let content_dir = upload_dir.join("content");
    let version = state.db.next_release_version(&app.id)?;
    let release_id = crate::crypto::random_id("rel");
    let dest = state.releases_dir().join(&app.id).join(&release_id);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| ApiError::internal(format!("cannot create releases folder: {e}")))?;
    }
    let moved = fs::rename(&content_dir, &dest).or_else(|_| {
        copy_dir_recursive(&content_dir, &dest)?;
        fs::remove_dir_all(&content_dir)
    });
    if let Err(e) = moved {
        let _ = fs::remove_dir_all(&dest);
        return Err(ApiError::internal(format!("cannot move uploaded files into release folder: {e}")));
    }
    let exe = dest.join(entrypoint);
    if let Err(e) = crate::platform::make_executable(&exe) {
        let _ = fs::remove_dir_all(&dest);
        return Err(ApiError::internal(format!("cannot set executable bit on entrypoint: {e}")));
    }
    let mtime = fs::metadata(&exe).ok().and_then(|m| m.modified().ok()).and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    let source_type = if info.kind == "archive" { SourceType::Archive } else { SourceType::Upload };
    let release = ReleaseRecord {
        id: release_id,
        app_id: app.id.clone(),
        version,
        source_type,
        executable_rel: Some(entrypoint.to_string()),
        executable_path: None,
        sha256: info.sha256.clone(),
        size: info.size as i64,
        mtime,
        note,
        created_at: now_ms(),
    };
    if let Err(e) = state.db.insert_release(&release) {
        let _ = fs::remove_dir_all(&dest);
        return Err(e.into());
    }
    // The upload is consumed; remove its metadata folder.
    let _ = fs::remove_dir_all(&upload_dir);
    Ok(release)
}

fn create_deploy_record(state: &ServerState, app_id: &str, release_id: &str, release_version: i64, action: &str, note: Option<String>) -> Result<DeployRecord, ApiError> {
    let rec = DeployRecord {
        id: crate::crypto::random_id("dep"),
        app_id: app_id.to_string(),
        release_id: Some(release_id.to_string()),
        action: action.to_string(),
        status: "running".into(),
        note,
        error: None,
        created_at: now_ms(),
        finished_at: None,
    };
    state.db.insert_deploy(&rec)?;
    let _ = state.db.add_deploy_log(&rec.id, &format!("deploy {} queued for app '{}' (release v{})", rec.id, app_id, release_version));
    state.emit(ServerEvent::Deploy { app_id: app_id.to_string(), deploy_id: rec.id.clone(), status: "running".into() });
    Ok(rec)
}

fn deploy_to_api(state: &ServerState, rec: &DeployRecord, include_log: bool) -> Deploy {
    let release_version = rec.release_id.as_ref().and_then(|rid| state.db.get_release(rid).ok().flatten()).map(|r| r.version);
    let log = if include_log { state.db.get_deploy_logs(&rec.id).unwrap_or_default() } else { Vec::new() };
    Deploy {
        id: rec.id.clone(),
        app_id: rec.app_id.clone(),
        release_id: rec.release_id.clone(),
        release_version,
        action: rec.action.clone(),
        status: rec.status.clone(),
        note: rec.note.clone(),
        error: rec.error.clone(),
        created_at: rec.created_at,
        finished_at: rec.finished_at,
        log,
    }
}

pub fn deploy_list(state: &ServerState, app_id: &str, limit: i64) -> Result<Vec<Deploy>, ApiError> {
    let recs = state.db.list_deploys(app_id, limit.clamp(1, 500))?;
    Ok(recs.iter().map(|r| deploy_to_api(state, r, false)).collect())
}

pub fn deploy_detail(state: &ServerState, app_id: &str, deploy_id: &str) -> Result<Deploy, ApiError> {
    let rec = state.db.get_deploy(deploy_id)?.ok_or_else(|| ApiError::not_found("deploy not found"))?;
    if rec.app_id != app_id {
        return Err(ApiError::not_found("deploy not found for this app"));
    }
    Ok(deploy_to_api(state, &rec, true))
}

pub fn releases_list(state: &ServerState, app: &AppRecord) -> Result<Vec<Release>, ApiError> {
    let releases = state.db.list_releases(&app.id)?;
    Ok(releases
        .into_iter()
        .map(|r| {
            let (missing, mtime) = match r.source_type {
                SourceType::Path => {
                    let p = r.executable_path.as_ref().map(PathBuf::from);
                    match p {
                        Some(p) => {
                            let meta = fs::metadata(&p).ok();
                            let missing = !meta.as_ref().map(|m| m.is_file()).unwrap_or(false);
                            let mtime = meta.and_then(|m| m.modified().ok()).and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
                            (missing, mtime.or(r.mtime))
                        }
                        None => (true, r.mtime),
                    }
                }
                _ => {
                    let dir = state.releases_dir().join(&app.id).join(&r.id);
                    let present = r.executable_rel.as_ref().map(|e| dir.join(e).is_file()).unwrap_or(false);
                    (!present, r.mtime)
                }
            };
            Release {
                active: app.current_release_id.as_deref() == Some(r.id.as_str()),
                id: r.id,
                app_id: r.app_id,
                version: r.version,
                source_type: r.source_type,
                executable_rel: r.executable_rel,
                executable_path: r.executable_path,
                sha256: r.sha256,
                size: r.size,
                mtime,
                note: r.note,
                created_at: r.created_at,
                missing,
            }
        })
        .collect())
}

/// Create a release from an uploaded executable/archive and queue the deploy.
pub async fn deploy_from_upload(state: Arc<ServerState>, app_id: &str, req: DeployFromUpload, actor: &str) -> Result<Deploy, ApiError> {
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    if app.kind != "app" {
        return Err(ApiError::validation("game services are installed from /api/games, not via app deploys"));
    }
    let (info, _dir) = read_upload_info(&state, &req.upload_id)?;
    let entry = choose_entrypoint(&state, &info, req.entrypoint.as_deref())?;
    let info2 = info.clone();
    let app2 = app.clone();
    let note = req.note.clone();
    let state2 = state.clone();
    let entry_for_audit = entry.clone();
    let release = tokio::task::spawn_blocking(move || commit_upload_blocking(&state2, &app2, &info2, &entry, note))
        .await
        .map_err(|e| ApiError::internal(format!("commit task failed: {e}")))??;
    let rec = create_deploy_record(&state, app_id, &release.id, release.version, "deploy", req.note.clone())?;
    state.audit(actor, "deploy.requested", app_id, &format!("deploy {} release v{} ({}) entrypoint {}", rec.id, release.version, release.source_type.as_str(), entry_for_audit));
    let api = deploy_to_api(&state, &rec, true);
    spawn_pipeline(state, rec.id.clone(), app_id.to_string(), release.id.clone(), "deploy", true, actor.to_string());
    Ok(api)
}

/// Create a release that points at an existing executable on the server (runs in place).
pub async fn deploy_from_path(state: Arc<ServerState>, app_id: &str, req: DeployFromPath, actor: &str) -> Result<Deploy, ApiError> {
    let app_check = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    if app_check.kind != "app" {
        return Err(ApiError::validation("game services are installed from /api/games, not via app deploys"));
    }
    let raw = req.path.trim().to_string();
    if raw.is_empty() {
        return Err(ApiError::validation("path is required"));
    }
    let path = PathBuf::from(&raw);
    let path = fs::canonicalize(&path).map_err(|e| ApiError::validation(format!("path '{raw}' is not accessible: {e}")))?;
    let meta = fs::metadata(&path).map_err(|e| ApiError::validation(format!("cannot read '{}': {e}", path.display())))?;
    if !meta.is_file() {
        return Err(ApiError::validation(format!("'{}' is not a file", path.display())));
    }
    let (sha256, size) = sha256_file(&path).map_err(|e| ApiError::internal(format!("cannot hash executable: {e}")))?;
    let mtime = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    let version = state.db.next_release_version(app_id)?;
    let release = ReleaseRecord {
        id: crate::crypto::random_id("rel"),
        app_id: app_id.to_string(),
        version,
        source_type: SourceType::Path,
        executable_rel: None,
        executable_path: Some(path.display().to_string()),
        sha256,
        size: size as i64,
        mtime,
        note: req.note.clone(),
        created_at: now_ms(),
    };
    state.db.insert_release(&release)?;
    let rec = create_deploy_record(&state, app_id, &release.id, release.version, "deploy", req.note.clone())?;
    state.audit(actor, "deploy.requested", app_id, &format!("deploy {} release v{} (path {})", rec.id, release.version, path.display()));
    let api = deploy_to_api(&state, &rec, true);
    spawn_pipeline(state, rec.id.clone(), app_id.to_string(), release.id.clone(), "deploy", true, actor.to_string());
    Ok(api)
}

/// Roll back to an existing release: starts it, switches on readiness, keeps the old process serving if it fails.
pub async fn rollback(state: Arc<ServerState>, app_id: &str, release_id: &str, actor: &str) -> Result<Deploy, ApiError> {
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
    if app.kind != "app" {
        return Err(ApiError::validation("game services are installed from /api/games, not via app deploys"));
    }
    let release = state.db.get_release(release_id)?.ok_or_else(|| ApiError::not_found("release not found"))?;
    if release.app_id != app.id {
        return Err(ApiError::not_found("release not found for this app"));
    }
    let note = Some(format!("Rollback to v{}", release.version));
    let rec = create_deploy_record(&state, app_id, &release.id, release.version, "rollback", note)?;
    state.audit(actor, "deploy.rollback_requested", app_id, &format!("deploy {} rollback to v{} ({})", rec.id, release.version, release.id));
    let api = deploy_to_api(&state, &rec, true);
    spawn_pipeline(state, rec.id.clone(), app_id.to_string(), release.id.clone(), "rollback", false, actor.to_string());
    Ok(api)
}

fn spawn_pipeline(state: Arc<ServerState>, deploy_id: String, app_id: String, release_id: String, action: &'static str, prune: bool, actor: String) {
    tokio::spawn(async move {
        run_pipeline(state, deploy_id, app_id, release_id, action, prune, actor).await;
    });
}

async fn pipeline_log(state: &ServerState, deploy_id: &str, line: impl Into<String>) {
    let line = line.into();
    tracing::info!("deploy {deploy_id}: {line}");
    let _ = state.db.add_deploy_log(deploy_id, &line);
}

async fn run_pipeline(state: Arc<ServerState>, deploy_id: String, app_id: String, release_id: String, action: &'static str, prune: bool, actor: String) {
    let res = run_pipeline_inner(&state, &deploy_id, &app_id, &release_id, action, prune).await;
    match res {
        Ok(summary) => {
            pipeline_log(&state, &deploy_id, format!("deploy succeeded: {summary}")).await;
            let _ = state.db.finish_deploy(&deploy_id, "succeeded", None);
            state.audit(&actor, "deploy.succeeded", &app_id, &format!("deploy {deploy_id}: {summary}"));
            state.emit(ServerEvent::Deploy { app_id, deploy_id, status: "succeeded".into() });
        }
        Err(e) => {
            pipeline_log(&state, &deploy_id, format!("deploy failed: {e}")).await;
            pipeline_log(&state, &deploy_id, "the previous release (if any) is unchanged and keeps serving").await;
            let _ = state.db.finish_deploy(&deploy_id, "failed", Some(&e));
            state.audit(&actor, "deploy.failed", &app_id, &format!("deploy {deploy_id}: {e}"));
            state.emit(ServerEvent::Deploy { app_id, deploy_id, status: "failed".into() });
        }
    }
}

async fn prune_releases(state: &ServerState, app_id: &str, active_release_id: &str, deploy_id: &str) {
    let Ok(releases) = state.db.list_releases(app_id) else { return };
    let keep = state.config.keep_releases as usize;
    if releases.len() <= keep {
        return;
    }
    // releases are newest-first; keep the newest `keep`, never the active one.
    let mut kept = 0usize;
    for r in releases {
        let is_active = r.id == active_release_id;
        if is_active {
            kept += 1;
            continue;
        }
        if kept < keep {
            kept += 1;
            continue;
        }
        if r.source_type != SourceType::Path {
            let dir = state.releases_dir().join(app_id).join(&r.id);
            let _ = fs::remove_dir_all(&dir);
        }
        if let Err(e) = state.db.delete_release(&r.id) {
            tracing::warn!("could not prune release v{}: {e}", r.version);
        } else {
            pipeline_log(state, deploy_id, format!("pruned old release v{} (keeping last {keep})", r.version)).await;
        }
    }
}

async fn run_pipeline_inner(state: &Arc<ServerState>, deploy_id: &str, app_id: &str, release_id: &str, action: &str, prune: bool) -> Result<String, String> {
    let mgr = state.manager.clone();
    let rt = mgr.get_runtime(app_id).ok_or_else(|| "app runtime not found".to_string())?;
    let _op = rt.op_lock.lock().await;
    if mgr.shutting_down.load(Ordering::SeqCst) {
        return Err("Kriel is shutting down".into());
    }
    let app = state.db.get_app(app_id).map_err(|e| e.to_string())?.ok_or_else(|| "app was deleted".to_string())?;
    let release = state.db.get_release(release_id).map_err(|e| e.to_string())?.ok_or_else(|| "release not found".to_string())?;
    let verb = if action == "rollback" { "Rolling back to" } else { "Deploying" };
    pipeline_log(state, deploy_id, format!("{verb} release v{} ({})", release.version, release.source_type.as_str())).await;

    // 1. Verify executable format + architecture.
    let exe_path: PathBuf = match release.source_type {
        SourceType::Path => PathBuf::from(release.executable_path.clone().ok_or_else(|| "path release has no executable path".to_string())?),
        _ => state
            .releases_dir()
            .join(app_id)
            .join(&release.id)
            .join(release.executable_rel.clone().ok_or_else(|| "release has no entrypoint".to_string())?),
    };
    let meta = fs::metadata(&exe_path).map_err(|e| format!("executable {} is not accessible: {e}", exe_path.display()))?;
    if !meta.is_file() {
        return Err(format!("executable {} is not a file", exe_path.display()));
    }
    let file_mtime = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    pipeline_log(
        state,
        deploy_id,
        format!(
            "entrypoint: {} ({} bytes, file modified {})",
            exe_path.display(),
            meta.len(),
            file_mtime.map(format_ts).unwrap_or_else(|| "unknown".into())
        ),
    )
    .await;
    if release.source_type == SourceType::Path {
        let (sha_now, _) = sha256_file(&exe_path).map_err(|e| format!("cannot hash executable: {e}"))?;
        if sha_now != release.sha256 {
            pipeline_log(
                state,
                deploy_id,
                format!(
                    "WARNING: file on disk changed since this path release was recorded (recorded sha256 {}, now {}); running the current file in place",
                    &release.sha256[..12.min(release.sha256.len())],
                    &sha_now[..12.min(sha_now.len())]
                ),
            )
            .await;
        } else {
            pipeline_log(state, deploy_id, format!("sha256 {} matches recorded path release", &sha_now[..12.min(sha_now.len())])).await;
        }
    } else {
        pipeline_log(state, deploy_id, format!("archive sha256 {}", release.sha256)).await;
    }
    let chk = exec_check::inspect_file(&exe_path).map_err(|e| format!("cannot inspect executable: {e}"))?;
    pipeline_log(
        state,
        deploy_id,
        format!(
            "executable check: format={} arch={} compatible={}",
            chk.format,
            chk.arch.as_deref().unwrap_or("unknown"),
            chk.compatible
        ),
    )
    .await;
    if let Some(w) = &chk.warning {
        pipeline_log(state, deploy_id, format!("WARNING: {w}")).await;
    }

    // 2. Start candidate while old process (if any) keeps serving.
    let prev_state = rt.state_name();
    let prev_ready = rt.is_ready();
    let mut candidate_port = if prev_ready {
        let p = mgr.pick_temp_port(state, &[app.internal_port]).ok_or_else(|| "no free internal port available for the zero-downtime candidate".to_string())?;
        pipeline_log(state, deploy_id, format!("previous process keeps serving while candidate starts on temporary internal port {p}")).await;
        p
    } else {
        pipeline_log(state, deploy_id, format!("app is {}; starting candidate on internal port {}", prev_state.as_str(), app.internal_port)).await;
        app.internal_port
    };
    let last_log_seq = || rt.logs.tail(None, None, 1, None).last().map(|l| l.seq).unwrap_or(0);
    let shows_bind_conflict = |since_seq: u64| -> bool {
        rt.logs.tail(None, None, 5000, Some(since_seq)).iter().any(|l| {
            let s = l.line.to_ascii_lowercase();
            s.contains("address already in use")
                || s.contains("address in use")
                || s.contains("eaddrinuse")
                || s.contains("os error 98")
                || s.contains("os error 10048")
        })
    };
    let first_seq = last_log_seq();
    let mut candidate = mgr
        .spawn_candidate(state, &app, &rt, &release, candidate_port, "deploy")
        .await
        .map_err(|e| format!("could not start new release: {e}"))?;
    pipeline_log(state, deploy_id, format!("candidate process started (pid {})", candidate.pid)).await;
    let mut stopped_old_for_retry = false;
    let ready_at = match mgr.wait_candidate_ready(&rt, &app, &candidate, candidate_port).await {
        Ok(t) => t,
        Err(e) => {
            mgr.stop_ctl(&rt, candidate.clone(), app.grace_secs.min(5)).await;
            // Give the log pump a moment to drain stderr before inspecting the failure reason.
            tokio::time::sleep(Duration::from_millis(60)).await;
            if !prev_ready || !shows_bind_conflict(first_seq) {
                pipeline_log(state, deploy_id, format!("candidate failed readiness: {e}")).await;
                pipeline_log(state, deploy_id, "stopping failed candidate").await;
                if prev_ready {
                    pipeline_log(state, deploy_id, "previous release stays active; proxy target was not switched").await;
                }
                return Err(e);
            }
            // The app ignored the temporary port (e.g. hardcoded its internal port). Free the port
            // by stopping the old process, then retry the new release on the normal internal port.
            // Keep these intermediate log lines free of "failed/error" wording so a successful
            // automatic recovery is not displayed as an error.
            pipeline_log(state, deploy_id, format!("temporary candidate exited during startup ({e}); retrying automatically")).await;
            pipeline_log(state, deploy_id, "stopping temporary candidate").await;
            pipeline_log(
                state,
                deploy_id,
                format!(
                    "candidate could not bind its fixed port while the previous process was running; stopping previous process and retrying on internal port {}",
                    app.internal_port
                ),
            )
            .await;
            if let Some(old) = mgr.take_current_process(&rt) {
                pipeline_log(state, deploy_id, format!("stopping previous process (pid {}) with {}s grace", old.pid, app.grace_secs)).await;
                mgr.stop_ctl(&rt, old.clone(), app.grace_secs).await;
                pipeline_log(state, deploy_id, format!("previous process (pid {}) stopped", old.pid)).await;
            }
            stopped_old_for_retry = true;
            rt.target_port.store(app.internal_port, Ordering::Relaxed);
            candidate_port = app.internal_port;
            let retry = match mgr.spawn_candidate(state, &app, &rt, &release, candidate_port, "deploy").await {
                Ok(c) => c,
                Err(e2) => {
                    let msg = format!("could not start new release after stopping the previous process: {e2}");
                    pipeline_log(state, deploy_id, format!("replacement candidate failed to start: {e2}")).await;
                    state.manager.deploy_fallback_failed(state, &rt, &app, &msg);
                    return Err(format!("{e2} (first attempt while previous process was running: {e})"));
                }
            };
            pipeline_log(state, deploy_id, format!("replacement candidate started on internal port {candidate_port} (pid {})", retry.pid)).await;
            match mgr.wait_candidate_ready(&rt, &app, &retry, candidate_port).await {
                Ok(t) => {
                    candidate = retry;
                    t
                }
                Err(e2) => {
                    pipeline_log(state, deploy_id, format!("replacement candidate failed readiness: {e2}")).await;
                    pipeline_log(state, deploy_id, "stopping failed candidate").await;
                    mgr.stop_ctl(&rt, retry.clone(), app.grace_secs.min(5)).await;
                    let msg = format!("release failed to start after stopping the previous process: {e2}");
                    pipeline_log(state, deploy_id, "previous process was already stopped; reapplying restart policy to restore it").await;
                    state.manager.deploy_fallback_failed(state, &rt, &app, &msg);
                    return Err(format!("{e2} (first attempt while previous process was running: {e})"));
                }
            }
        }
    };
    let cold = (ready_at - candidate.started_at).max(0);
    pipeline_log(state, deploy_id, format!("candidate passed readiness ({cold} ms)")).await;

    // From here on the candidate is either promoted or explicitly stopped; no `?` before that.
    if let Err(e) = state.db.set_current_release(app_id, Some(&release.id)) {
        mgr.stop_ctl(&rt, candidate.clone(), app.grace_secs.min(5)).await;
        if stopped_old_for_retry {
            let msg = format!("cannot record active release after stopping the previous process: {e}");
            state.manager.deploy_fallback_failed(state, &rt, &app, &msg);
        }
        return Err(format!("cannot record active release: {e}"));
    }
    let final_health_state = if app.health_type == HealthType::None { AppState::Running } else { AppState::Healthy };

    if prev_ready && !stopped_old_for_retry {
        // Zero-downtime-ish swap: switch proxy target, promote the new process, then stop the old one.
        rt.target_port.store(candidate_port, Ordering::Relaxed);
        let old = mgr.take_current_process(&rt);
        mgr.promote_candidate(
            &rt,
            &app,
            candidate.clone(),
            ready_at,
            &release,
            final_health_state,
            &format!("deployed release v{}; proxy switched from previous release", release.version),
            true,
        )
        .await;
        pipeline_log(state, deploy_id, format!("proxy target switched to 127.0.0.1:{candidate_port} (release v{})", release.version)).await;
        if let Some(old) = old {
            pipeline_log(state, deploy_id, format!("stopping previous process (pid {}) with {}s grace", old.pid, app.grace_secs)).await;
            mgr.stop_ctl(&rt, old.clone(), app.grace_secs).await;
            pipeline_log(state, deploy_id, format!("previous process (pid {}) stopped", old.pid)).await;
        }
        // If the old process had failed and the candidate port is temporary, restarting later will use
        // the canonical internal_port; target_port stays on the working candidate port meanwhile.
    } else if stopped_old_for_retry {
        // The old process was already stopped to free the fixed internal port; promote the replacement.
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        mgr.promote_candidate(
            &rt,
            &app,
            candidate.clone(),
            ready_at,
            &release,
            final_health_state,
            &format!("deployed release v{}; replaced previous process after stopping it to free the internal port", release.version),
            true,
        )
        .await;
        pipeline_log(
            state,
            deploy_id,
            format!("release v{} is now serving on public port {} (previous process replaced)", release.version, app.public_port),
        )
        .await;
    } else if app.desired_state == DesiredState::Stopped {
        // Validate the release, then leave the app stopped with the new active release.
        mgr.stop_ctl(&rt, candidate.clone(), app.grace_secs.min(5)).await;
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        mgr.set_release_status(&rt, &release, AppState::Stopped, &format!("deployed v{}; app is stopped", release.version), app.internal_port);
        pipeline_log(state, deploy_id, "candidate validated and stopped (app desired state is stopped)").await;
    } else if prev_state == AppState::Asleep {
        // Idle-sleep app: validate the release, then put it back to sleep until the next request.
        mgr.stop_ctl(&rt, candidate.clone(), app.grace_secs.min(5)).await;
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        mgr.set_release_status(&rt, &release, AppState::Asleep, &format!("deployed v{}; sleeping until next request", release.version), app.internal_port);
        pipeline_log(state, deploy_id, "candidate validated and put back to sleep (idle sleep)").await;
    } else {
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        mgr.promote_candidate(
            &rt,
            &app,
            candidate.clone(),
            ready_at,
            &release,
            final_health_state,
            &format!("deployed release v{}; app is running", release.version),
            true,
        )
        .await;
        pipeline_log(state, deploy_id, format!("release v{} is now serving on public port {}", release.version, app.public_port)).await;
    }

    if prune {
        prune_releases(state, app_id, &release.id, deploy_id).await;
    }
    if action == "rollback" {
        Ok(format!("now running v{} (rolled back)", release.version))
    } else {
        Ok(format!("release v{} is active", release.version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_executable_names() {
        assert_eq!(sanitize_executable_name("my app (1).bin"), "myapp1.bin");
        assert_eq!(sanitize_executable_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_executable_name("...."), "app");
        assert_eq!(sanitize_executable_name(""), "app");
        assert!(!sanitize_executable_name("a/b\\c").contains('/'));
    }
}
