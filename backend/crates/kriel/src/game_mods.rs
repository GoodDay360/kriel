//! Modrinth integration for Minecraft Fabric servers: search, install, list and update mods.
//! Easy Horizon Server uses Horizon wasm mods, not Modrinth Fabric jars.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use sha2::{Digest, Sha512};

use crate::error::ApiError;
use crate::game;
use crate::models::*;
use crate::state::AppState as ServerState;
use crate::urlfetch;

const MAX_MOD_FILE: u64 = 512 * 1024 * 1024;
const MAX_JSON: u64 = 8 * 1024 * 1024;

fn enc(s: &str) -> String {
    game::encode_component(s)
}

/// Percent-encode a full query string value including reserved characters like [ ] " : ,
fn enc_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

async fn get_json(url: &str) -> Result<Value, ApiError> {
    urlfetch::fetch_json_public_https(url, MAX_JSON).await
}

async fn verify_sha512(path: &Path, expected: &str) -> Result<bool, ApiError> {
    use std::io::Read;
    let path = path.to_path_buf();
    let expected = expected.to_string();
    tokio::task::spawn_blocking(move || -> Result<bool, String> {
        let mut f = std::fs::File::open(&path).map_err(|e| format!("cannot open mod file: {e}"))?;
        let mut hasher = Sha512::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("cannot read mod file: {e}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex::encode(hasher.finalize()).eq_ignore_ascii_case(&expected))
    })
    .await
    .map_err(|e| ApiError::internal(format!("checksum task failed: {e}")))?
    .map_err(ApiError::internal)
}

fn mod_dirs(game: &GameRecord) -> (PathBuf, PathBuf) {
    let root = PathBuf::from(&game.server_dir);
    let mods = root.join("mods");
    (root, mods)
}

pub fn mods_dir_for(state: &ServerState, app_id: &str) -> Result<PathBuf, ApiError> {
    let (game, _app) = load_game(state, app_id)?;
    let (_root, mods) = mod_dirs(&game);
    Ok(mods)
}

pub fn validate_local_mod_name(filename: &str) -> Result<String, ApiError> {
    let base = filename.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." || base.len() > 200 {
        return Err(ApiError::validation("a valid .jar filename is required"));
    }
    if !base.to_ascii_lowercase().ends_with(".jar") {
        return Err(ApiError::validation("only .jar mod files can be uploaded"));
    }
    if base.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) {
        return Err(ApiError::validation("mod filename contains unsupported characters"));
    }
    Ok(base.to_string())
}

pub fn register_local_mod(state: Arc<ServerState>, app_id: &str, filename: &str) -> Result<GameModInfo, ApiError> {
    let (game, _app) = load_game(&state, app_id)?;
    let (_root, mods_dir) = mod_dirs(&game);
    let name = validate_local_mod_name(filename)?;
    if !mods_dir.join(&name).is_file() {
        return Err(ApiError::validation("uploaded mod file was not found in mods/"));
    }
    let project_id = format!("local:{}", name);
    let existing = state.db.get_game_mod(app_id, &project_id)?;
    let now = now_ms();
    let rec = GameModRecord {
        app_id: app_id.to_string(),
        project_id,
        slug: "local".into(),
        title: name.clone(),
        version_id: "local".into(),
        version_number: "local".into(),
        filename: name,
        icon_url: None,
        auto_update: false,
        installed_at: existing.as_ref().map(|e| e.installed_at).unwrap_or(now),
        updated_at: now,
    };
    state.db.upsert_game_mod(&rec)?;
    Ok(info_from_record(&rec, None))
}

fn load_game(state: &ServerState, app_id: &str) -> Result<(GameRecord, AppRecord), ApiError> {
    let (game, app) = game::load_pair(state, app_id)?;
    if game.install_state != "ready" {
        return Err(ApiError::validation("wait for the Minecraft server installation to finish before managing mods"));
    }
    if game.loader != game::LOADER_FABRIC {
        return Err(ApiError::validation("Modrinth mods are only supported on Fabric servers"));
    }
    Ok((game, app))
}

pub async fn search(state: &ServerState, app_id: &str, query: &str, limit: usize, include_all: bool) -> Result<ModSearchResponse, ApiError> {
    let (game, _app) = load_game(state, app_id)?;
    let q = query.trim();
    let limit = limit.clamp(1, 40);
    let server_filter = if include_all {
        String::new()
    } else {
        ",[\"server_side:required\",\"server_side:optional\"]".to_string()
    };
    let facets = format!(
        "[[\"project_type:mod\"],[\"versions:{}\"],[\"categories:fabric\"]{}]",
        game.mc_version.replace('"', ""),
        server_filter
    );
    let url = format!(
        "https://api.modrinth.com/v2/search?query={}&limit={}&index=relevance&facets={}",
        enc_query(q),
        limit,
        enc_query(&facets)
    );
    let data = get_json(&url).await.map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "modrinth_error", format!("Modrinth search failed: {}", e.message)))?;
    let mut results = Vec::new();
    if let Some(hits) = data.get("hits").and_then(|v| v.as_array()) {
        for hit in hits {
            let Some(project_id) = hit.get("project_id").and_then(|v| v.as_str()) else { continue };
            results.push(ModrinthSearchResult {
                project_id: project_id.to_string(),
                slug: hit.get("slug").and_then(|v| v.as_str()).unwrap_or(project_id).to_string(),
                title: hit.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled").to_string(),
                description: hit.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                icon_url: hit.get("icon_url").and_then(|v| v.as_str()).map(|s| s.to_string()),
                downloads: hit.get("downloads").and_then(|v| v.as_u64()).unwrap_or(0),
                author: hit.get("author").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    Ok(ModSearchResponse { query: q.to_string(), results })
}

struct ModVersionFile {
    version_id: String,
    version_number: String,
    filename: String,
    url: String,
    sha512: Option<String>,
}

fn pick_file(version: &Value) -> Option<(String, String, Option<String>)> {
    let files = version.get("files")?.as_array()?;
    let file = files.iter().find(|f| f.get("primary").and_then(|v| v.as_bool()).unwrap_or(false)).or_else(|| files.first())?;
    let url = file.get("url")?.as_str()?.to_string();
    let filename = file.get("filename")?.as_str()?.to_string();
    let sha512 = file.get("hashes").and_then(|h| h.get("sha512")).and_then(|v| v.as_str()).map(|s| s.to_string());
    Some((url, filename, sha512))
}

async fn latest_version_for(game: &GameRecord, project_id: &str) -> Result<Option<ModVersionFile>, ApiError> {
    let loaders = enc_query("[\"fabric\"]");
    let versions = enc_query(&format!("[\"{}\"]", game.mc_version.replace('"', "")));
    let url = format!(
        "https://api.modrinth.com/v2/project/{}/version?loaders={}&game_versions={}",
        enc(project_id),
        loaders,
        versions
    );
    let data = get_json(&url).await.map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "modrinth_error", format!("Modrinth version lookup failed: {}", e.message)))?;
    let Some(arr) = data.as_array() else { return Ok(None) };
    if arr.is_empty() {
        return Ok(None);
    }
    // Prefer a release version; Modrinth sorts by date published descending.
    let chosen = arr
        .iter()
        .find(|v| v.get("version_type").and_then(|t| t.as_str()) == Some("release"))
        .or_else(|| arr.first());
    let Some(v) = chosen else { return Ok(None) };
    let Some((url, filename, sha512)) = pick_file(v) else { return Ok(None) };
    Ok(Some(ModVersionFile {
        version_id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        version_number: v.get("version_number").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        filename,
        url,
        sha512,
    }))
}

async fn project_info(project_id: &str) -> Result<(String, String, Option<String>), ApiError> {
    let url = format!("https://api.modrinth.com/v2/project/{}", enc(project_id));
    let data = get_json(&url).await.map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "modrinth_error", format!("Modrinth project lookup failed: {}", e.message)))?;
    let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Mod").to_string();
    let slug = data.get("slug").and_then(|v| v.as_str()).unwrap_or(project_id).to_string();
    let icon = data.get("icon_url").and_then(|v| v.as_str()).map(|s| s.to_string());
    Ok((title, slug, icon))
}

fn safe_mod_filename(filename: &str) -> Result<String, ApiError> {
    let base = filename.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." || base.len() > 220 {
        return Err(ApiError::validation("Modrinth returned an invalid mod filename"));
    }
    if base.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) {
        return Err(ApiError::validation("Modrinth returned an unsupported mod filename"));
    }
    Ok(base.to_string())
}

async fn download_mod_file(mods_dir: &Path, file: &ModVersionFile) -> Result<String, ApiError> {
    fs::create_dir_all(mods_dir).map_err(|e| ApiError::internal(format!("cannot create mods folder: {e}")))?;
    let filename = safe_mod_filename(&file.filename)?;
    let dest = mods_dir.join(&filename);
    let tmp = mods_dir.join(format!(".{}.download", crate::crypto::random_id("mod")));
    urlfetch::fetch_url_to_file_public_https(&file.url, &tmp, MAX_MOD_FILE).await.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "modrinth_error", format!("mod download failed: {}", e.message))
    })?;
    if let Some(expected) = &file.sha512 {
        if !verify_sha512(&tmp, expected).await? {
            let _ = fs::remove_file(&tmp);
            return Err(ApiError::internal(format!("mod file checksum mismatch for {filename}")));
        }
    }
    #[cfg(windows)]
    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(ApiError::internal(format!("cannot store mod file: {e}")));
    }
    Ok(filename)
}

fn info_from_record(m: &GameModRecord, update_available: Option<String>) -> GameModInfo {
    GameModInfo {
        project_id: m.project_id.clone(),
        slug: m.slug.clone(),
        title: m.title.clone(),
        version_id: m.version_id.clone(),
        version_number: m.version_number.clone(),
        filename: m.filename.clone(),
        icon_url: m.icon_url.clone(),
        auto_update: m.auto_update,
        installed_at: m.installed_at,
        updated_at: m.updated_at,
        update_available,
    }
}

pub async fn list(state: &ServerState, app_id: &str, check_updates: bool) -> Result<Vec<GameModInfo>, ApiError> {
    let (game, _app) = game::load_pair(state, app_id)?;
    let mods = state.db.list_game_mods(app_id)?;
    if !check_updates {
        return Ok(mods.iter().map(|m| info_from_record(m, None)).collect());
    }
    let mut out = Vec::new();
    for m in mods {
        let upd = if m.project_id.starts_with("local:") {
            None
        } else {
            match latest_version_for(&game, &m.project_id).await {
                Ok(Some(latest)) if latest.version_id != m.version_id => Some(latest.version_number),
                _ => None,
            }
        };
        out.push(info_from_record(&m, upd));
    }
    Ok(out)
}

pub async fn install(state: &Arc<ServerState>, app_id: &str, project_id: &str) -> Result<GameModInfo, ApiError> {
    let (game, _app) = load_game(state, app_id)?;
    let project_id = project_id.trim();
    if project_id.is_empty() || project_id.len() > 80 || !project_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(ApiError::validation("invalid Modrinth project id"));
    }
    let Some(version) = latest_version_for(&game, project_id).await? else {
        return Err(ApiError::validation(format!("this mod has no Fabric version for Minecraft {}", game.mc_version)));
    };
    let (title, slug, icon_url) = project_info(project_id).await.unwrap_or_else(|_| ("Mod".into(), project_id.to_string(), None));
    let (root, mods_dir) = mod_dirs(&game);
    let filename = download_mod_file(&mods_dir, &version).await?;
    let existing = state.db.get_game_mod(app_id, project_id)?;
    if let Some(old) = &existing {
        if old.filename != filename {
            let old_path = mods_dir.join(&old.filename);
            if old_path.starts_with(&mods_dir) {
                let _ = fs::remove_file(old_path);
            }
        }
    }
    let _ = &root;
    let now = now_ms();
    let rec = GameModRecord {
        app_id: app_id.to_string(),
        project_id: project_id.to_string(),
        slug,
        title,
        version_id: version.version_id,
        version_number: version.version_number,
        filename,
        icon_url: existing.as_ref().and_then(|e| e.icon_url.clone()).or(icon_url),
        auto_update: existing.as_ref().map(|e| e.auto_update).unwrap_or(true),
        installed_at: existing.as_ref().map(|e| e.installed_at).unwrap_or(now),
        updated_at: now,
    };
    state.db.upsert_game_mod(&rec)?;
    Ok(info_from_record(&rec, None))
}

pub async fn update_mods(
    state: &Arc<ServerState>,
    app_id: &str,
    project_ids: Option<Vec<String>>,
    respect_auto_flag: bool,
) -> Result<ModsUpdateResponse, ApiError> {
    let (game, _app) = load_game(state, app_id)?;
    let (_root, mods_dir) = mod_dirs(&game);
    let installed = state.db.list_game_mods(app_id)?;
    let selected: Vec<GameModRecord> = match &project_ids {
        Some(ids) => installed.into_iter().filter(|m| !m.project_id.starts_with("local:") && ids.iter().any(|id| id == &m.project_id)).collect(),
        None => installed.into_iter().filter(|m| !m.project_id.starts_with("local:") && (!respect_auto_flag || m.auto_update)).collect(),
    };
    let mut updated = Vec::new();
    let mut failed = Vec::new();
    for m in selected {
        let latest = match latest_version_for(&game, &m.project_id).await {
            Ok(Some(v)) => v,
            Ok(None) => {
                failed.push(ModActionError { project_id: m.project_id.clone(), message: "no compatible Fabric version found".into() });
                continue;
            }
            Err(e) => {
                failed.push(ModActionError { project_id: m.project_id.clone(), message: e.message });
                continue;
            }
        };
        let target_path = mods_dir.join(safe_mod_filename(&latest.filename)?);
        if latest.version_id == m.version_id && target_path.is_file() {
            continue;
        }
        let old_filename = m.filename.clone();
        match download_mod_file(&mods_dir, &latest).await {
            Ok(filename) => {
                if old_filename != filename {
                    let old_path = mods_dir.join(&old_filename);
                    if old_path.starts_with(&mods_dir) {
                        let _ = fs::remove_file(old_path);
                    }
                }
                let mut rec = m.clone();
                rec.version_id = latest.version_id;
                rec.version_number = latest.version_number;
                rec.filename = filename;
                rec.updated_at = now_ms();
                match state.db.upsert_game_mod(&rec) {
                    Ok(()) => updated.push(m.project_id.clone()),
                    Err(e) => failed.push(ModActionError { project_id: m.project_id.clone(), message: format!("database error: {e}") }),
                }
            }
            Err(e) => failed.push(ModActionError { project_id: m.project_id.clone(), message: e.message }),
        }
    }
    let mods = state.db.list_game_mods(app_id)?.iter().map(|m| info_from_record(m, None)).collect();
    if !updated.is_empty() {
        let _ = state.db.game_append_log(app_id, &format!("Updated {} mod(s) from Modrinth: {}", updated.len(), updated.join(", ")));
        state.audit("system", "game.mods_updated", app_id, &format!("updated={:?} failed={}", updated, failed.len()));
    }
    Ok(ModsUpdateResponse { updated, failed, mods })
}

pub fn delete_mod(state: &Arc<ServerState>, app_id: &str, project_id: &str) -> Result<(), ApiError> {
    let (game, _app) = game::load_pair(state, app_id)?;
    let Some(rec) = state.db.get_game_mod(app_id, project_id)? else {
        return Err(ApiError::not_found("mod is not installed"));
    };
    let (_root, mods_dir) = mod_dirs(&game);
    let path = mods_dir.join(&rec.filename);
    if path.starts_with(&mods_dir) && path.is_file() {
        let _ = fs::remove_file(path);
    }
    state.db.delete_game_mod(app_id, project_id)?;
    Ok(())
}

pub async fn set_auto_update(state: &Arc<ServerState>, app_id: &str, project_id: &str, auto_update: bool) -> Result<GameModInfo, ApiError> {
    let mut rec = state.db.get_game_mod(app_id, project_id)?.ok_or_else(|| ApiError::not_found("mod is not installed"))?;
    if rec.project_id.starts_with("local:") {
        return Err(ApiError::validation("custom uploaded mods are not updated from Modrinth"));
    }
    rec.auto_update = auto_update;
    rec.updated_at = now_ms();
    state.db.upsert_game_mod(&rec)?;
    Ok(info_from_record(&rec, None))
}
