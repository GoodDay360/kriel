//! World backups for game servers: tar.gz archives of the Minecraft world folder with
//! scheduled rotation (1-3 kept, every 6-12 hours) into an allowed backup root.
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use flate2::write::GzEncoder;
use flate2::Compression;

use crate::error::ApiError;
use crate::game;
use crate::models::*;
use crate::state::AppState as ServerState;

static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn running_set() -> &'static Mutex<HashSet<String>> {
    RUNNING.get_or_init(|| Mutex::new(HashSet::new()))
}

struct RunGuard {
    app_id: String,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = running_set().lock() {
            set.remove(&self.app_id);
        }
    }
}

fn acquire(app_id: &str) -> Option<RunGuard> {
    let mut set = running_set().lock().unwrap_or_else(|e| e.into_inner());
    if !set.insert(app_id.to_string()) {
        return None;
    }
    Some(RunGuard { app_id: app_id.to_string() })
}

fn format_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn sanitize_part(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches(['.', '_']).to_string();
    if trimmed.is_empty() { "world".into() } else { trimmed }
}

fn list_files(dir: &Path) -> Vec<GameBackupFile> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else { return out };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if !name.ends_with(".tar.gz") || name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::metadata(ent.path()) else { continue };
        if !meta.is_file() {
            continue;
        }
        let created_at = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        out.push(GameBackupFile { filename: name, size: meta.len(), created_at });
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.filename.cmp(&b.filename)));
    out
}

fn safe_world_name(name: &str) -> Result<String, ApiError> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\\') || n.chars().any(|c| c.is_control()) {
        return Err(ApiError::validation(format!("server.properties has an invalid level-name '{name}'")));
    }
    Ok(n.to_string())
}

fn create_archive(world_path: &Path, world_name: &str, dest_dir: &Path, server_name: &str) -> Result<String, String> {
    let stamp = format_utc(now_ms());
    let prefix = format!("{}-{}", sanitize_part(server_name), sanitize_part(world_name));
    let mut filename = format!("{prefix}-{stamp}.tar.gz");
    let mut n = 2;
    while dest_dir.join(&filename).exists() {
        filename = format!("{prefix}-{stamp}-{n}.tar.gz");
        n += 1;
    }
    let final_path = dest_dir.join(&filename);
    let tmp_path = dest_dir.join(format!(".{filename}.part"));
    let result: Result<(), String> = (|| {
        let file = File::create(&tmp_path).map_err(|e| format!("cannot create backup file: {e}"))?;
        let enc = GzEncoder::new(file, Compression::default());
        let mut tar = tar::Builder::new(enc);
        tar.follow_symlinks(false);
        tar.append_dir_all(world_name, world_path).map_err(|e| format!("cannot archive world folder: {e}"))?;
        let mut enc = tar.into_inner().map_err(|e| format!("cannot finish archive: {e}"))?;
        enc.flush().map_err(|e| format!("cannot flush archive: {e}"))?;
        enc.finish().map_err(|e| format!("cannot finish gzip stream: {e}"))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("cannot store backup file: {e}"));
    }
    Ok(filename)
}

fn apply_retention(dir: &Path, keep: u32) {
    let keep = keep.clamp(1, 3) as usize;
    let mut files = list_files(dir);
    // Oldest first.
    files.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.filename.cmp(&b.filename)));
    while files.len() > keep {
        let old = files.remove(0);
        let _ = fs::remove_file(dir.join(&old.filename));
    }
}

async fn run_inner(
    state: &Arc<ServerState>,
    app_id: &str,
    game: &GameRecord,
    app: &AppRecord,
) -> Result<GameBackupsResponse, ApiError> {
    let dir = game::backup_dir_for(state, &app.name, game.backup_root.as_deref())?;
    let server_dir = fs::canonicalize(&game.server_dir)
        .map_err(|e| ApiError::validation(format!("server folder is not accessible: {e}")))?;
    let world_root = game::game_world_root(game, &server_dir);
    let world_name = safe_world_name(&game::game_world_name(game, &server_dir))?;
    let world_path = world_root.join(&world_name);
    let world_canon = fs::canonicalize(&world_path)
        .map_err(|_| ApiError::validation(format!("world folder '{world_name}' was not found in the server folder")))?;
    if !world_canon.starts_with(&server_dir) || !world_canon.starts_with(&world_root) {
        return Err(ApiError::forbidden("world folder resolves outside the server folder"));
    }
    if !world_canon.is_dir() {
        return Err(ApiError::validation(format!("'{world_name}' is not a folder")));
    }

    let status = state.manager.runtime_status(app_id);
    let running = status.state.is_active();
    if running {
        let _ = state.manager.send_console_line(app_id, "save-off").await;
        let _ = state.manager.send_console_line(app_id, "save-all flush").await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let dest_dir = dir.clone();
    let server_name = app.name.clone();
    let archive_res = tokio::task::spawn_blocking(move || {
        let filename = create_archive(&world_canon, &world_name, &dest_dir, &server_name)?;
        let size = fs::metadata(dest_dir.join(&filename)).map(|m| m.len()).unwrap_or(0);
        Ok::<(String, u64), String>((filename, size))
    })
    .await;
    if running {
        let _ = state.manager.send_console_line(app_id, "save-on").await;
    }
    match archive_res {
        Ok(Ok((_filename, _size))) => {}
        Ok(Err(e)) => return Err(ApiError::internal(e)),
        Err(e) => return Err(ApiError::internal(format!("backup task failed: {e}"))),
    }
    apply_retention(&dir, game.backup_count);
    let files = list_files(&dir);
    Ok(GameBackupsResponse {
        dir: dir.display().to_string(),
        files,
        last_backup_at: Some(now_ms()),
        last_backup_error: None,
    })
}

pub async fn run(state: Arc<ServerState>, app_id: &str, actor: &str, scheduled: bool) -> Result<GameBackupsResponse, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    if game.install_state != "ready" {
        return Err(ApiError::validation("wait for the server installation to finish before backing up"));
    }
    let Some(_guard) = acquire(app_id) else {
        return Err(ApiError::conflict("a backup is already running for this server"));
    };
    match run_inner(&state, app_id, &game, &app).await {
        Ok(resp) => {
            state.db.game_set_backup_result(app_id, Some(now_ms()), None)?;
            state.audit(actor, "game.backup_created", &app.name, &format!("id={app_id} dir={} files={}", resp.dir, resp.files.len()));
            Ok(resp)
        }
        Err(e) => {
            let now = now_ms();
            let _ = state.db.game_set_backup_result(app_id, if scheduled { Some(now) } else { None }, Some(&e.message));
            Err(e)
        }
    }
}

pub fn list(state: &ServerState, app_id: &str) -> Result<GameBackupsResponse, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let dir = game::backup_dir_for(state, &app.name, game.backup_root.as_deref())?;
    Ok(GameBackupsResponse {
        dir: dir.display().to_string(),
        files: list_files(&dir),
        last_backup_at: game.last_backup_at,
        last_backup_error: game.last_backup_error.clone(),
    })
}

pub fn backup_file_path(state: &ServerState, app_id: &str, filename: &str) -> Result<std::path::PathBuf, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let name = filename.trim();
    if name.is_empty() || name.len() > 255 || name.contains('/') || name.contains('\\') || name.contains("..") || !name.ends_with(".tar.gz") {
        return Err(ApiError::validation("invalid backup filename"));
    }
    let dir = game::backup_dir_for(state, &app.name, game.backup_root.as_deref())?;
    let path = dir.join(name);
    let canon = fs::canonicalize(&path).map_err(|_| ApiError::not_found("backup file not found"))?;
    if canon.parent() != Some(dir.as_path()) {
        return Err(ApiError::forbidden("backup path resolves outside the backup folder"));
    }
    if !canon.is_file() {
        return Err(ApiError::not_found("backup file not found"));
    }
    Ok(canon)
}

pub fn delete_backup(state: &Arc<ServerState>, app_id: &str, filename: &str) -> Result<(), ApiError> {
    let canon = backup_file_path(state, app_id, filename)?;
    fs::remove_file(&canon).map_err(|e| ApiError::internal(format!("cannot delete backup: {e}")))?;
    Ok(())
}

pub async fn backup_loop(state: Arc<ServerState>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(60));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await; // skip immediate tick at startup
    loop {
        ticker.tick().await;
        if *state.shutdown_tx.borrow() {
            break;
        }
        let games = state.db.list_games().unwrap_or_default();
        for g in games {
            if g.install_state != "ready" || !g.backup_enabled {
                continue;
            }
            let now = now_ms();
            let interval_ms = (g.backup_interval_hours.clamp(6, 12) as i64) * 3_600_000;
            let due = match g.last_backup_at {
                Some(last) => now.saturating_sub(last) >= interval_ms,
                None => true,
            };
            if !due {
                continue;
            }
            let st = state.clone();
            let id = g.app_id.clone();
            tokio::spawn(async move {
                if let Err(e) = run(st, &id, "system", true).await {
                    tracing::debug!("scheduled backup for {id}: {}", e.message);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(format_utc(0), "19700101-000000");
        assert_eq!(format_utc(1_700_000_000_000), "20231114-221320");
    }

    #[test]
    fn sanitizes_archive_parts() {
        assert_eq!(sanitize_part("My Server/world"), "My_Server_world");
        assert_eq!(sanitize_part("..."), "world");
    }

    #[test]
    fn creates_world_archive_and_applies_retention() {
        let base = std::env::temp_dir().join(format!("kriel-backup-test-{}-{}", std::process::id(), crate::crypto::random_id("tmp")));
        let world = base.join("world");
        let dest = base.join("backups");
        fs::create_dir_all(world.join("region")).unwrap();
        fs::create_dir_all(&dest).unwrap();
        fs::write(world.join("level.dat"), b"level-data").unwrap();
        fs::write(world.join("region").join("r.0.0.mca"), b"region-data").unwrap();
        let name = create_archive(&world, "world", &dest, "Test Server").unwrap();
        assert!(name.ends_with(".tar.gz"));
        let bytes = fs::read(dest.join(&name)).unwrap();
        assert!(bytes.len() > 10);
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
        // Verify archive contains world/level.dat and world/region/r.0.0.mca.
        let gz = flate2::read::GzDecoder::new(File::open(dest.join(&name)).unwrap());
        let mut tar = tar::Archive::new(gz);
        let mut found = Vec::new();
        for ent in tar.entries().unwrap() {
            let ent = ent.unwrap();
            found.push(ent.path().unwrap().to_string_lossy().to_string());
        }
        assert!(found.iter().any(|p| p.ends_with("level.dat")), "entries: {found:?}");
        assert!(found.iter().any(|p| p.ends_with("r.0.0.mca")), "entries: {found:?}");
        // Retention keeps only the newest N archives.
        fs::write(dest.join("old-1.tar.gz"), b"old").unwrap();
        fs::write(dest.join("old-2.tar.gz"), b"old").unwrap();
        apply_retention(&dest, 2);
        assert_eq!(list_files(&dest).len(), 2);
        let _ = fs::remove_dir_all(&base);
    }
}
