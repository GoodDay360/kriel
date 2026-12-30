//! Kriel self-update from published GitHub releases: version check, verified download,
//! atomic binary replacement and graceful restart.
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::Value;

use crate::config::{AutoUpdateMode, Config};
use crate::error::ApiError;
use crate::models::{now_ms, UpdateInfo, UpdateInstallResponse};
use crate::state::AppState as ServerState;
use crate::urlfetch;

const RELEASES_LATEST_URL: &str = "https://api.github.com/repos/GoodDay360/kriel/releases/latest";
const RELEASES_PAGE_URL: &str = "https://github.com/GoodDay360/kriel/releases";
const MAX_JSON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SUMS_BYTES: u64 = 1024 * 1024;
const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;
const CACHE_OK_MS: i64 = 10 * 60 * 1000;
const CACHE_ERR_MS: i64 = 60 * 1000;

static CACHE: Mutex<Option<(i64, UpdateInfo)>> = Mutex::new(None);
static INSTALLING: AtomicBool = AtomicBool::new(false);
static RESTART_EXE: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(Clone, Debug)]
struct ReleaseAsset {
    name: String,
    url: String,
    size: Option<u64>,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
struct LatestRelease {
    version: String,
    html_url: String,
    published_at: Option<String>,
    body: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u64, u64, u64);

fn parse_version(raw: &str) -> Option<Version> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+']).next()?.trim();
    if core.is_empty() {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Version(major, minor, patch))
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn parse_release(data: &Value) -> Result<LatestRelease, String> {
    if data.get("draft").and_then(Value::as_bool) == Some(true) {
        return Err("GitHub returned a draft release".into());
    }
    let tag = data
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub release has no tag_name".to_string())?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if parse_version(&version).is_none() {
        return Err(format!("GitHub release tag '{tag}' is not a numeric version"));
    }
    let html_url = data
        .get("html_url")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(RELEASES_PAGE_URL)
        .to_string();
    let published_at = data.get("published_at").and_then(Value::as_str).map(str::to_string);
    let body: String = data
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .take(4000)
        .collect();
    let assets = data
        .get("assets")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let name = a.get("name").and_then(Value::as_str)?.trim().to_string();
                    let url = a.get("browser_download_url").and_then(Value::as_str)?.trim().to_string();
                    if name.is_empty() || url.is_empty() {
                        return None;
                    }
                    let size = a.get("size").and_then(Value::as_u64);
                    let digest = a.get("digest").and_then(Value::as_str).map(str::to_string);
                    Some(ReleaseAsset { name, url, size, digest })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(LatestRelease { version, html_url, published_at, body, assets })
}

fn parse_sha256sums(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(path) = parts.next() else { continue };
        let name = path.trim_start_matches('*').rsplit(['/', '\\']).next().unwrap_or(path);
        if name == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn target_asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("kriel-server-linux-amd64"),
        ("linux", "arm") => Some("kriel-server-linux-armv7"),
        _ => None,
    }
}

fn platform_install_note() -> String {
    format!(
        "Automatic install is only available for Linux amd64 and armv7 releases (this host is {}/{}). Download the release manually instead.",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn is_container() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::path::Path::new("/.dockerenv").exists() || std::path::Path::new("/run/.containerenv").exists() {
            return true;
        }
        if let Ok(cg) = fs::read_to_string("/proc/1/cgroup") {
            let lower = cg.to_ascii_lowercase();
            if lower.contains("docker") || lower.contains("kubepods") || lower.contains("containerd") || lower.contains("libpod") {
                return true;
            }
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

async fn fetch_latest_release() -> Result<LatestRelease, String> {
    let data = urlfetch::fetch_json_public_https(RELEASES_LATEST_URL, MAX_JSON_BYTES)
        .await
        .map_err(|e| e.message)?;
    parse_release(&data)
}

fn info_error(state: &ServerState, message: String) -> UpdateInfo {
    UpdateInfo {
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        latest_version: None,
        update_available: false,
        can_install: false,
        installing: INSTALLING.load(Ordering::SeqCst),
        asset_name: None,
        asset_size: None,
        release_url: None,
        published_at: None,
        release_notes: String::new(),
        checked_at: now_ms(),
        auto_update: state.config.auto_update.as_str().to_string(),
        install_note: None,
        error: Some(message),
    }
}

fn info_from_release(state: &ServerState, rel: &LatestRelease, current: &str) -> UpdateInfo {
    let update_available = is_newer(&rel.version, current);
    let asset = target_asset_name().and_then(|name| rel.assets.iter().find(|a| a.name == name));
    let container = is_container();
    let install_note = if !update_available {
        None
    } else if target_asset_name().is_none() {
        Some(platform_install_note())
    } else if container {
        Some("Kriel is running in a container; update the container image instead.".into())
    } else if asset.is_none() {
        Some(format!(
            "Release v{} has no {} asset.",
            rel.version,
            target_asset_name().unwrap_or("matching")
        ))
    } else {
        None
    };
    let can_install = update_available && asset.is_some() && !container && install_note.is_none();
    UpdateInfo {
        current_version: current.to_string(),
        latest_version: Some(rel.version.clone()),
        update_available,
        can_install,
        installing: INSTALLING.load(Ordering::SeqCst),
        asset_name: asset.map(|a| a.name.clone()),
        asset_size: asset.and_then(|a| a.size),
        release_url: Some(rel.html_url.clone()),
        published_at: rel.published_at.clone(),
        release_notes: rel.body.clone(),
        checked_at: now_ms(),
        auto_update: state.config.auto_update.as_str().to_string(),
        install_note,
        error: None,
    }
}

pub async fn status(state: &ServerState, force: bool) -> UpdateInfo {
    let now = now_ms();
    if !force {
        if let Ok(guard) = CACHE.lock() {
            if let Some((at, cached)) = guard.as_ref() {
                let ttl = if cached.error.is_some() { CACHE_ERR_MS } else { CACHE_OK_MS };
                if now - *at < ttl {
                    let mut out = cached.clone();
                    out.installing = INSTALLING.load(Ordering::SeqCst);
                    return out;
                }
            }
        }
    }
    let info = match fetch_latest_release().await {
        Ok(rel) => info_from_release(state, &rel, env!("CARGO_PKG_VERSION")),
        Err(e) => info_error(state, e),
    };
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((now_ms(), info.clone()));
    }
    info
}

struct TempFiles(Vec<PathBuf>);

impl TempFiles {
    fn track(&mut self, path: PathBuf) {
        self.0.push(path);
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

pub async fn install_latest(state: &Arc<ServerState>, actor: &str) -> Result<UpdateInstallResponse, ApiError> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err(ApiError::conflict("a Kriel update is already installing"));
    }
    let res = install_inner(state, actor).await;
    if res.is_err() {
        INSTALLING.store(false, Ordering::SeqCst);
    }
    res
}

async fn install_inner(state: &Arc<ServerState>, actor: &str) -> Result<UpdateInstallResponse, ApiError> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let rel = fetch_latest_release()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "update_check_failed", format!("could not check GitHub releases: {e}")))?;
    if !is_newer(&rel.version, &current) {
        return Err(ApiError::validation(format!(
            "Kriel {current} is already up to date (latest release is v{}).",
            rel.version
        )));
    }
    let Some(asset_name) = target_asset_name() else {
        return Err(ApiError::validation(platform_install_note()));
    };
    if is_container() {
        return Err(ApiError::validation("Kriel is running in a container; update the container image instead"));
    }
    let Some(asset) = rel.assets.iter().find(|a| a.name == asset_name).cloned() else {
        return Err(ApiError::validation(format!("release v{} has no {asset_name} asset", rel.version)));
    };

    let updates_dir = state.config.data_dir.join("updates");
    fs::create_dir_all(&updates_dir).map_err(|e| ApiError::internal(format!("cannot create updates folder: {e}")))?;
    let mut temps = TempFiles(Vec::new());
    let bin_tmp = updates_dir.join(format!(".download-{}", crate::crypto::random_id("upd")));
    temps.track(bin_tmp.clone());
    let sums_tmp = updates_dir.join(format!(".sums-{}", crate::crypto::random_id("upd")));
    temps.track(sums_tmp.clone());

    let expected = if let Some(sums_asset) = rel.assets.iter().find(|a| a.name == "SHA256SUMS") {
        urlfetch::fetch_url_to_file_public_https(&sums_asset.url, &sums_tmp, MAX_SUMS_BYTES)
            .await
            .map_err(|e| ApiError::internal(format!("SHA256SUMS download failed: {}", e.message)))?;
        let text = fs::read_to_string(&sums_tmp).map_err(|e| ApiError::internal(format!("cannot read SHA256SUMS: {e}")))?;
        parse_sha256sums(&text, &asset.name)
            .ok_or_else(|| ApiError::internal(format!("release SHA256SUMS has no entry for {}", asset.name)))?
    } else if let Some(digest) = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        digest.trim().to_ascii_lowercase()
    } else {
        return Err(ApiError::internal("release has no SHA256SUMS asset or SHA-256 digest; refusing to install"));
    };
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::internal("release checksum is not a valid SHA-256 hex digest"));
    }

    tracing::info!("downloading Kriel update v{} ({})", rel.version, asset.name);
    let fetched = urlfetch::fetch_url_to_file_public_https(&asset.url, &bin_tmp, MAX_UPDATE_BYTES)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, "update_download_failed", format!("update download failed: {}", e.message)))?;
    if fetched.bytes == 0 {
        return Err(ApiError::internal("downloaded update file is empty"));
    }
    let hash_path = bin_tmp.clone();
    let (sha, size) = tokio::task::spawn_blocking(move || crate::deploy::sha256_file(&hash_path))
        .await
        .map_err(|e| ApiError::internal(format!("update checksum task failed: {e}")))?
        .map_err(|e| ApiError::internal(format!("cannot hash update file: {e}")))?;
    if !sha.eq_ignore_ascii_case(&expected) {
        return Err(ApiError::internal(format!(
            "update checksum mismatch for {} (expected {expected}, got {sha})",
            asset.name
        )));
    }

    let exe = std::env::current_exe().map_err(|e| ApiError::internal(format!("cannot locate the running Kriel binary: {e}")))?;
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let parent = exe
        .parent()
        .ok_or_else(|| ApiError::internal("the running Kriel binary has no parent folder"))?
        .to_path_buf();
    let file_name = exe.file_name().and_then(|s| s.to_str()).unwrap_or("kriel").to_string();
    let backup = updates_dir.join("kriel-previous");
    let _ = fs::copy(&exe, &backup);
    let staged = parent.join(format!(".{file_name}.update.{}", crate::crypto::random_id("upd")));
    temps.track(staged.clone());

    let bin_tmp2 = bin_tmp.clone();
    let staged2 = staged.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        fs::copy(&bin_tmp2, &staged2).map_err(|e| format!("cannot stage update beside {}: {e}", staged2.display()))?;
        crate::platform::make_executable(&staged2).map_err(|e| format!("cannot make update executable: {e}"))?;
        let _ = crate::platform::set_mode(&staged2, 0o755);
        Ok(())
    })
    .await
    .map_err(|e| ApiError::internal(format!("update staging task failed: {e}")))?
    .map_err(ApiError::internal)?;

    let exe2 = exe.clone();
    let staged3 = staged.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        fs::rename(&staged3, &exe2).map_err(|e| {
            format!(
                "cannot replace {} with the update: {e} (check that the Kriel binary folder is writable by the Kriel user)",
                exe2.display()
            )
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("update replace task failed: {e}")))?
    .map_err(ApiError::internal)?;

    if let Ok(mut guard) = RESTART_EXE.lock() {
        *guard = Some(exe);
    }
    state.audit(
        actor,
        "system.update_installed",
        &rel.version,
        &format!("from={current} to={} asset={} size={size}", rel.version, asset.name),
    );
    let message = format!(
        "Installed Kriel {}. Kriel is restarting now; apps and game servers stop briefly and come back up after the restart.",
        rel.version
    );
    let st = Arc::clone(state);
    let target_version = rel.version.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(750)).await;
        tracing::info!("restarting Kriel to apply update {target_version}");
        st.request_restart();
    });
    Ok(UpdateInstallResponse { from_version: current, to_version: rel.version, message })
}

pub async fn auto_update_loop(state: Arc<ServerState>) {
    if state.config.auto_update == AutoUpdateMode::Off {
        return;
    }
    let mut ticker = tokio::time::interval(state.config.update_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        if *state.shutdown_tx.borrow() {
            break;
        }
        let info = status(&state, true).await;
        if let Some(err) = &info.error {
            tracing::debug!("Kriel update check failed: {err}");
            continue;
        }
        if !info.update_available {
            continue;
        }
        tracing::info!(
            "Kriel {} is available (running {})",
            info.latest_version.as_deref().unwrap_or("?"),
            info.current_version
        );
        if state.config.auto_update == AutoUpdateMode::Apply && info.can_install && !info.installing {
            let game_installing = state
                .db
                .list_games()
                .map(|games| games.iter().any(|g| g.install_state == "installing" || g.install_state == "pending"))
                .unwrap_or(false);
            if game_installing {
                tracing::info!("skipping automatic Kriel update while a game server is installing");
                continue;
            }
            match install_latest(&state, "system").await {
                Ok(resp) => tracing::info!("{}", resp.message),
                Err(e) => tracing::warn!("automatic Kriel update failed: {}", e.message),
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn under_systemd() -> bool {
    std::env::var_os("INVOCATION_ID").is_some() || std::env::var_os("JOURNAL_STREAM").is_some()
}

/// Continue the restart after `server::run_server` stopped apps and proxies.
pub fn exit_for_restart(config: &Config) -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    {
        if under_systemd() {
            tracing::info!("exiting with code 75 so systemd restarts Kriel with the updated binary");
            return std::process::ExitCode::from(75);
        }
        let exe = RESTART_EXE
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .or_else(|| std::env::current_exe().ok());
        let Some(exe) = exe else {
            eprintln!("error: update installed but Kriel could not locate its executable to restart");
            return std::process::ExitCode::from(1);
        };
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(std::env::args_os().skip(1));
        cmd.stdin(std::process::Stdio::null());
        let log_path = config.data_dir.join("logs").join("kriel.log");
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let log = fs::OpenOptions::new().create(true).append(true).open(&log_path).ok();
        if let Some(file) = log {
            match file.try_clone() {
                Ok(err_file) => {
                    cmd.stdout(file);
                    cmd.stderr(err_file);
                }
                Err(_) => {
                    cmd.stdout(std::process::Stdio::null());
                    cmd.stderr(std::process::Stdio::null());
                }
            }
        } else {
            cmd.stdout(std::process::Stdio::null());
            cmd.stderr(std::process::Stdio::null());
        }
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(_) => {
                tracing::info!("restarted Kriel with the updated binary");
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: update installed but Kriel could not restart: {e}");
                std::process::ExitCode::from(1)
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        std::process::ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_versions() {
        assert_eq!(parse_version("v0.2.17"), Some(Version(0, 2, 17)));
        assert_eq!(parse_version("1.2"), Some(Version(1, 2, 0)));
        assert!(parse_version("nightly").is_none());
        assert!(is_newer("0.2.18", "0.2.17"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.2.17", "0.2.17"));
        assert!(!is_newer("0.2.16", "0.2.17"));
    }

    #[test]
    fn parses_checksums() {
        let text = "\
deadbeef  dist/kriel-server-linux-amd64
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef *kriel-server-linux-armv7
";
        assert_eq!(
            parse_sha256sums(text, "kriel-server-linux-armv7").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert_eq!(parse_sha256sums(text, "missing"), None);
    }

    #[test]
    fn parses_github_release() {
        let data = json!({
            "tag_name": "v0.2.18",
            "html_url": "https://github.com/GoodDay360/kriel/releases/tag/v0.2.18",
            "published_at": "2026-12-30T12:00:00Z",
            "body": "notes",
            "draft": false,
            "assets": [
                {"name": "kriel-server-linux-amd64", "browser_download_url": "https://example.com/amd64", "size": 123, "digest": "sha256:abc"},
                {"name": "SHA256SUMS", "browser_download_url": "https://example.com/SHA256SUMS", "size": 100}
            ]
        });
        let rel = parse_release(&data).unwrap();
        assert_eq!(rel.version, "0.2.18");
        assert_eq!(rel.assets.len(), 2);
        assert_eq!(rel.assets[0].size, Some(123));
        assert_eq!(rel.assets[0].digest.as_deref(), Some("sha256:abc"));
    }
}
