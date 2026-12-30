//! Safe Pterodactyl-style file manager restricted to a game server's own folder.
use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{self, ExtractLimits};
use crate::error::ApiError;
use crate::models::*;
use crate::state::AppState as ServerState;

use crate::game;

fn clean_rel(rel: &str) -> Result<String, ApiError> {
    let rel = rel.trim().replace('\\', "/");
    let trimmed = rel.trim_start_matches('/');
    if trimmed.contains('\0') {
        return Err(ApiError::validation("path contains a NUL byte"));
    }
    let mut parts: Vec<&str> = Vec::new();
    for comp in trimmed.split('/') {
        match comp {
            "" | "." => continue,
            ".." => return Err(ApiError::forbidden("path escapes the server folder")),
            c => {
                if c.contains(':') {
                    return Err(ApiError::forbidden("path contains an invalid drive prefix"));
                }
                parts.push(c);
            }
        }
    }
    Ok(parts.join("/"))
}

fn server_root(state: &ServerState, app_id: &str) -> Result<(GameRecord, PathBuf), ApiError> {
    let (game_rec, _app) = game::load_pair(state, app_id)?;
    let root = fs::canonicalize(&game_rec.server_dir)
        .map_err(|e| ApiError::validation(format!("server folder {} is not accessible: {e}", game_rec.server_dir)))?;
    Ok((game_rec, root))
}

fn resolve_existing(root: &Path, rel: &str) -> Result<PathBuf, ApiError> {
    let clean = clean_rel(rel)?;
    let p = if clean.is_empty() { root.to_path_buf() } else { root.join(&clean) };
    let canon = fs::canonicalize(&p).map_err(|_| ApiError::not_found(format!("'{}' was not found", if clean.is_empty() { "/" } else { &clean })))?;
    if canon != root && !canon.starts_with(root) {
        return Err(ApiError::forbidden("path resolves outside the server folder"));
    }
    Ok(canon)
}

fn resolve_for_create(root: &Path, rel: &str) -> Result<PathBuf, ApiError> {
    let clean = clean_rel(rel)?;
    if clean.is_empty() {
        return Err(ApiError::validation("a file or folder name is required"));
    }
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = clean.split('/').collect();
    for (i, comp) in parts.iter().enumerate() {
        let next = cur.join(comp);
        match fs::symlink_metadata(&next) {
            Ok(sm) => {
                if sm.file_type().is_symlink() {
                    return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
                }
                let canon = fs::canonicalize(&next).map_err(|e| ApiError::validation(format!("cannot access {}: {e}", next.display())))?;
                if canon != root && !canon.starts_with(root) {
                    return Err(ApiError::forbidden("path resolves outside the server folder"));
                }
                cur = canon;
            }
            Err(_) => {
                // Remaining path components do not exist yet; no symlink can exist here.
                for c in &parts[i..] {
                    cur = cur.join(c);
                }
                break;
            }
        }
    }
    Ok(cur)
}

fn rel_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default()
}

fn modified_ms(meta: &fs::Metadata) -> Option<i64> {
    meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64)
}

fn is_editable_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if let Some(ext) = lower.rsplit('.').next() {
        if matches!(
            ext,
            "jar" | "zip" | "gz" | "tgz" | "xz" | "bz2" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "pdf" | "class" | "so" | "dll" | "exe" | "bin" | "dat" | "mca" | "db" | "sqlite" | "ttf" | "woff" | "woff2"
        ) {
            return false;
        }
    }
    true
}

pub fn list_files(state: &ServerState, app_id: &str, rel: &str) -> Result<GameFileListing, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let dir = resolve_existing(&root, rel)?;
    if !dir.is_dir() {
        return Err(ApiError::validation("path is not a folder"));
    }
    let rd = fs::read_dir(&dir).map_err(|e| ApiError::internal(format!("cannot list folder: {e}")))?;
    let mut entries: Vec<GameFileEntry> = Vec::new();
    for ent in rd.flatten() {
        let raw = ent.path();
        let Ok(target) = fs::canonicalize(&raw) else { continue };
        if target != root && !target.starts_with(&root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&target) else { continue };
        let is_dir = meta.is_dir();
        if !is_dir && !meta.is_file() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        let rel_path = rel_display(&root, &raw);
        entries.push(GameFileEntry {
            editable: !is_dir && meta.len() <= 4 * 1024 * 1024 && is_editable_file(&name),
            name,
            path: rel_path,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: modified_ms(&meta),
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    let dir_rel = rel_display(&root, &dir);
    let current = if dir_rel.is_empty() { String::new() } else { dir_rel };
    let parent = if current.is_empty() {
        None
    } else if let Some(idx) = current.rfind('/') {
        Some(current[..idx].to_string())
    } else {
        Some(String::new())
    };
    Ok(GameFileListing { path: current, parent, server_dir: root.display().to_string(), entries })
}

pub fn read_file(state: &ServerState, app_id: &str, rel: &str) -> Result<GameFileRead, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let path = resolve_existing(&root, rel)?;
    if !path.is_file() {
        return Err(ApiError::validation("path is not a file"));
    }
    let meta = fs::metadata(&path).map_err(|e| ApiError::validation(format!("cannot read file: {e}")))?;
    if meta.len() > 4 * 1024 * 1024 {
        return Err(ApiError::payload_too_large("file is larger than 4 MB; download it instead of editing"));
    }
    let bytes = fs::read(&path).map_err(|e| ApiError::internal(format!("cannot read file: {e}")))?;
    let probe = &bytes[..bytes.len().min(8192)];
    if probe.contains(&0) {
        return Err(ApiError::validation("this looks like a binary file and cannot be edited as text"));
    }
    Ok(GameFileRead {
        path: rel_display(&root, &path),
        content: String::from_utf8_lossy(&bytes).to_string(),
        size: meta.len(),
        truncated: false,
    })
}

fn resolve_mutation_source(root: &Path, rel: &str) -> Result<PathBuf, ApiError> {
    let clean = clean_rel(rel)?;
    if clean.is_empty() {
        return Err(ApiError::validation("path is required"));
    }
    let parts: Vec<&str> = clean.split('/').collect();
    let mut cur = root.to_path_buf();
    for (i, comp) in parts.iter().enumerate() {
        let next = cur.join(comp);
        let sm = fs::symlink_metadata(&next).map_err(|_| ApiError::not_found(format!("'{clean}' was not found")))?;
        if sm.file_type().is_symlink() {
            return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
        }
        if i + 1 < parts.len() && !sm.is_dir() {
            return Err(ApiError::validation("path component is not a folder"));
        }
        cur = fs::canonicalize(&next).map_err(|e| ApiError::validation(format!("cannot access {}: {e}", next.display())))?;
        if cur != root && !cur.starts_with(root) {
            return Err(ApiError::forbidden("path resolves outside the server folder"));
        }
    }
    Ok(cur)
}

pub fn write_file(state: &ServerState, app_id: &str, rel: &str, content: &str) -> Result<GameFileActionResponse, ApiError> {
    if content.len() > 8 * 1024 * 1024 {
        return Err(ApiError::payload_too_large("file content is larger than 8 MB"));
    }
    let (_game, root) = server_root(state, app_id)?;
    let path = resolve_for_create(&root, rel)?;
    if path == root {
        return Err(ApiError::validation("a file name is required"));
    }
    if let Ok(sm) = fs::symlink_metadata(&path) {
        if sm.file_type().is_symlink() {
            return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
        }
        if sm.is_dir() {
            return Err(ApiError::validation("path is a folder"));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| ApiError::internal(format!("cannot create folder: {e}")))?;
        }
        let canon_parent = fs::canonicalize(parent).map_err(|e| ApiError::validation(format!("cannot access folder: {e}")))?;
        if canon_parent != root && !canon_parent.starts_with(&root) {
            return Err(ApiError::forbidden("path resolves outside the server folder"));
        }
    }
    fs::write(&path, content.as_bytes()).map_err(|e| ApiError::internal(format!("cannot write file: {e}")))?;
    let rel_path = rel_display(&root, &path);
    Ok(GameFileActionResponse { path: rel_path.clone(), message: format!("Saved {rel_path}") })
}

pub fn make_dir(state: &ServerState, app_id: &str, rel: &str) -> Result<GameFileActionResponse, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let path = resolve_for_create(&root, rel)?;
    if path == root {
        return Err(ApiError::validation("a folder name is required"));
    }
    fs::create_dir_all(&path).map_err(|e| ApiError::internal(format!("cannot create folder: {e}")))?;
    let rel_path = rel_display(&root, &path);
    Ok(GameFileActionResponse { path: rel_path.clone(), message: format!("Created folder {rel_path}") })
}

pub fn rename_path(state: &ServerState, app_id: &str, from: &str, to: &str) -> Result<GameFileActionResponse, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let src = resolve_mutation_source(&root, from)?;
    if src == root {
        return Err(ApiError::validation("cannot rename the server folder itself"));
    }
    let dst = resolve_for_create(&root, to)?;
    if dst == root {
        return Err(ApiError::validation("invalid destination path"));
    }
    if fs::symlink_metadata(&dst).is_ok() {
        return Err(ApiError::conflict(format!("'{}' already exists", rel_display(&root, &dst))));
    }
    if let Some(parent) = dst.parent() {
        if !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| ApiError::internal(format!("cannot create folder: {e}")))?;
        }
    }
    fs::rename(&src, &dst).map_err(|e| ApiError::internal(format!("cannot rename: {e}")))?;
    let rel_to = rel_display(&root, &dst);
    Ok(GameFileActionResponse { path: rel_to.clone(), message: format!("Renamed to {rel_to}") })
}

pub fn delete_path(state: &ServerState, app_id: &str, rel: &str) -> Result<GameFileActionResponse, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let target = resolve_mutation_source(&root, rel)?;
    if target == root {
        return Err(ApiError::validation("cannot delete the server folder itself"));
    }
    if target.is_dir() {
        fs::remove_dir_all(&target).map_err(|e| ApiError::internal(format!("cannot delete folder: {e}")))?;
    } else {
        fs::remove_file(&target).map_err(|e| ApiError::internal(format!("cannot delete file: {e}")))?;
    }
    let rel_path = rel_display(&root, &target);
    Ok(GameFileActionResponse { path: rel_path.clone(), message: format!("Deleted {rel_path}") })
}

pub fn sanitize_upload_name(filename: &str) -> Result<String, ApiError> {
    let base = filename.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." {
        return Err(ApiError::validation("a valid file name is required"));
    }
    if base.len() > 220 || base.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' ) ) {
        return Err(ApiError::validation("file name contains unsupported characters"));
    }
    Ok(base.to_string())
}

pub fn upload_destination(state: &ServerState, app_id: &str, dir_rel: &str, filename: &str) -> Result<(PathBuf, String), ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let dir = resolve_existing(&root, dir_rel)?;
    if !dir.is_dir() {
        return Err(ApiError::validation("upload target is not a folder"));
    }
    let name = sanitize_upload_name(filename)?;
    let dest = dir.join(&name);
    if let Ok(sm) = fs::symlink_metadata(&dest) {
        if sm.file_type().is_symlink() {
            return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
        }
        if sm.is_dir() {
            return Err(ApiError::validation("a folder with that name already exists"));
        }
    }
    let rel = rel_display(&root, &dest);
    Ok((dest, rel))
}

pub fn extract_archive(state: &ServerState, app_id: &str, rel: &str, target_rel: Option<&str>) -> Result<GameFileActionResponse, ApiError> {
    let (_game, root) = server_root(state, app_id)?;
    let archive_path = resolve_existing(&root, rel)?;
    if !archive_path.is_file() {
        return Err(ApiError::validation("archive path is not a file"));
    }
    let format = archive::format_from_filename(&archive_path.to_string_lossy())
        .ok_or_else(|| ApiError::validation("unsupported archive type (use .zip, .tar.gz, .tgz, .tar.xz or .txz)"))?;
    let target = match target_rel.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(t) => resolve_existing(&root, t)?,
        None => archive_path.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| root.clone()),
    };
    if !target.is_dir() {
        return Err(ApiError::validation("extract target is not a folder"));
    }
    // Extract into a fresh sibling staging folder first so an invalid archive can never wipe
    // or write through the existing target folder.
    let staging = root.join(format!(".kriel-extract-{}", crate::crypto::random_id("tmp")));
    fs::create_dir_all(&staging).map_err(|e| ApiError::internal(format!("cannot create extraction staging folder: {e}")))?;
    let max_total = state.config.max_upload_size.saturating_mul(4).max(2 * 1024 * 1024 * 1024).min(8 * 1024 * 1024 * 1024);
    let limits = ExtractLimits { max_total_bytes: max_total, max_files: 50_000 };
    let entries = match archive::extract_archive(&archive_path, &staging, format, limits) {
        Ok(e) => e,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(ApiError::validation(format!("could not extract archive: {e}")));
        }
    };
    if let Err(e) = merge_extracted_tree(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let _ = fs::remove_dir_all(&staging);
    let archive_rel = rel_display(&root, &archive_path);
    Ok(GameFileActionResponse {
        path: archive_rel.clone(),
        message: format!("Extracted {} entries from {archive_rel}", entries.len()),
    })
}

fn merge_extracted_tree(src: &Path, dst: &Path) -> Result<(), ApiError> {
    fs::create_dir_all(dst).map_err(|e| ApiError::internal(format!("cannot create target folder: {e}")))?;
    let rd = fs::read_dir(src).map_err(|e| ApiError::internal(format!("cannot read extracted folder: {e}")))?;
    for ent in rd.flatten() {
        let from = ent.path();
        let meta = fs::symlink_metadata(&from).map_err(|e| ApiError::internal(format!("cannot inspect extracted entry: {e}")))?;
        let name = ent.file_name();
        let to = dst.join(&name);
        if meta.file_type().is_symlink() {
            // Symlinks from archives are intentionally skipped during merge.
            continue;
        }
        if meta.is_dir() {
            match fs::symlink_metadata(&to) {
                Ok(tm) => {
                    if tm.file_type().is_symlink() {
                        return Err(ApiError::forbidden("cannot extract into a folder containing symlinks"));
                    }
                    if !tm.is_dir() {
                        return Err(ApiError::conflict(format!("cannot replace existing file '{}' with a folder", to.display())));
                    }
                }
                Err(_) => {
                    fs::create_dir_all(&to).map_err(|e| ApiError::internal(format!("cannot create folder: {e}")))?;
                }
            }
            merge_extracted_tree(&from, &to)?;
        } else if meta.is_file() {
            match fs::symlink_metadata(&to) {
                Ok(tm) => {
                    if tm.file_type().is_symlink() {
                        return Err(ApiError::forbidden("cannot overwrite a symlink while extracting"));
                    }
                    if tm.is_dir() {
                        return Err(ApiError::conflict(format!("cannot replace existing folder '{}' with a file", to.display())));
                    }
                    fs::remove_file(&to).map_err(|e| ApiError::internal(format!("cannot replace file: {e}")))?;
                }
                Err(_) => {}
            }
            if let Err(e) = fs::rename(&from, &to) {
                fs::copy(&from, &to).map_err(|e2| ApiError::internal(format!("cannot move extracted file: {e} / {e2}")))?;
                let _ = fs::remove_file(&from);
            }
        }
    }
    Ok(())
}

/// Atomically publish a temp upload over `dest` without following symlinks.
pub fn replace_upload_file(tmp: &Path, dest: &Path) -> Result<(), ApiError> {
    if let Ok(sm) = fs::symlink_metadata(dest) {
        if sm.file_type().is_symlink() {
            let _ = fs::remove_file(tmp);
            return Err(ApiError::forbidden("symlinks are not allowed in server paths"));
        }
        if sm.is_dir() {
            let _ = fs::remove_file(tmp);
            return Err(ApiError::validation("a folder with that name already exists"));
        }
    }
    #[cfg(windows)]
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    if let Err(e) = fs::rename(tmp, dest) {
        let _ = fs::remove_file(tmp);
        return Err(ApiError::internal(format!("cannot store uploaded file: {e}")));
    }
    Ok(())
}

pub fn sanitize_world_name(name: &str) -> Result<String, ApiError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 {
        return Err(ApiError::validation("world name must be 1-64 characters"));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) || n.starts_with('.') || n == ".." {
        return Err(ApiError::validation("world name may only contain letters, digits, '_', '-' and '.'"));
    }
    Ok(n.to_string())
}

fn set_level_name(server_dir: &Path, name: &str) {
    let path = server_dir.join("server.properties");
    let Ok(text) = fs::read_to_string(&path) else {
        // Still create a minimal properties file so the server uses this world.
        let _ = fs::write(&path, format!("level-name={name}\n"));
        return;
    };
    let mut out: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        if line.starts_with("level-name=") {
            out.push(format!("level-name={name}"));
            found = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !found {
        out.push(format!("level-name={name}"));
    }
    let mut content = out.join("\n");
    content.push('\n');
    let _ = fs::write(&path, content);
}

/// Import a Minecraft world from a `.zip` archive into `<server_dir>/<world_name>`, replacing an
/// existing world folder and updating server.properties `level-name`. The server must be stopped.
pub fn import_world(state: &ServerState, app_id: &str, zip_path: &Path, world_name: &str) -> Result<GameFileActionResponse, ApiError> {
    let (game_rec, app) = crate::game::load_pair(state, app_id)?;
    if game_rec.install_state != "ready" {
        return Err(ApiError::validation("wait for the server installation to finish before uploading a world"));
    }
    let live = state.manager.runtime_status(app_id);
    if app.desired_state != crate::models::DesiredState::Stopped || live.pid.is_some() || live.state.is_active() || live.state == crate::models::AppState::Starting {
        return Err(ApiError::validation("stop the server before uploading a world"));
    }
    let name = sanitize_world_name(world_name)?;
    let (_, root) = server_root(state, app_id)?;
    let world_root = crate::game::game_world_root(&game_rec, &root);
    if world_root != root && !world_root.starts_with(&root) {
        return Err(ApiError::forbidden("world folder resolves outside the server folder"));
    }
    let staging = root.join(format!(".kriel-world-{}", crate::crypto::random_id("tmp")));
    fs::create_dir_all(&staging).map_err(|e| ApiError::internal(format!("cannot create staging folder: {e}")))?;
    let cleanup = |staging: &Path| {
        let _ = fs::remove_dir_all(staging);
    };
    let max_total = state.config.max_upload_size.saturating_mul(8).max(4 * 1024 * 1024 * 1024).min(16 * 1024 * 1024 * 1024);
    let limits = ExtractLimits { max_total_bytes: max_total, max_files: 100_000 };
    if let Err(e) = archive::extract_archive(zip_path, &staging, archive::ArchiveFormat::Zip, limits) {
        cleanup(&staging);
        return Err(ApiError::validation(format!("world archive rejected: {e}")));
    }
    // A zipped world may wrap everything in one top-level folder (e.g. world/level.dat) or put
    // level.dat at the zip root. Detect which one is the actual world.
    let mut content_dir = staging.clone();
    if !staging.join("level.dat").is_file() {
        let entries: Vec<_> = fs::read_dir(&staging)
            .map_err(|e| ApiError::internal(format!("cannot read staging folder: {e}")))?
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n != "__MACOSX" && !n.starts_with('.')
            })
            .collect();
        let world_dirs: Vec<_> = entries.iter().filter(|e| e.path().is_dir() && e.path().join("level.dat").is_file()).collect();
        if world_dirs.len() == 1 {
            content_dir = world_dirs[0].path();
        }
    }
    if !content_dir.join("level.dat").is_file() {
        cleanup(&staging);
        return Err(ApiError::validation("this .zip does not look like a Minecraft world (level.dat not found)"));
    }
    let target = world_root.join(&name);
    if target == root || target == world_root {
        cleanup(&staging);
        return Err(ApiError::validation("invalid world folder name"));
    }
    match fs::symlink_metadata(&target) {
        Ok(sm) => {
            if sm.file_type().is_symlink() || !sm.is_dir() {
                fs::remove_file(&target).map_err(|e| {
                    cleanup(&staging);
                    ApiError::internal(format!("cannot replace existing world path: {e}"))
                })?;
            } else {
                fs::remove_dir_all(&target).map_err(|e| {
                    cleanup(&staging);
                    ApiError::internal(format!("cannot replace existing world folder: {e}"))
                })?;
            }
        }
        Err(_) => {}
    }
    if let Err(e) = fs::rename(&content_dir, &target) {
        cleanup(&staging);
        return Err(ApiError::internal(format!("cannot place world folder: {e}")));
    }
    cleanup(&staging);
    let _ = fs::remove_file(target.join("session.lock"));
    let message = if game_rec.loader == crate::game::LOADER_EASY_HORIZON {
        crate::game::set_easy_horizon_world_name(&root, &name)
            .map_err(|e| ApiError::internal(format!("cannot update server.toml: {e}")))?;
        format!("World uploaded and extracted to {name}/; server.toml world name set to {name}")
    } else {
        set_level_name(&root, &name);
        format!("World uploaded and extracted to {name}/; level-name set to {name}")
    };
    Ok(GameFileActionResponse { path: name.clone(), message })
}
