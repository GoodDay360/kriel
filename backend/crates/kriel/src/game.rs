//! Game service manager: Minecraft Java Edition servers with Fabric, auto-installed
//! BellSoft Liberica JREs, Modrinth mods and a Pterodactyl-style file browser.
//!
//! Each game server is backed by a hidden Kriel app (kind = "game") so process
//! supervision, TCP proxying, logs, metrics, port allocation and auto-restart reuse the
//! existing lightweight runtime without containers or external daemons.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::api::apps;
use crate::archive::{self, ArchiveFormat, ExtractLimits};
use crate::crypto::random_id;
use crate::deploy::sha256_file;
use crate::error::ApiError;
use crate::models::*;
use crate::platform;
use crate::state::AppState as ServerState;
use crate::urlfetch;

pub const GAME_MINECRAFT: &str = "minecraft";
pub const LOADER_FABRIC: &str = "fabric";
pub const LOADER_EASY_HORIZON: &str = "easy-horizon";
const EASY_HORIZON_SERVER_NAME: &str = "server";
const EASY_HORIZON_SCRIPT: &str = "easy-server";
const EASY_HORIZON_SCRIPT_URL: &str = "https://raw.githubusercontent.com/GoodDay360/easy-horizon-server/main/easy-server";
const EASY_HORIZON_SCRIPT_MAX: u64 = 2 * 1024 * 1024;
const EASY_HORIZON_DATA_DIR: &str = "easy-server-data";
const EASY_HORIZON_LEGACY_DATA_DIR: &str = "horizon-server-data";
const EASY_HORIZON_RELEASES_URL: &str = "https://api.github.com/repos/GoodDay360/easy-horizon-server/releases?per_page=100";
const EASY_HORIZON_VERSIONS_TTL_MS: i64 = 5 * 60 * 60 * 1000;
const EASY_HORIZON_INSTALL_TIMEOUT_SECS: u64 = 30 * 60;
const MAX_JAVA_DOWNLOAD: u64 = 768 * 1024 * 1024;
const FABRIC_INSTALL_TIMEOUT_SECS: u64 = 15 * 60;
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_INSTALL_OUTPUT_LINES: usize = 80;

static MC_VERSIONS_CACHE: Mutex<Option<(i64, Vec<McVersionInfo>, Option<String>)>> = Mutex::new(None);
static EASY_HORIZON_VERSIONS_CACHE: Mutex<Option<(i64, EasyHorizonVersionsResponse)>> = Mutex::new(None);
static HORIZON_UPDATES: Mutex<Option<HashMap<String, HorizonUpdateStatus>>> = Mutex::new(None);

fn horizon_update_status(app_id: &str) -> Option<HorizonUpdateStatus> {
    HORIZON_UPDATES
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|map| map.get(app_id).cloned()))
}

fn set_horizon_update_status(app_id: &str, status: HorizonUpdateStatus) {
    if let Ok(mut guard) = HORIZON_UPDATES.lock() {
        guard.get_or_insert_with(HashMap::new).insert(app_id.to_string(), status);
    }
}

fn clear_horizon_update_status(app_id: &str) {
    if let Ok(mut guard) = HORIZON_UPDATES.lock() {
        if let Some(map) = guard.as_mut() {
            map.remove(app_id);
        }
    }
}

fn clear_easy_horizon_versions_cache() {
    if let Ok(mut guard) = EASY_HORIZON_VERSIONS_CACHE.lock() {
        *guard = None;
    }
}

pub fn easy_horizon_installed_release(server_dir: &Path) -> Option<String> {
    let path = easy_horizon_data_dir(server_dir).join("release");
    fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn log_line(state: &ServerState, app_id: &str, line: impl AsRef<str>) {
    let line = line.as_ref();
    tracing::info!("[game {app_id}] {line}");
    let _ = state.db.game_append_log(app_id, line);
}

fn log_async(state: Arc<ServerState>, app_id: String, line: String) {
    log_line(&state, &app_id, line);
}

fn validate_game_name(name: &str) -> Result<String, ApiError> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 {
        return Err(ApiError::validation("server name must be 1-64 characters"));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) || n.starts_with('.') || n.starts_with('-') {
        return Err(ApiError::validation("server name may only contain letters, digits, '.', '-' and '_' and must start with a letter or digit"));
    }
    Ok(n.to_string())
}

pub fn build_launch_args(memory_mb: u32, xms_mb: u32, custom_args: &str) -> String {
    let mut args = format!("-Xms{}M -Xmx{}M", xms_mb, memory_mb);
    let extra = custom_args.trim();
    if !extra.is_empty() {
        args.push(' ');
        args.push_str(extra);
    }
    args.push_str(" -jar fabric-server-launch.jar nogui");
    args
}

pub fn default_xms_mb(memory_mb: u32) -> u32 {
    crate::db::default_xms_mb(memory_mb)
}

pub fn validate_custom_args(s: &str) -> Result<String, ApiError> {
    if s.len() > 1024 || s.contains('\0') || s.contains('\n') || s.contains('\r') {
        return Err(ApiError::validation("custom args must be a single line of at most 1024 characters"));
    }
    Ok(s.trim().to_string())
}

pub fn validate_mc_version(v: &str) -> Result<String, ApiError> {
    let v = v.trim();
    if v.is_empty() || v.len() > 64 {
        return Err(ApiError::validation("Minecraft version is required"));
    }
    if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-')) {
        return Err(ApiError::validation("invalid Minecraft version"));
    }
    Ok(v.to_string())
}

pub fn validate_loader_version(v: &str) -> Result<String, ApiError> {
    let v = v.trim();
    if v.is_empty() || v.len() > 64 {
        return Err(ApiError::validation("Fabric loader version is required"));
    }
    if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-')) {
        return Err(ApiError::validation("invalid Fabric loader version"));
    }
    Ok(v.to_string())
}

pub fn validate_server_software(v: &str) -> Result<String, ApiError> {
    let s = v.trim().to_ascii_lowercase();
    match s.as_str() {
        "" => Ok(LOADER_FABRIC.to_string()),
        LOADER_FABRIC | LOADER_EASY_HORIZON => Ok(s),
        _ => Err(ApiError::validation(format!("unsupported server software '{v}' (use 'fabric' or 'easy-horizon')"))),
    }
}

/// Easy Horizon Server currently publishes an armv7 Linux build only.
pub fn easy_horizon_supported() -> bool {
    std::env::consts::OS == "linux" && std::env::consts::ARCH == "arm"
}

/// Data folder used by the Easy Horizon script. New installs use easy-server-data; existing
/// installs made before the script rename keep using horizon-server-data, matching the script.
pub fn easy_horizon_data_dir(server_dir: &Path) -> PathBuf {
    let current = server_dir.join(EASY_HORIZON_DATA_DIR);
    if current.exists() {
        return current;
    }
    let legacy = server_dir.join(EASY_HORIZON_LEGACY_DATA_DIR);
    if legacy.exists() {
        return legacy;
    }
    current
}

pub fn easy_horizon_server_dir(server_dir: &Path) -> PathBuf {
    easy_horizon_data_dir(server_dir).join("servers").join(EASY_HORIZON_SERVER_NAME)
}

pub fn build_easy_horizon_args() -> String {
    format!("easy-server start --name {EASY_HORIZON_SERVER_NAME} --accept-eula --port {{port}}")
}

/// Folder that holds the world folders: the server folder for Fabric, or the Easy Horizon
/// server's own folder under easy-server-data (or horizon-server-data for older servers).
pub fn game_world_root(game: &GameRecord, server_dir: &Path) -> PathBuf {
    if game.loader == LOADER_EASY_HORIZON {
        easy_horizon_server_dir(server_dir)
    } else {
        server_dir.to_path_buf()
    }
}

pub fn game_world_name(game: &GameRecord, server_dir: &Path) -> String {
    if game.loader == LOADER_EASY_HORIZON {
        let path = easy_horizon_server_dir(server_dir).join("server.toml");
        let text = fs::read_to_string(path).unwrap_or_default();
        if let Some(name) = toml_get_string(&text, "world", "name") {
            if !name.trim().is_empty() {
                return name;
            }
        }
        return "world".into();
    }
    let props = fs::read_to_string(server_dir.join("server.properties")).unwrap_or_default();
    for line in props.lines() {
        if let Some(v) = line.trim().strip_prefix("level-name=") {
            let v = v.trim();
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    "world".into()
}

fn toml_parse_basic_string(raw: &str) -> Option<String> {
    let raw = raw.trim_start();
    if !raw.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = raw[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            },
            _ => out.push(c),
        }
    }
    None
}

fn toml_section_line_range(lines: &[String], section: &str) -> Option<(usize, usize)> {
    let mut start = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            let name = t[1..t.len() - 1].trim();
            if start.is_some() && name != section {
                return Some((start.unwrap(), i));
            }
            if name == section && start.is_none() {
                start = Some(i);
            }
        }
    }
    start.map(|s| (s, lines.len()))
}

fn toml_get_string(text: &str, section: &str, key: &str) -> Option<String> {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let (start, end) = toml_section_line_range(&lines, section)?;
    for line in &lines[start + 1..end] {
        let t = line.trim();
        if let Some((k, v)) = t.split_once('=') {
            if k.trim() == key {
                return toml_parse_basic_string(v.trim());
            }
        }
    }
    None
}

fn toml_set_string(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let encoded = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    let mut replaced = false;
    if let Some((start, end)) = toml_section_line_range(&lines, section) {
        for line in &mut lines[start + 1..end] {
            let t = line.trim();
            if let Some((k, _)) = t.split_once('=') {
                if k.trim() == key {
                    *line = format!("{key} = {encoded}");
                    replaced = true;
                    break;
                }
            }
        }
        if !replaced {
            let mut insert_at = end;
            while insert_at > start + 1 && lines[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            lines.insert(insert_at, format!("{key} = {encoded}"));
        }
    } else {
        if !lines.is_empty() && !lines.last().map(|l| l.trim().is_empty()).unwrap_or(true) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key} = {encoded}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn write_easy_horizon_toml_string(server_dir: &Path, section: &str, key: &str, value: &str) -> Result<(), String> {
    let path = easy_horizon_server_dir(server_dir).join("server.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let updated = toml_set_string(&text, section, key, value);
    fs::write(&path, updated).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

pub fn set_easy_horizon_motd(server_dir: &Path, motd: &str) -> Result<(), String> {
    write_easy_horizon_toml_string(server_dir, "server", "motd", motd)
}

pub fn set_easy_horizon_world_name(server_dir: &Path, name: &str) -> Result<(), String> {
    write_easy_horizon_toml_string(server_dir, "world", "name", name)
}

pub fn java_major_heuristic(mc_version: &str) -> u32 {
    let v = mc_version.trim();
    let parts: Vec<u32> = v
        .split(['.', '-', '_', ' '])
        .take_while(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|s| s.parse::<u32>().ok())
        .collect();
    if parts.is_empty() {
        // Snapshot-style names: 24w14a / 21w... Use the year as a rough signal, Java 21 for 2023+.
        let year: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
        return match year.parse::<u32>() {
            Ok(y) if y >= 24 && y < 100 => 21,
            Ok(y) if y >= 20 && y < 100 => 17,
            _ => 21,
        };
    }
    let major = parts[0];
    if major == 1 {
        let minor = parts.get(1).copied().unwrap_or(0);
        let patch = parts.get(2).copied().unwrap_or(0);
        if minor > 20 || (minor == 20 && patch >= 5) {
            21
        } else if minor >= 17 {
            17
        } else {
            8
        }
    } else if major >= 26 {
        25
    } else if major >= 21 {
        21
    } else if major >= 17 {
        17
    } else {
        8
    }
}

/// Folders where game servers may be placed. If KRIEL_ALLOWED_ROOTS is set explicitly we expose
/// those configured roots; otherwise a dedicated folder inside KRIEL_DATA_DIR is used so the
/// server directory never collides with Kriel's own subfolders.
pub fn allowed_game_roots(state: &ServerState) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if state.config.allowed_roots_explicit {
        for r in &state.config.allowed_roots {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
    } else {
        out.push(state.config.data_dir.join("game-servers"));
    }
    out
}

pub fn display_roots(state: &ServerState) -> Vec<String> {
    allowed_game_roots(state).iter().map(|p| p.display().to_string()).collect()
}

/// Folders where world backups may be stored. If KRIEL_ALLOWED_ROOTS is explicit, those roots are
/// selectable; otherwise backups go under KRIEL_DATA_DIR/backups.
pub fn allowed_backup_roots(state: &ServerState) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if state.config.allowed_roots_explicit {
        for r in &state.config.allowed_roots {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
    } else {
        out.push(state.config.data_dir.join("backups"));
    }
    out
}

fn looks_like_backup_root(p: &std::path::Path) -> bool {
    p.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("backup"))
        .unwrap_or(false)
}

pub fn default_backup_root(state: &ServerState) -> Option<PathBuf> {
    let roots = allowed_backup_roots(state);
    roots.iter().find(|r| looks_like_backup_root(r)).cloned().or_else(|| roots.first().cloned())
}

pub fn display_backup_roots(state: &ServerState) -> Vec<String> {
    allowed_backup_roots(state).iter().map(|p| p.display().to_string()).collect()
}

/// Resolve a requested backup root against the configured allowed backup roots. Creates the
/// configured root if it does not exist yet, then canonicalizes it.
pub fn resolve_backup_root_choice(state: &ServerState, requested: &str) -> Result<PathBuf, ApiError> {
    let allowed = allowed_backup_roots(state);
    let cand = PathBuf::from(requested.trim());
    if requested.trim().is_empty() || !cand.is_absolute() {
        return Err(ApiError::validation("backup root must be an absolute path from KRIEL_ALLOWED_ROOTS"));
    }
    let requested_norm = cand.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
    let matched = allowed.iter().find(|a| {
        let a_norm = a.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
        a_norm == requested_norm
    });
    let Some(root) = matched.cloned().or_else(|| {
        fs::canonicalize(&cand).ok().and_then(|c| allowed.iter().find(|a| fs::canonicalize(a).ok().as_ref() == Some(&c)).cloned())
    }) else {
        return Err(ApiError::forbidden(format!(
            "backup root '{}' is not allowed; choose one of: {}",
            requested.trim(),
            allowed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
        )));
    };
    if !root.exists() {
        fs::create_dir_all(&root).map_err(|e| ApiError::validation(format!("cannot create backup root {}: {e}", root.display())))?;
    }
    let canon = fs::canonicalize(&root).map_err(|e| ApiError::validation(format!("backup root {} is not accessible: {e}", root.display())))?;
    if !canon.is_dir() {
        return Err(ApiError::validation(format!("backup root {} is not a folder", canon.display())));
    }
    Ok(canon)
}

/// Destination folder for one server's backups:
/// - if the chosen root is itself a backup folder (e.g. /backup), use `<root>/<server-name>/`
/// - otherwise use `<root>/backup/<server-name>/`
pub fn backup_dir_for(state: &ServerState, app_name: &str, chosen_root: Option<&str>) -> Result<PathBuf, ApiError> {
    let root_path = match chosen_root.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(r) => resolve_backup_root_choice(state, r)?,
        None => {
            let def = default_backup_root(state).ok_or_else(|| ApiError::validation("no backup root folder is configured"))?;
            if !def.exists() {
                fs::create_dir_all(&def).map_err(|e| ApiError::validation(format!("cannot create backup root {}: {e}", def.display())))?;
            }
            fs::canonicalize(&def).map_err(|e| ApiError::validation(format!("backup root {} is not accessible: {e}", def.display())))?
        }
    };
    let base = if looks_like_backup_root(&root_path) {
        root_path.join(app_name)
    } else {
        root_path.join("backup").join(app_name)
    };
    fs::create_dir_all(&base).map_err(|e| ApiError::validation(format!("cannot create backup folder {}: {e}", base.display())))?;
    let canon = fs::canonicalize(&base).map_err(|e| ApiError::validation(format!("backup folder {} is not accessible: {e}", base.display())))?;
    if canon != root_path && !canon.starts_with(&root_path) {
        return Err(ApiError::forbidden("backup folder resolves outside the allowed backup root"));
    }
    Ok(canon)
}

pub fn resolve_game_root(state: &ServerState, requested: Option<&str>) -> Result<PathBuf, ApiError> {
    use std::path::Component;
    let allowed = allowed_game_roots(state);
    if allowed.is_empty() {
        return Err(ApiError::validation("no game server root folder is configured"));
    }
    let raw_req = requested.map(|s| s.trim()).filter(|s| !s.is_empty());
    let candidate = match raw_req {
        Some(r) => {
            let p = PathBuf::from(r);
            if !p.is_absolute() {
                return Err(ApiError::validation("server root must be an absolute path from KRIEL_ALLOWED_ROOTS"));
            }
            p
        }
        None => allowed[0].clone(),
    };
    if candidate.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ApiError::forbidden("root path must not contain '..'"));
    }
    let matching = allowed
        .iter()
        .filter(|a| candidate == **a || candidate.starts_with(a))
        .max_by_key(|a| a.components().count())
        .cloned()
        .ok_or_else(|| {
            ApiError::forbidden(format!(
                "root '{}' is not allowed; choose one of: {}",
                candidate.display(),
                allowed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
            ))
        })?;
    // The configured root itself is trusted; create it if it does not exist yet, then verify
    // every requested path component without following symlinks.
    if !matching.exists() {
        fs::create_dir_all(&matching).map_err(|e| ApiError::validation(format!("cannot create root folder {}: {e}", matching.display())))?;
    }
    let allowed_canon = fs::canonicalize(&matching).map_err(|e| ApiError::validation(format!("root folder {} is not accessible: {e}", matching.display())))?;
    if !allowed_canon.is_dir() {
        return Err(ApiError::validation(format!("root {} is not a folder", allowed_canon.display())));
    }
    let rel = candidate.strip_prefix(&matching).map_err(|_| ApiError::forbidden("root path is outside KRIEL_ALLOWED_ROOTS"))?;
    let mut cur = allowed_canon.clone();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                let next = cur.join(part);
                match fs::symlink_metadata(&next) {
                    Ok(sm) => {
                        if sm.file_type().is_symlink() {
                            return Err(ApiError::forbidden("symlinks are not allowed in server root paths"));
                        }
                        if !sm.is_dir() {
                            return Err(ApiError::validation(format!("{} is not a folder", next.display())));
                        }
                        cur = fs::canonicalize(&next).map_err(|e| ApiError::validation(format!("cannot access {}: {e}", next.display())))?;
                    }
                    Err(_) => {
                        fs::create_dir_all(&next).map_err(|e| ApiError::validation(format!("cannot create folder {}: {e}", next.display())))?;
                        cur = fs::canonicalize(&next).map_err(|e| ApiError::validation(format!("cannot access {}: {e}", next.display())))?;
                    }
                }
                if !cur.starts_with(&allowed_canon) {
                    return Err(ApiError::forbidden("root resolves outside KRIEL_ALLOWED_ROOTS"));
                }
            }
            _ => return Err(ApiError::forbidden("root path contains unsupported components")),
        }
    }
    Ok(cur)
}

pub fn game_meta(state: &ServerState) -> GameMeta {
    let roots = display_roots(state);
    GameMeta {
        games: vec![GameTypeInfo {
            id: GAME_MINECRAFT.into(),
            name: "Minecraft".into(),
            description: "Minecraft Java Edition. Pick Fabric (with Java and Modrinth mods) or Easy Horizon Server (Rust, no Java).".into(),
            loader: LOADER_FABRIC.into(),
            available: true,
        }],
        default_root: roots.first().cloned(),
        roots,
        backup_roots: display_backup_roots(state),
        default_backup_root: default_backup_root(state).map(|p| p.display().to_string()),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        java_provider: "BellSoft Liberica JRE".into(),
        java_note: "Java runs on BellSoft Liberica JRE builds fetched from the BellSoft API (JRE only, including arm32/arm64).".into(),
    }
}

async fn get_json(url: &str) -> Result<Value, ApiError> {
    urlfetch::fetch_json_public_https(url, MAX_JSON_BYTES).await
}

pub fn encode_component(s: &str) -> String {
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

pub async fn mc_versions() -> Result<McVersionsResponse, ApiError> {
    let now = now_ms();
    if let Ok(guard) = MC_VERSIONS_CACHE.lock() {
        if let Some((at, versions, recommended)) = guard.as_ref() {
            if now - *at < 3_600_000 {
                return Ok(McVersionsResponse { versions: versions.clone(), recommended: recommended.clone() });
            }
        }
    }
    let game = get_json("https://meta.fabricmc.net/v2/versions/game").await?;
    let inter = get_json("https://meta.fabricmc.net/v2/versions/intermediary").await?;
    let inter_set: HashSet<String> = inter
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v.get("version").and_then(|x| x.as_str()).map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let mut versions: Vec<McVersionInfo> = Vec::new();
    let mut recommended: Option<String> = None;
    if let Some(arr) = game.as_array() {
        for item in arr {
            let Some(version) = item.get("version").and_then(|v| v.as_str()) else { continue };
            let stable = item.get("stable").and_then(|v| v.as_bool()).unwrap_or(false);
            if !stable || !inter_set.contains(version) {
                continue;
            }
            if recommended.is_none() {
                recommended = Some(version.to_string());
            }
            versions.push(McVersionInfo {
                version: version.to_string(),
                stable,
                java_major: java_major_heuristic(version),
                loader_version: String::new(),
            });
        }
    }
    if versions.is_empty() {
        return Err(ApiError::internal("Fabric meta returned no supported Minecraft versions"));
    }
    if let Ok(mut guard) = MC_VERSIONS_CACHE.lock() {
        *guard = Some((now, versions.clone(), recommended.clone()));
    }
    Ok(McVersionsResponse { versions, recommended })
}

fn easy_horizon_version_key(v: &str) -> String {
    let mut key = String::new();
    for part in v.split(|c: char| !c.is_ascii_digit()) {
        if !part.is_empty() {
            if let Ok(n) = part.parse::<u64>() {
                key.push_str(&format!("{n:08}"));
            }
        }
    }
    key
}

/// Parses the published release tags used by Easy Horizon Server. Legacy server@1.0.N tags
/// are Minecraft 26.4.1 and sort below its first server@26.4.1-pN patch.
fn parse_easy_horizon_tag(tag: &str) -> Option<(String, u64)> {
    if let Some(rest) = tag.strip_prefix("server@1.0.") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            let n = rest.parse::<u64>().ok()?;
            return Some(("26.4.1".to_string(), n));
        }
    }
    let rest = tag.strip_prefix("server@")?;
    let (version, patch) = rest.rsplit_once("-p")?;
    if version.is_empty()
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        || patch.is_empty()
        || !patch.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let n = patch.parse::<u64>().ok()?;
    Some((version.to_string(), 1000 + n))
}

fn easy_horizon_release_key(tag: &str) -> Option<(String, u64)> {
    parse_easy_horizon_tag(tag).map(|(version, rank)| (easy_horizon_version_key(&version), rank))
}

fn easy_horizon_is_downgrade(
    current_mc: &str,
    installed_release: Option<&str>,
    target_mc: &str,
    target_release: &str,
) -> bool {
    let from_mc = easy_horizon_version_key(current_mc);
    let to_mc = easy_horizon_version_key(target_mc);
    if !from_mc.is_empty() && !to_mc.is_empty() && to_mc < from_mc {
        return true;
    }
    if from_mc == to_mc {
        if let (Some(installed), Some(target)) = (
            installed_release.and_then(easy_horizon_release_key),
            easy_horizon_release_key(target_release),
        ) {
            return target < installed;
        }
    }
    false
}

fn parse_easy_horizon_releases(value: &Value) -> EasyHorizonVersionsResponse {
    let mut by_version: HashMap<String, Vec<(u64, String)>> = HashMap::new();
    if let Some(releases) = value.as_array() {
        for release in releases {
            if release.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(tag) = release.get("tag_name").and_then(|v| v.as_str()) else { continue };
            let Some((version, rank)) = parse_easy_horizon_tag(tag) else { continue };
            let entry = by_version.entry(version).or_default();
            if !entry.iter().any(|(_, existing)| existing == tag) {
                entry.push((rank, tag.to_string()));
            }
        }
    }
    let mut rows: Vec<(String, String, Vec<String>)> = by_version
        .into_iter()
        .map(|(version, mut items)| {
            items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            (easy_horizon_version_key(&version), version, items.into_iter().map(|(_, tag)| tag).collect())
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let versions: Vec<EasyHorizonVersionInfo> = rows
        .into_iter()
        .map(|(_, version, releases)| {
            let latest_release = releases.first().cloned().unwrap_or_default();
            EasyHorizonVersionInfo {
                version,
                latest_release,
                releases,
            }
        })
        .collect();
    let recommended = versions.first().map(|v| v.version.clone());
    EasyHorizonVersionsResponse { versions, recommended }
}

pub async fn easy_horizon_versions(force_refresh: bool) -> Result<EasyHorizonVersionsResponse, ApiError> {
    let now = now_ms();
    if force_refresh {
        clear_easy_horizon_versions_cache();
    } else if let Ok(guard) = EASY_HORIZON_VERSIONS_CACHE.lock() {
        if let Some((at, cached)) = guard.as_ref() {
            if now - *at < EASY_HORIZON_VERSIONS_TTL_MS {
                return Ok(cached.clone());
            }
        }
    }
    let body = get_json(EASY_HORIZON_RELEASES_URL).await?;
    let result = parse_easy_horizon_releases(&body);
    if result.versions.is_empty() {
        return Err(ApiError::internal("Easy Horizon Server has no published server release yet"));
    }
    if let Ok(mut guard) = EASY_HORIZON_VERSIONS_CACHE.lock() {
        *guard = Some((now, result.clone()));
    }
    Ok(result)
}

async fn mojang_java_major(mc_version: &str) -> Option<u32> {
    let manifest = get_json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json").await.ok()?;
    let versions = manifest.get("versions")?.as_array()?;
    let entry = versions.iter().find(|v| v.get("id").and_then(|x| x.as_str()) == Some(mc_version))?;
    let url = entry.get("url")?.as_str()?;
    let detail = get_json(url).await.ok()?;
    detail.get("javaVersion")?.get("majorVersion")?.as_u64().map(|v| v as u32)
}

async fn fetch_loader_versions(mc_version: &str) -> Result<Vec<LoaderVersionInfo>, ApiError> {
    let url = format!("https://meta.fabricmc.net/v2/versions/loader/{}", encode_component(mc_version));
    let arr = get_json(&url).await?;
    let Some(list) = arr.as_array() else {
        return Err(ApiError::validation(format!("no Fabric loader found for Minecraft {mc_version}")));
    };
    let mut versions = Vec::new();
    for item in list {
        let Some(ver) = item.get("loader").and_then(|l| l.get("version")).and_then(|v| v.as_str()) else { continue };
        let stable = item.get("loader").and_then(|l| l.get("stable")).and_then(|v| v.as_bool()).unwrap_or(true);
        versions.push(LoaderVersionInfo { version: ver.to_string(), stable });
    }
    if versions.is_empty() {
        return Err(ApiError::validation(format!("Minecraft {mc_version} is not supported by Fabric yet")));
    }
    Ok(versions)
}

async fn latest_loader_version(mc_version: &str) -> Result<String, ApiError> {
    let list = fetch_loader_versions(mc_version).await?;
    Ok(list
        .iter()
        .find(|v| v.stable)
        .or_else(|| list.first())
        .map(|v| v.version.clone())
        .unwrap_or_default())
}

pub async fn loader_versions(mc_version: &str) -> Result<LoaderVersionsResponse, ApiError> {
    let mc = validate_mc_version(mc_version)?;
    let versions = fetch_loader_versions(&mc).await?;
    Ok(LoaderVersionsResponse { versions })
}

async fn resolve_loader_version(mc_version: &str, requested: Option<&str>) -> Result<String, ApiError> {
    if let Some(req) = requested.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let v = validate_loader_version(req)?;
        let list = fetch_loader_versions(mc_version).await?;
        if !list.iter().any(|l| l.version == v) {
            return Err(ApiError::validation(format!("Fabric loader {v} is not available for Minecraft {mc_version}")));
        }
        return Ok(v);
    }
    latest_loader_version(mc_version).await
}

struct BellSoftTarget {
    os: &'static str,
    arch: &'static str,
    bitness: u32,
    package_type: &'static str,
    format: ArchiveFormat,
    label: &'static str,
}

fn bellsoft_target() -> Result<BellSoftTarget, ApiError> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let t = match (os, arch) {
        ("linux", "x86_64") => BellSoftTarget { os: "linux", arch: "x86", bitness: 64, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "linux-x64" },
        ("linux", "aarch64") => BellSoftTarget { os: "linux", arch: "arm", bitness: 64, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "linux-arm64" },
        ("linux", "arm") => BellSoftTarget { os: "linux", arch: "arm", bitness: 32, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "linux-arm32" },
        ("linux", "x86") => BellSoftTarget { os: "linux", arch: "x86", bitness: 32, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "linux-x86" },
        ("macos", "x86_64") => BellSoftTarget { os: "macos", arch: "x86", bitness: 64, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "macos-x64" },
        ("macos", "aarch64") => BellSoftTarget { os: "macos", arch: "arm", bitness: 64, package_type: "tar.gz", format: ArchiveFormat::TarGz, label: "macos-arm64" },
        ("windows", "x86_64") => BellSoftTarget { os: "windows", arch: "x86", bitness: 64, package_type: "zip", format: ArchiveFormat::Zip, label: "windows-x64" },
        ("windows", "aarch64") => BellSoftTarget { os: "windows", arch: "arm", bitness: 64, package_type: "zip", format: ArchiveFormat::Zip, label: "windows-arm64" },
        ("windows", "x86") => BellSoftTarget { os: "windows", arch: "x86", bitness: 32, package_type: "zip", format: ArchiveFormat::Zip, label: "windows-x86" },
        _ => return Err(ApiError::internal(format!("BellSoft JRE auto-install is not available for {os}/{arch}"))),
    };
    Ok(t)
}

fn version_key(v: &str) -> Vec<u64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in v.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(cur.parse().unwrap_or(0));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.parse().unwrap_or(0));
    }
    out
}

fn find_java(root: &Path) -> Option<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Option<PathBuf>) {
        if depth > 4 || out.is_some() {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else { return };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                let name = ent.file_name().to_string_lossy().to_ascii_lowercase();
                if name == "bin" {
                    for cand in ["java", "java.exe"] {
                        let j = p.join(cand);
                        if j.is_file() {
                            *out = Some(j);
                            return;
                        }
                    }
                } else {
                    walk(&p, depth + 1, out);
                }
            }
        }
    }
    let mut found = None;
    walk(root, 0, &mut found);
    found
}

fn parse_java_major(version_output: &str) -> Option<u32> {
    // Matches: openjdk version "25.0.4" / java version "1.8.0_401" / openjdk version "17.0.12"
    let idx = version_output.find("version \"")?;
    let rest = &version_output[idx + "version \"".len()..];
    let ver = rest.split('"').next()?.trim();
    let mut parts = ver.split(['.', '_', '-', '+']);
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn java_exe_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

fn system_java_candidates() -> Vec<PathBuf> {
    let exe = java_exe_name();
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    };
    if let Ok(jh) = std::env::var("JAVA_HOME") {
        let jh = jh.trim();
        if !jh.is_empty() {
            push(PathBuf::from(jh).join("bin").join(exe));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            push(dir.join(exe));
        }
    }
    #[cfg(unix)]
    {
        for root in ["/usr/lib/jvm", "/usr/local/sdkman/candidates/java", "/opt/java", "/opt/jdk"] {
            if let Ok(rd) = fs::read_dir(root) {
                for ent in rd.flatten() {
                    let p = ent.path();
                    push(p.join("bin").join(exe));
                    // macOS layout
                    push(p.join("Contents").join("Home").join("bin").join(exe));
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for env_key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(base) = std::env::var(env_key) {
                for vendor in ["Java", "Eclipse Adoptium", "BellSoft", "Microsoft"] {
                    let dir = PathBuf::from(&base).join(vendor);
                    if let Ok(rd) = fs::read_dir(dir) {
                        for ent in rd.flatten() {
                            push(ent.path().join("bin").join(exe));
                        }
                    }
                }
            }
        }
    }
    out
}

async fn detect_system_java(major: u32) -> Option<PathBuf> {
    for cand in system_java_candidates() {
        let mut cmd = tokio::process::Command::new(&cand);
        cmd.arg("-version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(4), cmd.output()).await else { continue };
        let mut text = String::from_utf8_lossy(&output.stderr).to_string();
        text.push_str(&String::from_utf8_lossy(&output.stdout));
        if parse_java_major(&text) == Some(major) {
            return Some(cand);
        }
    }
    None
}

async fn ensure_java(state: &Arc<ServerState>, app_id: &str, major: u32) -> Result<PathBuf, ApiError> {
    // 1. Reuse an already-installed system Java when its major version matches exactly.
    if let Some(system_java) = detect_system_java(major).await {
        let _ = state
            .db
            .game_append_log(app_id, &format!("Reusing system Java {major} at {} (no download needed)", system_java.display()));
        return Ok(system_java);
    }
    // 2. Reuse the shared BellSoft JRE cache under KRIEL_DATA_DIR/game-runtime across all servers.
    let target = bellsoft_target()?;
    let runtime_root = state.config.data_dir.join("game-runtime");
    fs::create_dir_all(&runtime_root).map_err(|e| ApiError::internal(format!("cannot create Java runtime folder: {e}")))?;
    let cache_dir = runtime_root.join(format!("jre-{major}-{}", target.label));
    if cache_dir.is_dir() {
        if let Some(java) = find_java(&cache_dir) {
            let _ = platform::make_executable(&java);
            let _ = state
                .db
                .game_append_log(app_id, &format!("Reusing cached BellSoft Liberica JRE {major} at {} (no download needed)", java.display()));
            return Ok(java);
        }
        // Incomplete/corrupt cache: remove and reinstall.
        let _ = fs::remove_dir_all(&cache_dir);
    }
    let url = format!(
        "https://api.bell-sw.com/v1/liberica/releases?version-feature={major}&version-modifier=latest&os={}&arch={}&bitness={}&package-type={}&bundle-type=jre&output=json",
        target.os, target.arch, target.bitness, target.package_type
    );
    log_line(state, app_id, format!("Querying BellSoft API for Liberica JRE {major} ({})", target.label));
    let data = get_json(&url).await.map_err(|e| ApiError::internal(format!("BellSoft API request failed: {}", e.message)))?;
    let Some(arr) = data.as_array() else {
        return Err(ApiError::internal("BellSoft API returned an unexpected response"));
    };
    let Some(best) = arr.iter().max_by(|a, b| {
        let av = a.get("version").and_then(|v| v.as_str()).unwrap_or("");
        let bv = b.get("version").and_then(|v| v.as_str()).unwrap_or("");
        version_key(av).cmp(&version_key(bv))
    }) else {
        return Err(ApiError::validation(format!(
            "BellSoft has no JRE {major} build for {} ({}/{} / {}-bit)",
            target.label, target.os, target.arch, target.bitness
        )));
    };
    let Some(download_url) = best.get("downloadUrl").and_then(|v| v.as_str()) else {
        return Err(ApiError::internal("BellSoft API response is missing downloadUrl"));
    };
    let filename = best.get("filename").and_then(|v| v.as_str()).unwrap_or("liberica-jre.tar.gz").to_string();
    let version = best.get("version").and_then(|v| v.as_str()).unwrap_or("?").to_string();
    let size = best.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    log_line(
        state,
        app_id,
        format!(
            "Downloading Liberica JRE {version} ({}{}) from BellSoft...",
            filename,
            if size > 0 { format!(", {} MB", size / 1_048_576) } else { String::new() }
        ),
    );
    let ext = if target.package_type == "zip" { "zip" } else { "tar.gz" };
    let archive_path = runtime_root.join(format!(".jre-{major}-{}.{}", random_id("dl"), ext));
    let extract_dir = runtime_root.join(format!(".jre-{major}-{}", random_id("ex")));
    let cleanup = |archive: &Path, extract: &Path| {
        let _ = fs::remove_file(archive);
        let _ = fs::remove_dir_all(extract);
    };
    if let Err(e) = urlfetch::fetch_url_to_file_public_https(download_url, &archive_path, MAX_JAVA_DOWNLOAD).await {
        cleanup(&archive_path, &extract_dir);
        return Err(ApiError::internal(format!("Java download failed: {}", e.message)));
    }
    log_line(state, app_id, "Extracting Java runtime...");
    let archive2 = archive_path.clone();
    let extract2 = extract_dir.clone();
    let format = target.format;
    let extracted = tokio::task::spawn_blocking(move || {
        let limits = ExtractLimits { max_total_bytes: 2 * 1024 * 1024 * 1024, max_files: 50_000 };
        archive::extract_archive(&archive2, &extract2, format, limits)
    })
    .await
    .map_err(|e| {
        cleanup(&archive_path, &extract_dir);
        ApiError::internal(format!("Java extraction task failed: {e}"))
    })?;
    if let Err(e) = extracted {
        cleanup(&archive_path, &extract_dir);
        return Err(ApiError::internal(format!("Java archive rejected: {e}")));
    }
    let java_in_extract = find_java(&extract_dir).ok_or_else(|| {
        cleanup(&archive_path, &extract_dir);
        ApiError::internal("downloaded Java archive did not contain a java executable")
    })?;
    let java_rel = java_in_extract.strip_prefix(&extract_dir).map(|p| p.to_path_buf()).unwrap_or_else(|_| PathBuf::from("bin/java"));
    if cache_dir.exists() {
        let _ = fs::remove_dir_all(&cache_dir);
    }
    if let Err(e) = fs::rename(&extract_dir, &cache_dir) {
        let _ = fs::remove_dir_all(&extract_dir);
        let _ = fs::remove_file(&archive_path);
        return Err(ApiError::internal(format!("cannot store Java runtime: {e}")));
    }
    let _ = fs::remove_file(&archive_path);
    let java = cache_dir.join(java_rel);
    if !java.is_file() {
        let _ = fs::remove_dir_all(&cache_dir);
        return Err(ApiError::internal("installed Java runtime is missing its java executable"));
    }
    platform::make_executable(&java).map_err(|e| ApiError::internal(format!("cannot mark Java executable: {e}")))?;
    let _ = state.db.game_append_log(app_id, &format!("Installed BellSoft Liberica JRE {version} at {}", java.display()));
    Ok(java)
}

async fn ensure_fabric_installer(state: &Arc<ServerState>, app_id: &str) -> Result<PathBuf, ApiError> {
    let list = get_json("https://meta.fabricmc.net/v2/versions/installer").await?;
    let Some(arr) = list.as_array() else { return Err(ApiError::internal("Fabric meta returned an invalid installer list")) };
    let pick = arr
        .iter()
        .find(|v| v.get("stable").and_then(|s| s.as_bool()).unwrap_or(false))
        .or_else(|| arr.first())
        .ok_or_else(|| ApiError::internal("Fabric meta returned no installer versions"))?;
    let version = pick.get("version").and_then(|v| v.as_str()).unwrap_or("latest");
    let url = pick.get("url").and_then(|v| v.as_str()).ok_or_else(|| ApiError::internal("Fabric installer URL missing"))?;
    let runtime_root = state.config.data_dir.join("game-runtime");
    fs::create_dir_all(&runtime_root).map_err(|e| ApiError::internal(format!("cannot create runtime folder: {e}")))?;
    let dest = runtime_root.join(format!("fabric-installer-{version}.jar"));
    if dest.is_file() && fs::metadata(&dest).map(|m| m.len() > 1024).unwrap_or(false) {
        return Ok(dest);
    }
    log_line(state, app_id, format!("Downloading Fabric installer {version}..."));
    let tmp = runtime_root.join(format!(".fabric-installer-{}.tmp", random_id("dl")));
    if let Err(e) = urlfetch::fetch_url_to_file_public_https(url, &tmp, 64 * 1024 * 1024).await {
        let _ = fs::remove_file(&tmp);
        return Err(ApiError::internal(format!("Fabric installer download failed: {}", e.message)));
    }
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        if !dest.is_file() {
            return Err(ApiError::internal(format!("cannot store Fabric installer: {e}")));
        }
    }
    Ok(dest)
}

fn write_initial_server_files(server_dir: &Path, game: &GameRecord, app: &AppRecord) -> Result<(), ApiError> {
    let eula = server_dir.join("eula.txt");
    fs::write(&eula, "# Accepted in Kriel when the server was created\neula=true\n").map_err(|e| ApiError::internal(format!("cannot write eula.txt: {e}")))?;
    let props_path = server_dir.join("server.properties");
    if !props_path.is_file() {
        let props = format!(
            "#Minecraft server properties\nmotd={}\nserver-ip=127.0.0.1\nserver-port={}\ngamemode=survival\ndifficulty=easy\nmax-players=20\nonline-mode=true\npvp=true\nenable-command-block=false\nview-distance=10\nsimulation-distance=10\nlevel-name=world\nallow-flight=false\nspawn-protection=0\nenable-rcon=false\n",
            game.motd.replace(['\n', '\r'], " "),
            app.internal_port
        );
        fs::write(&props_path, props).map_err(|e| ApiError::internal(format!("cannot write server.properties: {e}")))?;
    }
    Ok(())
}

async fn run_install(state: Arc<ServerState>, app_id: String, start_after: bool) {
    let started_dir = state.db.get_game(&app_id).ok().flatten().map(|g| g.server_dir);
    let res = install_inner(&state, &app_id, start_after).await;
    if let Err(e) = res {
        if state.db.get_app(&app_id).ok().flatten().is_none() {
            // The game server was deleted while the install task was running.
            if let Some(dir) = started_dir {
                remove_server_dir_if_allowed(&state, &dir);
            }
            return;
        }
        let msg = e.message.clone();
        log_line(&state, &app_id, format!("Install failed: {msg}"));
        let _ = state.db.game_set_install(&app_id, "failed", Some(&msg), None, None, None);
        state.audit("system", "game.install_failed", &app_id, &msg);
    }
}

fn remove_server_dir_if_allowed(state: &ServerState, server_dir: &str) {
    let allowed = allowed_game_roots(state);
    let allowed_canon: Vec<PathBuf> = allowed.iter().filter_map(|p| fs::canonicalize(p).ok()).collect();
    if let Ok(c) = fs::canonicalize(server_dir) {
        if allowed_canon.iter().any(|r| c != *r && c.starts_with(r)) {
            let _ = fs::remove_dir_all(&c);
        }
    }
}

async fn run_install_command(
    state: &Arc<ServerState>,
    app_id: &str,
    cmd: &mut tokio::process::Command,
    timeout_secs: u64,
    timeout_label: &str,
    spawn_label: &str,
) -> Result<std::process::Output, ApiError> {
    cmd.kill_on_drop(true);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let fut = cmd.output();
    tokio::pin!(fut);
    loop {
        if state.db.get_app(app_id)?.is_none() {
            drop(fut);
            return Err(ApiError::not_found("game server was deleted during install"));
        }
        if tokio::time::Instant::now() >= deadline {
            drop(fut);
            return Err(ApiError::internal(format!(
                "{timeout_label} timed out after {} minutes",
                timeout_secs / 60
            )));
        }
        tokio::select! {
            res = &mut fut => break match res {
                Ok(o) => Ok(o),
                Err(e) => Err(ApiError::internal(format!("could not run {spawn_label}: {e}"))),
            },
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
}

fn log_command_output(state: &ServerState, app_id: &str, prefix: &str, output: &std::process::Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stdout.lines().chain(stderr.lines()).map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let start = lines.len().saturating_sub(MAX_INSTALL_OUTPUT_LINES);
    for line in &lines[start..] {
        log_line(state, app_id, format!("  {prefix}: {line}"));
    }
}

fn exit_code_label(output: &std::process::Output) -> String {
    output.status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into())
}

fn command_output_tail(output: &std::process::Output, max_lines: usize) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    let joined = lines[start..].join(" | ");
    joined.chars().take(600).collect()
}

struct TempReleasesFile(PathBuf);

impl Drop for TempReleasesFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Gives the Easy Horizon launcher a fixed list of release tags so it does not have to
/// parse GitHub's releases API itself.
fn write_easy_horizon_releases_file(server_dir: &Path, release: &str) -> Result<TempReleasesFile, ApiError> {
    let path = server_dir.join(format!(".easy-horizon-releases-{}.txt", random_id("rel")));
    fs::write(&path, format!("{release}\n"))
        .map_err(|e| ApiError::internal(format!("cannot write Easy Horizon release list: {e}")))?;
    Ok(TempReleasesFile(path))
}

async fn download_easy_horizon_script(server_dir: &Path) -> Result<PathBuf, ApiError> {
    let script_path = server_dir.join(EASY_HORIZON_SCRIPT);
    let tmp = server_dir.join(format!(".{}-{}.tmp", EASY_HORIZON_SCRIPT, random_id("dl")));
    if let Err(e) = urlfetch::fetch_url_to_file_public_https(EASY_HORIZON_SCRIPT_URL, &tmp, EASY_HORIZON_SCRIPT_MAX).await {
        let _ = fs::remove_file(&tmp);
        return Err(ApiError::internal(format!("Easy Horizon launcher download failed: {}", e.message)));
    }
    if let Err(e) = fs::rename(&tmp, &script_path) {
        let _ = fs::remove_file(&tmp);
        return Err(ApiError::internal(format!("cannot store Easy Horizon launcher: {e}")));
    }
    platform::make_executable(&script_path).map_err(|e| ApiError::internal(format!("cannot make Easy Horizon launcher executable: {e}")))?;
    Ok(script_path)
}

async fn install_easy_horizon_inner(
    state: &Arc<ServerState>,
    app_id: &str,
    game: &GameRecord,
    app: &AppRecord,
    server_dir: &Path,
    start_after: bool,
) -> Result<(), ApiError> {
    if !easy_horizon_supported() {
        return Err(ApiError::validation(format!(
            "Easy Horizon Server currently runs on armv7 Linux only (this host is {}/{})",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
    }
    log_line(state, app_id, format!("Preparing Minecraft {} Easy Horizon Server (Rust, no Java)", game.mc_version));
    state.db.game_set_install(app_id, "installing", None, None, None, None)?;

    log_line(state, app_id, "Downloading Easy Horizon Server launcher...");
    let script_path = download_easy_horizon_script(server_dir).await?;
    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }

    log_line(
        state,
        app_id,
        format!(
            "Running Easy Horizon setup for Minecraft {} (downloads the release build, Minecraft client files and prepares the server)...",
            game.mc_version
        ),
    );
    let available = easy_horizon_versions(false).await?;
    let release = available
        .versions
        .iter()
        .find(|item| item.version == game.mc_version)
        .map(|item| item.latest_release.clone())
        .ok_or_else(|| {
            let list: Vec<&str> = available.versions.iter().map(|item| item.version.as_str()).collect();
            ApiError::validation(format!(
                "Easy Horizon Server has no release for Minecraft {}; available versions: {}",
                game.mc_version,
                list.join(", ")
            ))
        })?;
    let releases_file = write_easy_horizon_releases_file(server_dir, &release)?;
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg(&script_path)
        .arg("setup")
        .arg("--version")
        .arg(&game.mc_version)
        .arg("--name")
        .arg(EASY_HORIZON_SERVER_NAME)
        .arg("--accept-eula")
        .arg("--open")
        .arg("--port")
        .arg(app.internal_port.to_string())
        .env("EASY_HORIZON_RELEASES", &releases_file.0)
        .current_dir(server_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = run_install_command(
        state,
        app_id,
        &mut cmd,
        EASY_HORIZON_INSTALL_TIMEOUT_SECS,
        "Easy Horizon setup",
        "Easy Horizon setup with bash (install bash, curl, tar and sha256sum)",
    )
    .await?;
    log_command_output(state, app_id, "easy-horizon", &output);
    if !output.status.success() {
        let tail = command_output_tail(&output, 4);
        let msg = if tail.is_empty() {
            format!("Easy Horizon setup exited with {}", exit_code_label(&output))
        } else {
            format!("Easy Horizon setup exited with {}: {tail}", exit_code_label(&output))
        };
        return Err(ApiError::internal(msg));
    }
    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }
    let server_toml = easy_horizon_server_dir(server_dir).join("server.toml");
    if !server_toml.is_file() {
        return Err(ApiError::internal(format!(
            "Easy Horizon setup finished but {} was not created",
            server_toml.display()
        )));
    }
    set_easy_horizon_motd(server_dir, &game.motd).map_err(|e| ApiError::internal(format!("cannot update server.toml: {e}")))?;

    let (sha256, size) = sha256_file(&script_path).map_err(|e| ApiError::internal(format!("cannot hash Easy Horizon launcher: {e}")))?;
    let mtime = fs::metadata(&script_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let version = state.db.next_release_version(app_id)?;
    let release = ReleaseRecord {
        id: random_id("rel"),
        app_id: app_id.to_string(),
        version,
        source_type: SourceType::Path,
        executable_rel: None,
        executable_path: Some(script_path.display().to_string()),
        sha256,
        size: size as i64,
        mtime,
        note: Some(format!("Easy Horizon Server for Minecraft {} (auto-installed by Kriel)", game.mc_version)),
        created_at: now_ms(),
    };
    state.db.insert_release(&release)?;
    state.db.set_current_release(app_id, Some(&release.id))?;

    let mut updated_app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    updated_app.command = Some("bash".into());
    updated_app.args_template = build_easy_horizon_args();
    updated_app.working_dir = Some(server_dir.display().to_string());
    updated_app.start_timeout_secs = 300;
    updated_app.grace_secs = 120;
    state.db.update_app(&updated_app)?;

    let mut updated_game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    updated_game.loader = LOADER_EASY_HORIZON.into();
    updated_game.loader_version = None;
    updated_game.java_major = None;
    updated_game.java_path = None;
    updated_game.install_state = "ready".into();
    updated_game.install_error = None;
    updated_game.updated_at = now_ms();
    state.db.update_game(&updated_game)?;

    if state.db.get_app(app_id)?.is_none() || state.db.get_game(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }
    let rt = state.manager.ensure_runtime(&updated_app);
    state
        .manager
        .set_release_status(&rt, &release, AppState::Stopped, "installed; waiting to start", updated_app.internal_port);
    state.audit(
        "system",
        "game.installed",
        &updated_app.name,
        &format!("id={app_id} mc={} software=easy-horizon port={}", game.mc_version, updated_app.public_port),
    );
    if start_after {
        log_line(state, app_id, format!("Install complete. Starting server on port {}...", updated_app.public_port));
        match state.manager.start_app(app_id).await {
            Ok(()) => {
                log_line(state, app_id, format!("Server is online. Connect with Minecraft to port {}.", updated_app.public_port));
            }
            Err(e) => {
                log_line(state, app_id, format!("Server files are installed, but the first start failed: {}", e.message));
            }
        }
    } else {
        log_line(state, app_id, "Install complete. Server is stopped.");
    }
    Ok(())
}

async fn install_inner(state: &Arc<ServerState>, app_id: &str, start_after: bool) -> Result<(), ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let server_dir = PathBuf::from(&game.server_dir);
    fs::create_dir_all(&server_dir).map_err(|e| ApiError::internal(format!("cannot create server folder {}: {e}", server_dir.display())))?;
    if game.loader == LOADER_EASY_HORIZON {
        return install_easy_horizon_inner(state, app_id, &game, &app, &server_dir, start_after).await;
    }

    log_line(state, app_id, format!("Preparing Minecraft {} server ({})", game.mc_version, game.loader));
    let java_major = match mojang_java_major(&game.mc_version).await {
        Some(m) => {
            log_line(state, app_id, format!("Minecraft {} needs Java {m} (from Mojang version metadata)", game.mc_version));
            m
        }
        None => {
            let m = java_major_heuristic(&game.mc_version);
            log_line(state, app_id, format!("Could not read Mojang metadata; using Java {m} for Minecraft {}", game.mc_version));
            m
        }
    };
    let java_path = ensure_java(state, app_id, java_major).await?;
    state.db.game_set_install(app_id, "installing", None, Some(java_major), Some(&java_path.display().to_string()), None)?;

    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }
    let loader_version = match game.loader_version.clone().filter(|s| !s.is_empty()) {
        Some(v) => v,
        None => latest_loader_version(&game.mc_version).await?,
    };
    log_line(state, app_id, format!("Using Fabric loader {loader_version}"));
    let installer = ensure_fabric_installer(state, app_id).await?;
    write_initial_server_files(&server_dir, &game, &app)?;

    log_line(state, app_id, "Running Fabric installer (downloads the Minecraft server and libraries)...");
    let mut cmd = tokio::process::Command::new(&java_path);
    cmd.arg("-jar")
        .arg(&installer)
        .arg("server")
        .arg("-dir")
        .arg(&server_dir)
        .arg("-mcversion")
        .arg(&game.mc_version)
        .arg("-loader")
        .arg(&loader_version)
        .arg("-downloadMinecraft")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = run_install_command(
        state,
        app_id,
        &mut cmd,
        FABRIC_INSTALL_TIMEOUT_SECS,
        "Fabric installer",
        "Fabric installer",
    )
    .await?;
    log_command_output(state, app_id, "fabric", &output);
    if !output.status.success() {
        return Err(ApiError::internal(format!("Fabric installer exited with {}", exit_code_label(&output))));
    }
    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }
    let jar = server_dir.join("fabric-server-launch.jar");
    if !jar.is_file() {
        return Err(ApiError::internal("Fabric installer finished but fabric-server-launch.jar was not created"));
    }
    write_initial_server_files(&server_dir, &game, &app)?;

    let (sha256, size) = sha256_file(&jar).map_err(|e| ApiError::internal(format!("cannot hash Fabric launcher: {e}")))?;
    let mtime = fs::metadata(&jar).ok().and_then(|m| m.modified().ok()).and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    let version = state.db.next_release_version(app_id)?;
    let release = ReleaseRecord {
        id: random_id("rel"),
        app_id: app_id.to_string(),
        version,
        source_type: SourceType::Path,
        executable_rel: None,
        executable_path: Some(jar.display().to_string()),
        sha256,
        size: size as i64,
        mtime,
        note: Some(format!("Fabric {} for Minecraft {} (auto-installed by Kriel)", loader_version, game.mc_version)),
        created_at: now_ms(),
    };
    state.db.insert_release(&release)?;
    state.db.set_current_release(app_id, Some(&release.id))?;

    let mut updated_app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    updated_app.command = Some(java_path.display().to_string());
    updated_app.args_template = build_launch_args(game.memory_mb, game.xms_mb, &game.custom_args);
    updated_app.working_dir = Some(server_dir.display().to_string());
    updated_app.start_timeout_secs = 300;
    updated_app.grace_secs = 30;
    state.db.update_app(&updated_app)?;

    let mut updated_game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    updated_game.loader_version = Some(loader_version.clone());
    updated_game.java_major = Some(java_major);
    updated_game.java_path = Some(java_path.display().to_string());
    updated_game.install_state = "ready".into();
    updated_game.install_error = None;
    updated_game.updated_at = now_ms();
    state.db.update_game(&updated_game)?;

    if state.db.get_app(app_id)?.is_none() || state.db.get_game(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during install"));
    }
    let rt = state.manager.ensure_runtime(&updated_app);
    state
        .manager
        .set_release_status(&rt, &release, AppState::Stopped, "installed; waiting to start", updated_app.internal_port);
    state.audit("system", "game.installed", &updated_app.name, &format!("id={app_id} mc={} fabric={loader_version} java={java_major} port={}", game.mc_version, updated_app.public_port));
    if start_after {
        log_line(state, app_id, format!("Install complete. Starting server on port {}...", updated_app.public_port));
        match state.manager.start_app(app_id).await {
            Ok(()) => {
                log_line(state, app_id, format!("Server is online. Connect with Minecraft to port {}.", updated_app.public_port));
            }
            Err(e) => {
                log_line(state, app_id, format!("Server files are installed, but the first start failed: {}", e.message));
            }
        }
    } else {
        log_line(state, app_id, "Install complete. Server is stopped.");
    }
    Ok(())
}

pub fn summary_for(state: &ServerState, game: &GameRecord, app: &AppRecord) -> GameServerSummary {
    let mods_count = if game.loader == LOADER_EASY_HORIZON {
        crate::game_mods::count_installed(game)
    } else {
        state.db.game_mods_count(&game.app_id).unwrap_or(0) as usize
    };
    let app_summary = state.manager.app_summary(state, app);
    GameServerSummary {
        id: app.id.clone(),
        name: app.name.clone(),
        game: game.game.clone(),
        mc_version: game.mc_version.clone(),
        loader: game.loader.clone(),
        loader_version: game.loader_version.clone(),
        java_major: game.java_major,
        java_path: game.java_path.clone(),
        server_dir: game.server_dir.clone(),
        install_state: game.install_state.clone(),
        install_error: game.install_error.clone(),
        memory_mb: game.memory_mb,
        xms_mb: game.xms_mb,
        custom_args: game.custom_args.clone(),
        public_port: app.public_port,
        internal_port: app.internal_port,
        desired_state: app.desired_state,
        runtime: app_summary.runtime,
        memory_bytes: app_summary.memory_bytes,
        cpu_pct: app_summary.cpu_pct,
        mods_count,
        backup_enabled: game.backup_enabled,
        backup_interval_hours: game.backup_interval_hours,
        backup_count: game.backup_count,
        backup_root: game.backup_root.clone(),
        last_backup_at: game.last_backup_at,
        last_backup_error: game.last_backup_error.clone(),
        created_at: game.created_at,
        updated_at: game.updated_at,
    }
}

pub fn summary(state: &ServerState, app_id: &str) -> Result<GameServerSummary, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    Ok(summary_for(state, &game, &app))
}

pub fn detail(state: &ServerState, app_id: &str) -> Result<GameServerDetail, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    Ok(GameServerDetail {
        summary: summary_for(state, &game, &app),
        install_log: game.install_log.clone(),
        motd: game.motd.clone(),
        accept_eula: game.accept_eula,
        data_dir_env: "KRIEL_APP_DATA_DIR".into(),
        app: state.manager.app_detail(state, &app),
        horizon_update: horizon_update_status(app_id),
        horizon_release: if game.loader == LOADER_EASY_HORIZON {
            easy_horizon_installed_release(Path::new(&game.server_dir))
        } else {
            None
        },
    })
}

pub async fn start_horizon_update(
    state: &Arc<ServerState>,
    app_id: &str,
    actor: &str,
    target_version: Option<String>,
    target_release: Option<String>,
) -> Result<GameServerDetail, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    if game.loader != LOADER_EASY_HORIZON {
        return Err(ApiError::validation("Easy Horizon Server updates are only available for Easy Horizon servers"));
    }
    if game.install_state != "ready" {
        return Err(ApiError::validation("wait for the server installation to finish before updating"));
    }
    if horizon_update_status(app_id).map(|s| s.state == "running").unwrap_or(false) {
        return Err(ApiError::conflict("an Easy Horizon Server update is already running"));
    }
    // An update may follow a newly published release; read the release list fresh.
    clear_easy_horizon_versions_cache();
    let available = easy_horizon_versions(false).await?;
    let requested_version = target_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(validate_mc_version)
        .transpose()?;
    let requested_release = target_release
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string);
    let (target_version, release) = if let Some(release) = requested_release {
        let row = available
            .versions
            .iter()
            .find(|row| row.latest_release == release || row.releases.iter().any(|r| r == &release))
            .ok_or_else(|| ApiError::validation(format!("Easy Horizon Server has no published release {release}")))?;
        if let Some(v) = requested_version.as_deref() {
            if v != row.version {
                return Err(ApiError::validation(format!(
                    "Easy Horizon release {release} is for Minecraft {}, not {v}",
                    row.version
                )));
            }
        }
        (Some(row.version.clone()), release)
    } else {
        let target_mc = match requested_version.as_deref() {
            Some(v) => {
                if !available.versions.iter().any(|item| item.version == v) {
                    let list: Vec<&str> = available.versions.iter().map(|item| item.version.as_str()).collect();
                    return Err(ApiError::validation(format!(
                        "Easy Horizon Server has no release for Minecraft {v}; available versions: {}",
                        list.join(", ")
                    )));
                }
                v.to_string()
            }
            None => game.mc_version.clone(),
        };
        let row = available.versions.iter().find(|item| item.version == target_mc).ok_or_else(|| {
            let list: Vec<&str> = available.versions.iter().map(|item| item.version.as_str()).collect();
            ApiError::validation(format!(
                "Easy Horizon Server has no release for Minecraft {target_mc}; available versions: {}",
                list.join(", ")
            ))
        })?;
        (requested_version, row.latest_release.clone())
    };
    let changing_version = target_version.as_deref().map(|v| v != game.mc_version).unwrap_or(false);
    let effective_version = target_version.as_deref().unwrap_or(&game.mc_version);
    let now = now_ms();
    let start_message = if changing_version {
        format!("Updating Easy Horizon Server to Minecraft {effective_version} ({release})...")
    } else {
        format!("Updating Easy Horizon Server to {release}...")
    };
    set_horizon_update_status(
        app_id,
        HorizonUpdateStatus {
            state: "running".into(),
            message: Some(start_message),
            started_at: now,
            finished_at: None,
        },
    );
    let audit_detail = if changing_version {
        format!("id={app_id} from_minecraft={} to_minecraft={effective_version} release={release}", game.mc_version)
    } else {
        format!("id={app_id} minecraft={} release={release}", game.mc_version)
    };
    state.audit(actor, "game.horizon_update_started", &app.name, &audit_detail);
    let st = Arc::clone(state);
    let id = app_id.to_string();
    let actor_owned = actor.to_string();
    tokio::spawn(async move {
        run_horizon_update(st, id, actor_owned, target_version, release).await;
    });
    detail(state, app_id)
}

async fn run_horizon_update(
    state: Arc<ServerState>,
    app_id: String,
    actor: String,
    target_version: Option<String>,
    target_release: String,
) {
    let started_at = horizon_update_status(&app_id).map(|s| s.started_at).unwrap_or_else(now_ms);
    let result = run_horizon_update_inner(&state, &app_id, &actor, target_version, &target_release).await;
    let now = now_ms();
    let (state_name, message) = match result {
        Ok(msg) => {
            tracing::info!("[game {app_id}] {msg}");
            ("done", msg)
        }
        Err(e) => {
            tracing::warn!("[game {app_id}] Easy Horizon update failed: {}", e.message);
            ("failed", e.message)
        }
    };
    set_horizon_update_status(
        &app_id,
        HorizonUpdateStatus {
            state: state_name.into(),
            message: Some(message.clone()),
            started_at,
            finished_at: Some(now),
        },
    );
    if let Ok(Some(app)) = state.db.get_app(&app_id) {
        if state_name == "done" {
            state.audit(&actor, "game.horizon_updated", &app.name, &format!("id={app_id} {message}"));
        } else {
            state.audit(&actor, "game.horizon_update_failed", &app.name, &format!("id={app_id} {message}"));
        }
    }
}

fn restore_easy_horizon_version_file(path: &Path, original: &Option<Option<Vec<u8>>>) -> Result<(), ApiError> {
    match original {
        Some(Some(bytes)) => fs::write(path, bytes).map_err(|e| ApiError::internal(format!("cannot restore Easy Horizon version file: {e}"))),
        Some(None) => {
            let _ = fs::remove_file(path);
            Ok(())
        }
        None => Ok(()),
    }
}

async fn run_horizon_update_inner(
    state: &Arc<ServerState>,
    app_id: &str,
    actor: &str,
    target_version: Option<String>,
    target_release: &str,
) -> Result<String, ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let server_dir = PathBuf::from(&game.server_dir);
    let live = state.manager.runtime_status(app_id);
    let was_running = app.desired_state == DesiredState::Running
        || matches!(live.state, AppState::Starting | AppState::Running | AppState::Healthy | AppState::Unhealthy);
    if was_running {
        log_line(state, app_id, format!("Stopping {} automatically before the Easy Horizon update...", app.name));
        state.manager.stop_app(app_id).await?;
    }
    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during update"));
    }
    let target_label = target_version.as_deref().unwrap_or(&game.mc_version);
    let changing_version = target_version.as_deref().map(|v| v != game.mc_version).unwrap_or(false);
    let installed_release = easy_horizon_installed_release(&server_dir);
    let is_downgrade = easy_horizon_is_downgrade(
        &game.mc_version,
        installed_release.as_deref(),
        target_label,
        target_release,
    );
    if changing_version {
        log_line(
            state,
            app_id,
            format!(
                "{} Easy Horizon Server from Minecraft {} to {} ({target_release}; backs up worlds, installs the release and rebuilds game files)...",
                if is_downgrade { "Downgrading" } else { "Updating" },
                game.mc_version,
                target_label
            ),
        );
    } else if is_downgrade {
        log_line(
            state,
            app_id,
            format!(
                "Downgrading Easy Horizon Server from {} to {target_release} for Minecraft {} (backs up worlds, installs the release and rebuilds game files)...",
                installed_release.as_deref().unwrap_or("the installed release"),
                target_label
            ),
        );
    } else {
        log_line(
            state,
            app_id,
            format!(
                "Installing Easy Horizon Server {target_release} for Minecraft {} (downloads the release and rebuilds game files)...",
                target_label
            ),
        );
    }
    log_line(state, app_id, "Downloading Easy Horizon Server launcher...");
    let script = download_easy_horizon_script(&server_dir).await?;
    let releases_file = write_easy_horizon_releases_file(&server_dir, target_release)?;
    let version_file = easy_horizon_data_dir(&server_dir).join("minecraft-version");
    let mut original_version_file: Option<Option<Vec<u8>>> = None;
    if is_downgrade {
        let target = target_version.as_deref().unwrap_or(target_label);
        log_line(
            state,
            app_id,
            format!("Backing up worlds before downgrading to Minecraft {target} ({target_release})..."),
        );
        let backup = crate::game_backup::run(state.clone(), app_id, actor, false).await?;
        log_line(
            state,
            app_id,
            format!("Backup created in {} ({} files).", backup.dir, backup.files.len()),
        );
        original_version_file = Some(fs::read(&version_file).ok());
        if let Some(parent) = version_file.parent() {
            fs::create_dir_all(parent).map_err(|e| ApiError::internal(format!("cannot prepare Easy Horizon data folder: {e}")))?;
        }
        fs::write(&version_file, format!("{target}\n"))
            .map_err(|e| ApiError::internal(format!("cannot prepare Easy Horizon downgrade: {e}")))?;
    }
    let mut cmd = tokio::process::Command::new("bash");
    cmd.arg(&script)
        .arg("update")
        .arg("--name")
        .arg(EASY_HORIZON_SERVER_NAME)
        .arg("--accept-eula")
        .arg("--port")
        .arg(app.internal_port.to_string());
    if let Some(v) = target_version.as_deref() {
        cmd.arg("--version").arg(v);
    }
    cmd.env("EASY_HORIZON_RELEASES", &releases_file.0)
        .current_dir(&server_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = match run_install_command(
        state,
        app_id,
        &mut cmd,
        EASY_HORIZON_INSTALL_TIMEOUT_SECS,
        "Easy Horizon update",
        "Easy Horizon update with bash (install bash, curl, tar and sha256sum)",
    )
    .await
    {
        Ok(o) => o,
        Err(e) => {
            restore_easy_horizon_version_file(&version_file, &original_version_file)?;
            return Err(e);
        }
    };
    log_command_output(state, app_id, "easy-horizon-update", &output);
    if !output.status.success() {
        restore_easy_horizon_version_file(&version_file, &original_version_file)?;
        let tail = command_output_tail(&output, 4);
        let msg = if tail.is_empty() {
            format!("Easy Horizon update exited with {}", exit_code_label(&output))
        } else {
            format!("Easy Horizon update exited with {}: {tail}", exit_code_label(&output))
        };
        return Err(ApiError::internal(msg));
    }
    if state.db.get_app(app_id)?.is_none() {
        return Err(ApiError::not_found("game server was deleted during update"));
    }
    let version_file = easy_horizon_data_dir(&server_dir).join("minecraft-version");
    let installed_version = fs::read_to_string(&version_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| target_version.clone())
        .unwrap_or_else(|| game.mc_version.clone());
    let mut updated_app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let new_args = build_easy_horizon_args();
    let app_changed = updated_app.args_template != new_args || updated_app.command.as_deref() != Some("bash");
    if app_changed {
        updated_app.command = Some("bash".into());
        updated_app.args_template = new_args;
        updated_app.working_dir = Some(server_dir.display().to_string());
        state.db.update_app(&updated_app)?;
    }
    let mut updated_game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    if updated_game.mc_version != installed_version {
        updated_game.mc_version = installed_version.clone();
        updated_game.updated_at = now_ms();
        state.db.update_game(&updated_game)?;
    }
    let installed_tag = easy_horizon_installed_release(&server_dir).unwrap_or_else(|| target_release.to_string());
    if was_running {
        log_line(
            state,
            app_id,
            format!("Update complete for Minecraft {installed_version} ({installed_tag}). Restarting Easy Horizon Server..."),
        );
        match state.manager.start_app(app_id).await {
            Ok(()) => {
                let message = format!("Updated to {installed_tag} (Minecraft {installed_version}) and restarted Easy Horizon Server.");
                log_line(state, app_id, &message);
                Ok(message)
            }
            Err(e) => {
                let message = format!(
                    "Easy Horizon Server was updated to {installed_tag} (Minecraft {installed_version}), but could not start again: {}",
                    e.message
                );
                log_line(state, app_id, &message);
                Err(ApiError::internal(message))
            }
        }
    } else {
        let message = format!("Updated to {installed_tag} (Minecraft {installed_version}). Start the server to use the new build.");
        log_line(state, app_id, &message);
        Ok(message)
    }
}

pub fn list(state: &ServerState) -> Result<Vec<GameServerSummary>, ApiError> {
    let mut out = Vec::new();
    for game in state.db.list_games()? {
        if let Ok(Some(app)) = state.db.get_app(&game.app_id) {
            out.push(summary_for(state, &game, &app));
        }
    }
    Ok(out)
}

pub async fn create(state: &Arc<ServerState>, req: GameCreate, actor: &str) -> Result<GameServerDetail, ApiError> {
    let game_id = req.game.as_deref().unwrap_or(GAME_MINECRAFT).trim().to_ascii_lowercase();
    if game_id != GAME_MINECRAFT {
        return Err(ApiError::validation("only Minecraft is available right now"));
    }
    let name = validate_game_name(&req.name)?;
    let software = validate_server_software(req.loader.as_deref().unwrap_or(LOADER_FABRIC))?;
    let mc_version = validate_mc_version(&req.mc_version)?;
    let is_easy_horizon = software == LOADER_EASY_HORIZON;
    if is_easy_horizon {
        if !easy_horizon_supported() {
            return Err(ApiError::validation(format!(
                "Easy Horizon Server currently runs on armv7 Linux only (this host is {}/{})",
                std::env::consts::OS,
                std::env::consts::ARCH
            )));
        }
        let available = easy_horizon_versions(false).await?;
        if !available.versions.iter().any(|item| item.version == mc_version) {
            let list: Vec<&str> = available.versions.iter().map(|item| item.version.as_str()).collect();
            return Err(ApiError::validation(format!(
                "Easy Horizon Server has no release for Minecraft {mc_version}; available versions: {}",
                list.join(", ")
            )));
        }
    }
    if !req.accept_eula {
        return Err(ApiError::validation("you must accept the Minecraft End User License Agreement (EULA) to install a server"));
    }
    let memory_mb = req.memory_mb.unwrap_or(2048);
    if !(256..=262144).contains(&memory_mb) {
        return Err(ApiError::validation("memory_mb must be between 256 and 262144"));
    }
    let motd = req
        .motd
        .as_deref()
        .map(|s| s.trim().chars().filter(|c| !c.is_control()).take(120).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "A Minecraft Server".to_string());
    let root = resolve_game_root(state, req.root.as_deref())?;
    let server_dir = root.join(&name);
    let mut created_dir = false;
    if server_dir.exists() {
        if !server_dir.is_dir() {
            return Err(ApiError::conflict(format!("{} exists and is not a folder", server_dir.display())));
        }
        if fs::read_dir(&server_dir).map(|mut rd| rd.next().is_some()).unwrap_or(true) {
            return Err(ApiError::conflict(format!("server folder {} already exists and is not empty", server_dir.display())));
        }
    } else {
        fs::create_dir_all(&server_dir).map_err(|e| ApiError::validation(format!("cannot create server folder {}: {e}", server_dir.display())))?;
        created_dir = true;
    }
    let server_dir_canon = fs::canonicalize(&server_dir).map_err(|e| ApiError::validation(format!("server folder is not accessible: {e}")))?;
    if !server_dir_canon.starts_with(&root) {
        let _ = fs::remove_dir_all(&server_dir);
        return Err(ApiError::forbidden("server folder resolves outside the configured root"));
    }
    let app_input = AppCreate {
        name: name.clone(),
        public_port: req.public_port,
        internal_port: None,
        proxy_mode: Some(ProxyMode::Tcp),
        idle_sleep: Some(false),
        idle_timeout_secs: None,
        health_type: Some(HealthType::Tcp),
        health_path: None,
        health_interval_secs: Some(5),
        health_timeout_secs: Some(3),
        health_failure_threshold: Some(5),
        restart_policy: Some(RestartPolicy::Never),
        start_timeout_secs: Some(300),
        grace_secs: Some(if is_easy_horizon { 120 } else { 30 }),
        env_port_var: None,
        args_template: Some(String::new()),
        command: None,
        working_dir: Some(server_dir_canon.display().to_string()),
        data_dir: Some(server_dir_canon.display().to_string()),
        run_as_user: None,
        limits: None,
        website: None,
        env: Vec::new(),
    };
    let app = match apps::create_app_core_kind(state, app_input, actor, "game").await {
        Ok(a) => a,
        Err(e) => {
            if created_dir {
                let _ = fs::remove_dir_all(&server_dir_canon);
            }
            return Err(e);
        }
    };
    let _ = state.db.set_desired_state(&app.id, DesiredState::Stopped);
    let now = now_ms();
    let software_label = if is_easy_horizon { "Easy Horizon" } else { "Fabric" };
    let rec = GameRecord {
        app_id: app.id.clone(),
        game: game_id,
        mc_version: mc_version.clone(),
        loader: software.clone(),
        loader_version: None,
        java_major: None,
        java_path: None,
        server_dir: server_dir_canon.display().to_string(),
        install_state: "installing".into(),
        install_error: None,
        install_log: format!("Queued Minecraft {mc_version} {software_label} server install for '{}'...", app.name),
        memory_mb,
        xms_mb: default_xms_mb(memory_mb),
        custom_args: String::new(),
        motd,
        accept_eula: true,
        created_at: now,
        updated_at: now,
        backup_enabled: false,
        backup_interval_hours: 6,
        backup_count: 1,
        backup_root: None,
        last_backup_at: None,
        last_backup_error: None,
    };
    if let Err(e) = state.db.insert_game(&rec) {
        state.manager.remove_app_runtime(&app.id).await;
        let _ = state.db.delete_app(&app.id);
        if created_dir {
            let _ = fs::remove_dir_all(&server_dir_canon);
        }
        return Err(e.into());
    }
    state.audit(
        actor,
        "game.created",
        &app.name,
        &format!(
            "id={} minecraft={} software={} root={} port={} memory_mb={}",
            app.id,
            mc_version,
            software,
            root.display(),
            app.public_port,
            memory_mb
        ),
    );
    let st = state.clone();
    let id = app.id.clone();
    tokio::spawn(async move { run_install(st, id, true).await });
    detail(state, &app.id)
}

pub async fn update(state: &Arc<ServerState>, app_id: &str, upd: GameUpdate, actor: &str) -> Result<GameServerDetail, ApiError> {
    let mut game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let old_game = game.clone();
    let old_app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    let mut app = old_app.clone();

    let rename_to = match upd.name.as_deref() {
        Some(raw) => {
            let new_name = validate_game_name(raw)?;
            if new_name != old_app.name {
                if old_game.install_state != "ready" {
                    return Err(ApiError::validation("server must finish installing before renaming"));
                }
                let apps = state.db.list_apps()?;
                if apps.iter().any(|a| a.id != app_id && a.name.eq_ignore_ascii_case(&new_name)) {
                    return Err(ApiError::conflict(format!("a server named '{new_name}' already exists")));
                }
                Some(new_name)
            } else {
                None
            }
        }
        None => None,
    };

    let target_mc = match upd.mc_version.as_deref() {
        Some(v) => validate_mc_version(v)?,
        None => old_game.mc_version.clone(),
    };
    let mc_changed = target_mc != old_game.mc_version;
    let is_easy_horizon = old_game.loader == LOADER_EASY_HORIZON;
    let loader_requested = upd.loader_version.is_some();
    let requested_loader = upd.loader_version.as_deref().map(str::trim).unwrap_or("");
    let mut easy_horizon_target: Option<String> = None;
    if is_easy_horizon {
        if loader_requested && !requested_loader.is_empty() {
            return Err(ApiError::validation("Easy Horizon Server does not use a Fabric loader version"));
        }
        if mc_changed {
            if old_game.install_state != "ready" {
                return Err(ApiError::validation("server must finish installing before changing versions"));
            }
            if horizon_update_status(app_id).map(|s| s.state == "running").unwrap_or(false) {
                return Err(ApiError::conflict("an Easy Horizon Server update is already running"));
            }
            let available = easy_horizon_versions(false).await?;
            if !available.versions.iter().any(|item| item.version == target_mc) {
                let list: Vec<&str> = available.versions.iter().map(|item| item.version.as_str()).collect();
                return Err(ApiError::validation(format!(
                    "Easy Horizon Server has no release for Minecraft {target_mc}; available versions: {}",
                    list.join(", ")
                )));
            }
            easy_horizon_target = Some(target_mc.clone());
        }
    } else if loader_requested && !requested_loader.is_empty() {
        validate_loader_version(requested_loader)?;
    }
    let current_loader = old_game.loader_version.clone().unwrap_or_default();
    let mut version_change = !is_easy_horizon && (mc_changed || (loader_requested && requested_loader != current_loader));
    let mut target_loader: Option<String> = None;
    if version_change {
        if old_game.install_state != "ready" {
            return Err(ApiError::validation("server must finish installing before changing versions"));
        }
        let requested = if loader_requested && !requested_loader.is_empty() { Some(requested_loader) } else { None };
        let resolved = resolve_loader_version(&target_mc, requested).await?;
        if !mc_changed && resolved == current_loader {
            version_change = false;
        } else {
            target_loader = Some(resolved);
        }
    }
    let was_desired_running = old_app.desired_state == DesiredState::Running;

    let mut launch_changed = false;
    if let Some(m) = upd.memory_mb {
        if !(256..=262144).contains(&m) {
            return Err(ApiError::validation("memory_mb must be between 256 and 262144"));
        }
        game.memory_mb = m;
        launch_changed = true;
    }
    if let Some(x) = upd.xms_mb {
        if !(64..=262144).contains(&x) {
            return Err(ApiError::validation("xms_mb must be between 64 and 262144"));
        }
        game.xms_mb = x;
        launch_changed = true;
    }
    if game.xms_mb > game.memory_mb {
        return Err(ApiError::validation("initial memory (Xms) cannot be larger than memory (Xmx)"));
    }
    if let Some(args) = upd.custom_args.as_deref() {
        game.custom_args = validate_custom_args(args)?;
        launch_changed = true;
    }
    let fabric_launch = launch_changed && game.install_state == "ready" && !is_easy_horizon;
    if fabric_launch {
        app.args_template = build_launch_args(game.memory_mb, game.xms_mb, &game.custom_args);
    }
    let ports_requested = upd.public_port.is_some() || upd.internal_port.is_some();
    if ports_requested {
        let app_upd = AppUpdate {
            public_port: upd.public_port,
            internal_port: upd.internal_port,
            args_template: if fabric_launch { Some(app.args_template.clone()) } else { None },
            ..Default::default()
        };
        let new_app = crate::api::apps::validate_update(state, &old_app, &app_upd)?;
        let internal_changed = old_app.internal_port != new_app.internal_port;
        if internal_changed && !is_easy_horizon {
            update_properties_port(Path::new(&game.server_dir), new_app.internal_port);
        }
        state.db.update_app(&new_app)?;
        if let Err(e) = state.manager.apply_updated_app(state, &old_app, &new_app, internal_changed).await {
            if internal_changed && !is_easy_horizon {
                update_properties_port(Path::new(&game.server_dir), old_app.internal_port);
            }
            return Err(e);
        }
        app = new_app;
    } else if fabric_launch {
        state.db.update_app(&app)?;
    }
    if let Some(motd) = upd.motd {
        let cleaned: String = motd.trim().chars().filter(|c| !c.is_control()).take(120).collect();
        game.motd = if cleaned.is_empty() { "A Minecraft Server".to_string() } else { cleaned };
        if is_easy_horizon {
            set_easy_horizon_motd(Path::new(&game.server_dir), &game.motd)
                .map_err(|e| ApiError::internal(format!("cannot update server.toml: {e}")))?;
        } else {
            update_properties_motd(Path::new(&game.server_dir), &game.motd);
        }
    }
    let mut backup_changed = false;
    if let Some(enabled) = upd.backup_enabled {
        game.backup_enabled = enabled;
        backup_changed = true;
    }
    if let Some(hours) = upd.backup_interval_hours {
        if !(6..=12).contains(&hours) {
            return Err(ApiError::validation("backup interval must be between 6 and 12 hours"));
        }
        game.backup_interval_hours = hours;
        backup_changed = true;
    }
    if let Some(count) = upd.backup_count {
        if !(1..=3).contains(&count) {
            return Err(ApiError::validation("backup count must be 1, 2 or 3"));
        }
        game.backup_count = count;
        backup_changed = true;
    }
    if let Some(root) = upd.backup_root.as_deref() {
        let trimmed = root.trim();
        if trimmed.is_empty() {
            game.backup_root = None;
        } else {
            let canon = resolve_backup_root_choice(state, trimmed)?;
            game.backup_root = Some(canon.display().to_string());
        }
        backup_changed = true;
    }
    if let Some(new_name) = rename_to.as_deref() {
        let old_dir = PathBuf::from(&old_game.server_dir);
        let parent = old_dir
            .parent()
            .ok_or_else(|| ApiError::internal("server folder has no parent folder"))?
            .to_path_buf();
        let new_dir = parent.join(new_name);
        if new_dir.exists() {
            return Err(ApiError::conflict(format!("server folder {} already exists", new_dir.display())));
        }
        let parent_canon = fs::canonicalize(&parent).map_err(|e| ApiError::validation(format!("server root is not accessible: {e}")))?;
        let allowed: Vec<PathBuf> = allowed_game_roots(state).iter().filter_map(|p| fs::canonicalize(p).ok()).collect();
        if !allowed.iter().any(|r| parent_canon == *r || parent_canon.starts_with(r)) {
            return Err(ApiError::forbidden("server folder resolves outside the configured game roots"));
        }
        let was_running = old_app.desired_state == DesiredState::Running || state.manager.runtime_status(app_id).state.is_active();
        if was_running {
            state.manager.stop_app(app_id).await?;
        }
        if old_dir.exists() {
            fs::rename(&old_dir, &new_dir).map_err(|e| {
                ApiError::internal(format!(
                    "cannot rename server folder {} to {}: {e}",
                    old_dir.display(),
                    new_dir.display()
                ))
            })?;
        }
        let sep = std::path::MAIN_SEPARATOR;
        let old_prefix = format!("{}{sep}", old_dir.display().to_string().trim_end_matches(['/', '\\']));
        let new_prefix = format!("{}{sep}", new_dir.display().to_string().trim_end_matches(['/', '\\']));
        if let Err(e) = state.db.rewrite_release_paths(app_id, &old_prefix, &new_prefix) {
            let _ = fs::rename(&new_dir, &old_dir);
            return Err(e.into());
        }
        app.name = new_name.to_string();
        app.working_dir = Some(new_dir.display().to_string());
        app.data_dir = new_dir.display().to_string();
        app.updated_at = now_ms();
        game.server_dir = new_dir.display().to_string();
        game.updated_at = now_ms();
        if let Err(e) = state.db.update_app(&app) {
            let _ = state.db.rewrite_release_paths(app_id, &new_prefix, &old_prefix);
            let _ = fs::rename(&new_dir, &old_dir);
            return Err(e.into());
        }
        if let Err(e) = state.db.update_game(&game) {
            let mut restore_app = app.clone();
            restore_app.name = old_app.name.clone();
            restore_app.working_dir = old_app.working_dir.clone();
            restore_app.data_dir = old_app.data_dir.clone();
            let _ = state.db.update_app(&restore_app);
            let _ = state.db.rewrite_release_paths(app_id, &new_prefix, &old_prefix);
            let _ = fs::rename(&new_dir, &old_dir);
            return Err(e.into());
        }
        if let (Ok(old_bak), Ok(new_bak)) = (
            backup_dir_for(state, &old_app.name, game.backup_root.as_deref()),
            backup_dir_for(state, new_name, game.backup_root.as_deref()),
        ) {
            if old_bak != new_bak {
                let old_has = fs::read_dir(&old_bak).map(|mut rd| rd.next().is_some()).unwrap_or(false);
                let new_has = fs::read_dir(&new_bak).map(|mut rd| rd.next().is_some()).unwrap_or(false);
                if old_has && !new_has && fs::remove_dir(&new_bak).is_ok() {
                    if let Err(e) = fs::rename(&old_bak, &new_bak) {
                        tracing::warn!("could not move backup folder after rename: {e}");
                    }
                }
            }
        }
        state.audit(
            actor,
            "game.renamed",
            new_name,
            &format!("id={app_id} from={} to={new_name} dir={}", old_app.name, new_dir.display()),
        );
        if was_running && !version_change && easy_horizon_target.is_none() {
            if let Err(e) = state.manager.start_app(app_id).await {
                return Err(ApiError::internal(format!(
                    "Server renamed to {new_name}, but it could not be started again: {}",
                    e.message
                )));
            }
        }
    }
    if version_change {
        let resolved_loader = target_loader.clone().unwrap_or_default();
        state.manager.stop_app(app_id).await?;
        let old_mc = old_game.mc_version.clone();
        let old_loader = old_game.loader_version.clone().unwrap_or_default();
        game.mc_version = target_mc.clone();
        game.loader_version = target_loader.clone();
        game.install_state = "installing".into();
        game.install_error = None;
        game.install_log = format!("Queued Minecraft {} with Fabric {} for '{}'...", target_mc, resolved_loader, app.name);
        game.updated_at = now_ms();
        state.db.update_game(&game)?;
        state.audit(
            actor,
            "game.version_changed",
            &app.name,
            &format!(
                "id={app_id} from_mc={old_mc} from_fabric={old_loader} to_mc={target_mc} to_fabric={resolved_loader}"
            ),
        );
        let st = state.clone();
        let id = app_id.to_string();
        tokio::spawn(async move { run_install(st, id, was_desired_running).await });
    } else {
        state.db.update_game_settings(app_id, game.memory_mb, game.xms_mb, &game.motd, &game.custom_args)?;
        if backup_changed {
            state.db.update_game_backup_settings(app_id, game.backup_enabled, game.backup_interval_hours, game.backup_count, game.backup_root.as_deref())?;
        }
    }
    state.audit(
        actor,
        "game.updated",
        &app.name,
        &format!(
            "id={app_id} memory_mb={} backup_enabled={} backup_interval_hours={} backup_count={}",
            game.memory_mb, game.backup_enabled, game.backup_interval_hours, game.backup_count
        ),
    );
    if let Some(target) = easy_horizon_target {
        return start_horizon_update(state, app_id, actor, Some(target), None).await;
    }
    detail(state, app_id)
}

fn update_properties_port(server_dir: &Path, internal_port: u16) {
    let path = server_dir.join("server.properties");
    let Ok(text) = fs::read_to_string(&path) else { return };
    let mut out: Vec<String> = Vec::new();
    let mut found_port = false;
    let mut found_ip = false;
    for line in text.lines() {
        if line.starts_with("server-port=") {
            out.push(format!("server-port={internal_port}"));
            found_port = true;
        } else if line.starts_with("server-ip=") {
            out.push("server-ip=127.0.0.1".to_string());
            found_ip = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !found_port {
        out.push(format!("server-port={internal_port}"));
    }
    if !found_ip {
        out.push("server-ip=127.0.0.1".to_string());
    }
    let mut content = out.join("\n");
    content.push('\n');
    let _ = fs::write(path, content);
}

fn update_properties_motd(server_dir: &Path, motd: &str) {
    let path = server_dir.join("server.properties");
    let Ok(text) = fs::read_to_string(&path) else { return };
    let mut out: Vec<String> = Vec::new();
    let mut found = false;
    for line in text.lines() {
        if line.starts_with("motd=") {
            out.push(format!("motd={motd}"));
            found = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !found {
        out.push(format!("motd={motd}"));
    }
    let mut content = out.join("\n");
    content.push('\n');
    let _ = fs::write(path, content);
}

pub async fn delete(state: &Arc<ServerState>, app_id: &str, actor: &str) -> Result<(), ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    state.manager.remove_app_runtime(app_id).await;
    state.db.delete_app(app_id)?;
    clear_horizon_update_status(app_id);
    let releases = state.releases_dir().join(app_id);
    let _ = fs::remove_dir_all(&releases);
    // Only remove a folder inside one of the configured game roots.
    remove_server_dir_if_allowed(state, &game.server_dir);
    state.audit(actor, "game.deleted", &app.name, &format!("id={app_id} server_dir={} removed", game.server_dir));
    Ok(())
}

pub async fn send_console(state: &Arc<ServerState>, app_id: &str, command: &str) -> Result<(), ApiError> {
    state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let cmd = command.trim();
    if cmd.is_empty() {
        return Err(ApiError::validation("command must not be empty"));
    }
    if cmd.len() > 2000 || cmd.contains('\n') || cmd.contains('\r') {
        return Err(ApiError::validation("command must be a single line of at most 2000 characters"));
    }
    if cmd.eq_ignore_ascii_case("stop") {
        state.manager.stop_app(app_id).await?;
        return Ok(());
    }
    state.manager.send_console_line(app_id, cmd).await.map_err(|e| ApiError::validation(e))
}

/// Background loop that periodically updates mods for ready game servers when auto-update is on.
pub async fn auto_update_loop(state: Arc<ServerState>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(30 * 60));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await; // skip immediate tick at startup
    loop {
        ticker.tick().await;
        if *state.shutdown_tx.borrow() {
            break;
        }
        let games = state.db.list_games().unwrap_or_default();
        for g in games {
            if g.install_state != "ready" || g.loader != LOADER_FABRIC {
                continue;
            }
            match crate::game_mods::update_mods(&state, &g.app_id, None, true).await {
                Ok(resp) => {
                    if !resp.updated.is_empty() {
                        tracing::info!("auto-updated {} mod(s) for game {}", resp.updated.len(), g.app_id);
                    }
                }
                Err(e) => tracing::debug!("auto-update check for {} skipped: {}", g.app_id, e.message),
            }
        }
    }
}

/// Helper used by the files/module and API to fetch a game + app pair.
pub fn load_pair(state: &ServerState, app_id: &str) -> Result<(GameRecord, AppRecord), ApiError> {
    let game = state.db.get_game(app_id)?.ok_or_else(|| ApiError::not_found("game server not found"))?;
    let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("game server app not found"))?;
    Ok((game, app))
}

#[allow(dead_code)]
fn _unused_log_async(state: Arc<ServerState>, app_id: String, line: String) {
    log_async(state, app_id, line);
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_java_major_versions() {
        assert_eq!(parse_java_major("openjdk version \"25.0.4.1\" 2026-08-18"), Some(25));
        assert_eq!(parse_java_major("java version \"1.8.0_401\""), Some(8));
        assert_eq!(parse_java_major("openjdk version \"17.0.12\" 2024-07-16"), Some(17));
        assert_eq!(parse_java_major("garbage"), None);
    }

    #[test]
    fn heuristics_for_mc_java() {
        assert_eq!(java_major_heuristic("1.16.5"), 8);
        assert_eq!(java_major_heuristic("1.20.1"), 17);
        assert_eq!(java_major_heuristic("1.20.5"), 21);
        assert_eq!(java_major_heuristic("1.21.4"), 21);
        assert_eq!(java_major_heuristic("26.4.1"), 25);
    }

    #[test]
    fn validates_loader_version() {
        assert_eq!(validate_loader_version(" 0.16.10 ").unwrap(), "0.16.10");
        assert!(validate_loader_version("").is_err());
        assert!(validate_loader_version("0.16/bad").is_err());
    }

    #[test]
    fn validates_server_software() {
        assert_eq!(validate_server_software("").unwrap(), LOADER_FABRIC);
        assert_eq!(validate_server_software(" Fabric ").unwrap(), LOADER_FABRIC);
        assert_eq!(validate_server_software("easy-horizon").unwrap(), LOADER_EASY_HORIZON);
        assert!(validate_server_software("paper").is_err());
    }

    #[test]
    fn parses_easy_horizon_releases_and_picks_latest_patch() {
        let value = serde_json::json!([
            {"tag_name": "server@1.0.2", "draft": false},
            {"tag_name": "server@26.4.1-p2", "draft": false},
            {"tag_name": "server@26.4.1-p10", "draft": true},
            {"tag_name": "server@26.4.1-p9", "draft": false},
            {"tag_name": "server@27.0.0-p1", "draft": false},
            {"tag_name": "server@26.4.1-p1", "draft": false},
            {"tag_name": "other", "draft": false}
        ]);
        let parsed = parse_easy_horizon_releases(&value);
        assert_eq!(parsed.recommended.as_deref(), Some("27.0.0"));
        let versions: Vec<(&str, &str, &[String])> = parsed
            .versions
            .iter()
            .map(|v| (v.version.as_str(), v.latest_release.as_str(), v.releases.as_slice()))
            .collect();
        assert_eq!(versions.len(), 2);
        assert_eq!((versions[0].0, versions[0].1), ("27.0.0", "server@27.0.0-p1"));
        assert_eq!(versions[0].2, &["server@27.0.0-p1".to_string()]);
        assert_eq!((versions[1].0, versions[1].1), ("26.4.1", "server@26.4.1-p9"));
        assert_eq!(
            versions[1].2,
            &[
                "server@26.4.1-p9".to_string(),
                "server@26.4.1-p2".to_string(),
                "server@26.4.1-p1".to_string(),
                "server@1.0.2".to_string()
            ]
        );
        let legacy = parse_easy_horizon_releases(&serde_json::json!([
            {"tag_name": "server@1.0.1", "draft": false},
            {"tag_name": "server@26.4.1-p1", "draft": false}
        ]));
        assert_eq!(legacy.versions[0].latest_release, "server@26.4.1-p1");
        assert_eq!(
            legacy.versions[0].releases,
            vec!["server@26.4.1-p1".to_string(), "server@1.0.1".to_string()]
        );
    }

    #[test]
    fn detects_easy_horizon_version_and_patch_downgrades() {
        assert!(easy_horizon_is_downgrade("26.4.1", Some("server@26.4.1-p2"), "26.3.0", "server@26.3.0-p1"));
        assert!(!easy_horizon_is_downgrade("26.4.1", Some("server@26.4.1-p1"), "26.4.1", "server@26.4.1-p2"));
        assert!(easy_horizon_is_downgrade("26.4.1", Some("server@26.4.1-p2"), "26.4.1", "server@26.4.1-p1"));
        assert!(!easy_horizon_is_downgrade("26.4.1", None, "26.4.1", "server@26.4.1-p1"));
        assert!(!easy_horizon_is_downgrade("26.4.1", Some("server@26.4.1-p2"), "26.4.1", "server@26.4.1-p2"));
    }

    #[test]
    fn easy_horizon_data_dir_supports_legacy_and_new_layouts() {
        let root = std::env::temp_dir().join(format!("kriel-eh-{}", random_id("test")));
        fs::create_dir_all(&root).unwrap();
        assert_eq!(easy_horizon_data_dir(&root), root.join("easy-server-data"));
        fs::create_dir_all(root.join("horizon-server-data")).unwrap();
        assert_eq!(easy_horizon_data_dir(&root), root.join("horizon-server-data"));
        fs::create_dir_all(root.join("easy-server-data")).unwrap();
        assert_eq!(easy_horizon_data_dir(&root), root.join("easy-server-data"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn edits_easy_horizon_toml_values() {
        let text = "[server]\nport = 25565\nmotd = \"A Minecraft Server\"  # comment\n\n[world]\nname = \"world\"\n";
        let updated = toml_set_string(text, "server", "motd", "My \"quoted\" MOTD");
        assert!(updated.contains("motd = \"My \\\"quoted\\\" MOTD\""));
        assert!(updated.contains("port = 25565"));
        assert_eq!(toml_get_string(&updated, "server", "motd").as_deref(), Some("My \"quoted\" MOTD"));
        let renamed = toml_set_string(&updated, "world", "name", "castle");
        assert_eq!(toml_get_string(&renamed, "world", "name").as_deref(), Some("castle"));
        let added = toml_set_string("[server]\n", "engine", "low_memory", "true");
        assert!(added.contains("[engine]\nlow_memory = \"true\""));
    }
}
