use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::platform;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnvVarSetting {
    pub key: String,
    pub value: String,
    pub secret: bool,
    pub masked: bool,
    pub description: String,
}

pub struct EnvVarDesc {
    pub key: &'static str,
    pub description: &'static str,
    pub secret: bool,
}

/// The single list of backend environment variables. `backend/.env.template` must contain
/// exactly these keys; a unit test enforces the template stays in sync.
pub const ENV_VARS: &[EnvVarDesc] = &[
    EnvVarDesc { key: "KRIEL_SERVER_HOST", description: "IP address the dashboard/API listens on (127.0.0.1 = local only, 0.0.0.0 = all interfaces).", secret: false },
    EnvVarDesc { key: "KRIEL_SERVER_PORT", description: "Port the dashboard/API listens on.", secret: false },
    EnvVarDesc { key: "KRIEL_DATA_DIR", description: "Folder for SQLite, releases, app data folders and logs. Empty = platform default.", secret: false },
    EnvVarDesc { key: "KRIEL_SECRET_KEY", description: "Master key encrypting secret app env vars at rest. Empty on first run generates and stores one.", secret: true },
    EnvVarDesc { key: "KRIEL_PUBLIC_PORT_RANGE", description: "Public app port range (inclusive), e.g. 4000-4099. Open this range in the firewall once.", secret: false },
    EnvVarDesc { key: "KRIEL_INTERNAL_PORT_RANGE", description: "Internal 127.0.0.1 app port range; must not overlap the public range.", secret: false },
    EnvVarDesc { key: "KRIEL_ALLOWED_ROOTS", description: "Comma-separated folders the file browser may open and the allowed roots for Game Service server folders (<root>/<server-name>/). Empty = defaults (data dir, /opt, /srv, /usr/local/bin; game servers under KRIEL_DATA_DIR/game-servers).", secret: false },
    EnvVarDesc { key: "KRIEL_CORS_ORIGINS", description: "Comma-separated exact frontend origins for separate frontend/backend mode. No wildcards.", secret: false },
    EnvVarDesc { key: "KRIEL_SERVE_FRONTEND", description: "Serve the frontend embedded in the binary. Set false when hosting frontend/dist separately.", secret: false },
    EnvVarDesc { key: "KRIEL_COOKIE_SECURE", description: "Session cookie Secure flag. Empty = automatic (true when KRIEL_CORS_ORIGINS is set).", secret: false },
    EnvVarDesc { key: "KRIEL_COOKIE_SAMESITE", description: "Session cookie SameSite (Lax, Strict, None). Empty = automatic (None with CORS origins, else Lax).", secret: false },
    EnvVarDesc { key: "KRIEL_MAX_UPLOAD_SIZE", description: "Maximum upload size in bytes (KB/MB/GB/KiB/MiB/GiB suffixes accepted).", secret: false },
    EnvVarDesc { key: "KRIEL_KEEP_RELEASES", description: "Number of releases kept per app. The active release is never pruned.", secret: false },
    EnvVarDesc { key: "KRIEL_METRICS_RETENTION", description: "How long metrics are kept before deletion, e.g. 7d.", secret: false },
    EnvVarDesc { key: "KRIEL_LOG_RETENTION", description: "How long state events, audit log and deploy logs are kept, e.g. 7d.", secret: false },
    EnvVarDesc { key: "KRIEL_LOG_LEVEL", description: "Backend tracing level: trace, debug, info, warn or error.", secret: false },
    EnvVarDesc { key: "KRIEL_AUTO_UPDATE", description: "Self-update mode: off, check (show update notice) or apply (download, install and restart automatically).", secret: false },
    EnvVarDesc { key: "KRIEL_UPDATE_INTERVAL", description: "How often Kriel checks GitHub releases for a newer version, e.g. 6h, 1d or 30m.", secret: false },
    EnvVarDesc { key: "KRIEL_ADMIN_USER", description: "Admin username used only when creating the account on first run.", secret: false },
    EnvVarDesc { key: "KRIEL_ADMIN_PASSWORD", description: "Admin password used only when creating the account on first run, then ignored (remove it).", secret: true },
];

pub const DEFAULT_PUBLIC_RANGE: &str = "4000-4099";
pub const DEFAULT_INTERNAL_RANGE: &str = "20000-29999";
pub const DEFAULT_MAX_UPLOAD: &str = "500MB";
pub const DEFAULT_KEEP_RELEASES: u32 = 5;
pub const DEFAULT_METRICS_RETENTION: &str = "7d";
pub const DEFAULT_LOG_RETENTION: &str = "7d";
pub const DEFAULT_ADMIN_USER: &str = "admin";
pub const DEFAULT_SERVER_HOST: &str = "127.0.0.1";
pub const DEFAULT_SERVER_PORT: u16 = 8080;
pub const DEFAULT_COOKIE_SECURE: &str = "auto";
pub const DEFAULT_COOKIE_SAMESITE: &str = "auto";
pub const DEFAULT_LOG_LEVEL: &str = "info";
pub const DEFAULT_AUTO_UPDATE: &str = "check";
pub const DEFAULT_UPDATE_INTERVAL: &str = "6h";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoUpdateMode {
    Off,
    Check,
    Apply,
}

impl AutoUpdateMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            AutoUpdateMode::Off => "off",
            AutoUpdateMode::Check => "check",
            AutoUpdateMode::Apply => "apply",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Lax,
    Strict,
    None,
}

impl SameSite {
    pub fn as_str(&self) -> &'static str {
        match self {
            SameSite::Lax => "Lax",
            SameSite::Strict => "Strict",
            SameSite::None => "None",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub server_host: IpAddr,
    pub server_port: u16,
    pub data_dir: PathBuf,
    pub secret_key: Option<String>,
    pub secret_key_from_env: bool,
    pub public_port_range: (u16, u16),
    pub internal_port_range: (u16, u16),
    pub allowed_roots: Vec<PathBuf>,
    pub allowed_roots_explicit: bool,
    pub cors_origins: Vec<String>,
    pub serve_frontend: bool,
    pub cookie_secure: bool,
    pub cookie_samesite: SameSite,
    pub max_upload_size: u64,
    pub keep_releases: u32,
    pub metrics_retention: Duration,
    pub log_retention: Duration,
    pub log_level: String,
    pub auto_update: AutoUpdateMode,
    pub update_interval: Duration,
    pub admin_user: String,
    pub admin_password: Option<String>,
    pub env_file_path: PathBuf,
    pub env_file_exists: bool,
    pub env_file_explicit: bool,
}

#[derive(Debug)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for ConfigError {}

fn err(msg: impl Into<String>) -> ConfigError {
    ConfigError(msg.into())
}

fn raw(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

fn trimmed(key: &str) -> Option<String> {
    raw(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Read a value for a variable. Kept as a helper so the template-sync test can see every
/// variable is routed through `ENV_VARS`.
fn get(key: &str) -> Option<String> {
    debug_assert!(ENV_VARS.iter().any(|d| d.key == key), "undeclared env var {key}");
    trimmed(key)
}

impl Config {
    /// Resolve which `.env` file to use. Explicit `--env-file` / `KRIEL_ENV_FILE` must exist.
    pub fn resolve_env_file(explicit: Option<&Path>) -> (PathBuf, bool) {
        if let Some(p) = explicit {
            return (p.to_path_buf(), true);
        }
        if let Some(p) = raw("KRIEL_ENV_FILE").filter(|p| !p.trim().is_empty()) {
            return (PathBuf::from(p), true);
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        if cfg!(debug_assertions) {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            for cand in [cwd.join("backend").join(".env"), cwd.join(".env")] {
                if cand.is_file() {
                    return (cand, false);
                }
            }
            return (cwd.join("backend").join(".env"), false);
        }
        (exe_dir.join(".env"), false)
    }

    pub fn load(explicit_env_file: Option<&Path>) -> Result<Self, ConfigError> {
        let (env_file_path, env_file_explicit) = Self::resolve_env_file(explicit_env_file);
        if env_file_explicit && !env_file_path.is_file() {
            return Err(err(format!(
                "env file {} does not exist (from --env-file or KRIEL_ENV_FILE)",
                env_file_path.display()
            )));
        }
        let env_file_exists = env_file_path.is_file();
        if env_file_exists {
            // Real environment variables already set take precedence over the file.
            dotenvy::from_path(&env_file_path)
                .map_err(|e| err(format!("failed to read {}: {e}", env_file_path.display())))?;
        }

        if raw("KRIEL_DASHBOARD_ADDR").map(|v| !v.trim().is_empty()).unwrap_or(false) {
            return Err(err(
                "KRIEL_DASHBOARD_ADDR was replaced by two simpler settings: set KRIEL_SERVER_HOST=127.0.0.1 and KRIEL_SERVER_PORT=8080 (and remove KRIEL_DASHBOARD_ADDR)",
            ));
        }
        let host_str = get("KRIEL_SERVER_HOST").unwrap_or_else(|| DEFAULT_SERVER_HOST.to_string());
        let server_host: IpAddr = if host_str.eq_ignore_ascii_case("localhost") {
            IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        } else {
            host_str.parse().map_err(|_| {
                err(format!(
                    "invalid KRIEL_SERVER_HOST='{host_str}': expected an IP address such as 127.0.0.1, 0.0.0.0 or :: (or localhost)"
                ))
            })?
        };
        let port_str = get("KRIEL_SERVER_PORT").unwrap_or_else(|| DEFAULT_SERVER_PORT.to_string());
        let server_port: u16 = port_str
            .parse()
            .map_err(|_| err(format!("invalid KRIEL_SERVER_PORT='{port_str}': expected a port number 1-65535")))?;
        if server_port == 0 {
            return Err(err(format!("invalid KRIEL_SERVER_PORT='{port_str}': expected a port number 1-65535")));
        }

        let data_dir_str = get("KRIEL_DATA_DIR");
        let data_dir = match data_dir_str {
            Some(p) => {
                let pb = PathBuf::from(&p);
                if !pb.is_absolute() {
                    std::env::current_dir().map_err(|e| err(format!("cannot resolve KRIEL_DATA_DIR: {e}")))?.join(pb)
                } else {
                    pb
                }
            }
            None => platform::default_data_dir(),
        };

        let secret_key = get("KRIEL_SECRET_KEY");
        if let Some(k) = &secret_key {
            if k.len() < 16 {
                return Err(err("invalid KRIEL_SECRET_KEY: must be at least 16 characters (leave empty to auto-generate)"));
            }
        }

        let public_str = get("KRIEL_PUBLIC_PORT_RANGE").unwrap_or_else(|| DEFAULT_PUBLIC_RANGE.to_string());
        let public_port_range = parse_port_range("KRIEL_PUBLIC_PORT_RANGE", &public_str)?;
        let internal_str = get("KRIEL_INTERNAL_PORT_RANGE").unwrap_or_else(|| DEFAULT_INTERNAL_RANGE.to_string());
        let internal_port_range = parse_port_range("KRIEL_INTERNAL_PORT_RANGE", &internal_str)?;
        if public_port_range.0 <= internal_port_range.1 && internal_port_range.0 <= public_port_range.1 {
            return Err(err(format!(
                "invalid KRIEL_INTERNAL_PORT_RANGE='{internal_str}': overlaps KRIEL_PUBLIC_PORT_RANGE='{public_str}'"
            )));
        }

        let (allowed_roots, allowed_roots_explicit) = match get("KRIEL_ALLOWED_ROOTS") {
            Some(s) => {
                let v: Vec<PathBuf> = s.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).map(PathBuf::from).collect();
                if v.is_empty() {
                    (default_allowed_roots(&data_dir), false)
                } else {
                    (v, true)
                }
            }
            None => (default_allowed_roots(&data_dir), false),
        };

        let cors_origins = match get("KRIEL_CORS_ORIGINS") {
            Some(s) => {
                let mut out = Vec::new();
                for origin in s.split(',').map(|o| o.trim()).filter(|o| !o.is_empty()) {
                    validate_origin(origin)?;
                    if !out.iter().any(|o: &String| o == origin) {
                        out.push(origin.to_string());
                    }
                }
                out
            }
            None => Vec::new(),
        };

        let serve_frontend = parse_bool("KRIEL_SERVE_FRONTEND", get("KRIEL_SERVE_FRONTEND").as_deref(), true)?;
        let explicit_secure = match get("KRIEL_COOKIE_SECURE") {
            Some(s) => Some(parse_bool("KRIEL_COOKIE_SECURE", Some(&s), false)?),
            None => None,
        };
        let explicit_samesite = match get("KRIEL_COOKIE_SAMESITE") {
            Some(s) => Some(parse_samesite("KRIEL_COOKIE_SAMESITE", &s)?),
            None => None,
        };
        let cross_origin = !cors_origins.is_empty();
        let cookie_secure = explicit_secure.unwrap_or(cross_origin);
        let cookie_samesite = explicit_samesite.unwrap_or(if cross_origin { SameSite::None } else { SameSite::Lax });
        if cookie_samesite == SameSite::None && !cookie_secure {
            return Err(err(
                "invalid cookie configuration: KRIEL_COOKIE_SAMESITE=None requires KRIEL_COOKIE_SECURE=true (browsers reject SameSite=None without Secure)",
            ));
        }
        if cross_origin && (cookie_samesite != SameSite::None || !cookie_secure) {
            return Err(err(format!(
                "invalid cookie configuration: KRIEL_CORS_ORIGINS is set, so cross-origin sessions need KRIEL_COOKIE_SAMESITE=None and KRIEL_COOKIE_SECURE=true (currently SameSite={}, Secure={})",
                cookie_samesite.as_str(),
                cookie_secure
            )));
        }

        let max_upload_str = get("KRIEL_MAX_UPLOAD_SIZE").unwrap_or_else(|| DEFAULT_MAX_UPLOAD.to_string());
        let max_upload_size = parse_size("KRIEL_MAX_UPLOAD_SIZE", &max_upload_str)?;
        if max_upload_size < 1024 {
            return Err(err("invalid KRIEL_MAX_UPLOAD_SIZE: must be at least 1KB"));
        }

        let keep_str = get("KRIEL_KEEP_RELEASES").unwrap_or_else(|| DEFAULT_KEEP_RELEASES.to_string());
        let keep_releases: u32 = keep_str
            .parse()
            .map_err(|_| err(format!("invalid KRIEL_KEEP_RELEASES='{keep_str}': expected an integer 1-100")))?;
        if !(1..=100).contains(&keep_releases) {
            return Err(err(format!("invalid KRIEL_KEEP_RELEASES='{keep_str}': expected 1-100")));
        }

        let metrics_ret_str = get("KRIEL_METRICS_RETENTION").unwrap_or_else(|| DEFAULT_METRICS_RETENTION.to_string());
        let metrics_retention = parse_duration("KRIEL_METRICS_RETENTION", &metrics_ret_str)?;
        let log_ret_str = get("KRIEL_LOG_RETENTION").unwrap_or_else(|| DEFAULT_LOG_RETENTION.to_string());
        let log_retention = parse_duration("KRIEL_LOG_RETENTION", &log_ret_str)?;

        let log_level = get("KRIEL_LOG_LEVEL").unwrap_or_else(|| DEFAULT_LOG_LEVEL.to_string()).to_ascii_lowercase();
        if !["trace", "debug", "info", "warn", "error"].contains(&log_level.as_str()) {
            return Err(err(format!("invalid KRIEL_LOG_LEVEL='{log_level}': expected trace, debug, info, warn or error")));
        }

        let auto_update_str = get("KRIEL_AUTO_UPDATE").unwrap_or_else(|| DEFAULT_AUTO_UPDATE.to_string()).to_ascii_lowercase();
        let auto_update = match auto_update_str.as_str() {
            "off" | "false" | "no" | "0" => AutoUpdateMode::Off,
            "check" | "notify" | "true" | "yes" | "1" => AutoUpdateMode::Check,
            "apply" | "auto" => AutoUpdateMode::Apply,
            _ => return Err(err(format!("invalid KRIEL_AUTO_UPDATE='{auto_update_str}': expected off, check or apply"))),
        };
        let update_interval = parse_duration(
            "KRIEL_UPDATE_INTERVAL",
            get("KRIEL_UPDATE_INTERVAL").as_deref().unwrap_or(DEFAULT_UPDATE_INTERVAL),
        )?;
        if update_interval < Duration::from_secs(60) {
            return Err(err("invalid KRIEL_UPDATE_INTERVAL: must be at least 1m"));
        }

        let admin_user = get("KRIEL_ADMIN_USER").unwrap_or_else(|| DEFAULT_ADMIN_USER.to_string());
        if admin_user.len() > 64 || admin_user.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(err("invalid KRIEL_ADMIN_USER: 1-64 characters, no whitespace"));
        }
        let admin_password = get("KRIEL_ADMIN_PASSWORD");
        if let Some(p) = &admin_password {
            if p.len() < 8 {
                return Err(err("invalid KRIEL_ADMIN_PASSWORD: must be at least 8 characters"));
            }
        }

        Ok(Config {
            server_host,
            server_port,
            data_dir,
            secret_key_from_env: secret_key.is_some(),
            secret_key,
            public_port_range,
            internal_port_range,
            allowed_roots,
            allowed_roots_explicit,
            cors_origins,
            serve_frontend,
            cookie_secure,
            cookie_samesite,
            max_upload_size,
            keep_releases,
            metrics_retention,
            log_retention,
            log_level,
            auto_update,
            update_interval,
            admin_user,
            admin_password,
            env_file_path,
            env_file_exists,
            env_file_explicit,
        })
    }

    pub fn size_label(bytes: u64) -> String {
        if bytes >= 1024 * 1024 * 1024 {
            format!("{:.1}GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
        } else if bytes >= 1024 * 1024 {
            format!("{:.0}MB", bytes as f64 / (1024.0 * 1024.0))
        } else if bytes >= 1024 {
            format!("{:.0}KB", bytes as f64 / 1024.0)
        } else {
            format!("{bytes}B")
        }
    }

    /// Read-only values shown on the dashboard Settings page. Secrets are masked.
    pub fn settings_values(&self, effective_secret_key_present: bool) -> Vec<EnvVarSetting> {
        let mut values: BTreeMap<&'static str, String> = BTreeMap::new();
        values.insert("KRIEL_SERVER_HOST", self.server_host.to_string());
        values.insert("KRIEL_SERVER_PORT", self.server_port.to_string());
        values.insert("KRIEL_DATA_DIR", self.data_dir.display().to_string());
        values.insert("KRIEL_SECRET_KEY", if self.secret_key.is_some() || effective_secret_key_present { "••••••••".into() } else { String::new() });
        values.insert("KRIEL_PUBLIC_PORT_RANGE", format!("{}-{}", self.public_port_range.0, self.public_port_range.1));
        values.insert("KRIEL_INTERNAL_PORT_RANGE", format!("{}-{}", self.internal_port_range.0, self.internal_port_range.1));
        values.insert(
            "KRIEL_ALLOWED_ROOTS",
            self.allowed_roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(","),
        );
        values.insert("KRIEL_CORS_ORIGINS", self.cors_origins.join(","));
        values.insert("KRIEL_SERVE_FRONTEND", self.serve_frontend.to_string());
        values.insert(
            "KRIEL_COOKIE_SECURE",
            format!("{} ({})", self.cookie_secure, if self.cors_origins.is_empty() { "auto: same-origin" } else { "auto: cross-origin" }),
        );
        values.insert("KRIEL_COOKIE_SAMESITE", self.cookie_samesite.as_str().to_string());
        values.insert("KRIEL_MAX_UPLOAD_SIZE", format!("{} ({})", self.max_upload_size, Self::size_label(self.max_upload_size)));
        values.insert("KRIEL_KEEP_RELEASES", self.keep_releases.to_string());
        values.insert("KRIEL_METRICS_RETENTION", format_duration_secs(self.metrics_retention.as_secs()));
        values.insert("KRIEL_LOG_RETENTION", format_duration_secs(self.log_retention.as_secs()));
        values.insert("KRIEL_LOG_LEVEL", self.log_level.clone());
        values.insert("KRIEL_AUTO_UPDATE", self.auto_update.as_str().to_string());
        values.insert("KRIEL_UPDATE_INTERVAL", format_duration_secs(self.update_interval.as_secs()));
        values.insert("KRIEL_ADMIN_USER", self.admin_user.clone());
        values.insert(
            "KRIEL_ADMIN_PASSWORD",
            if self.admin_password.is_some() { "••••••••".into() } else { String::new() },
        );
        ENV_VARS
            .iter()
            .map(|d| {
                let v = values.get(d.key).cloned().unwrap_or_default();
                let masked = d.secret && v == "••••••••";
                EnvVarSetting {
                    key: d.key.to_string(),
                    value: if masked { "••••••••".into() } else { v },
                    secret: d.secret,
                    masked,
                    description: d.description.to_string(),
                }
            })
            .collect()
    }

    pub fn server_addr(&self) -> SocketAddr {
        SocketAddr::new(self.server_host, self.server_port)
    }

    /// Non-fatal startup hints about deployment-mode configuration.
    pub fn scan_cors_hint(&self) -> Result<(), String> {
        if self.cors_origins.is_empty() && self.cookie_samesite == SameSite::None {
            return Err("KRIEL_COOKIE_SAMESITE=None is set without KRIEL_CORS_ORIGINS; cross-site cookies will not work unless the frontend is on another site".into());
        }
        if self.cors_origins.iter().any(|o| o.starts_with("http://")) {
            tracing::warn!("KRIEL_CORS_ORIGINS contains a plain http:// origin; cross-origin sessions use SameSite=None; Secure cookies, which browsers only accept over HTTPS (localhost/127.0.0.1 are sometimes exempt)");
        }
        Ok(())
    }

    pub fn sanitized_for_log(&self) -> String {
        format!(
            "server={}:{} data_dir={} public_range={}-{} internal_range={}-{} env_file={} (exists={})",
            self.server_host,
            self.server_port,
            self.data_dir.display(),
            self.public_port_range.0,
            self.public_port_range.1,
            self.internal_port_range.0,
            self.internal_port_range.1,
            self.env_file_path.display(),
            self.env_file_exists
        )
    }
}

fn default_allowed_roots(data_dir: &Path) -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut roots = vec![data_dir.to_path_buf()];
    #[cfg(unix)]
    {
        for p in ["/opt", "/srv", "/usr/local/bin"] {
            let pb = PathBuf::from(p);
            if pb.is_dir() && !roots.contains(&pb) {
                roots.push(pb);
            }
        }
    }
    roots
}

pub fn format_duration_secs(secs: u64) -> String {
    if secs % 86400 == 0 && secs >= 86400 {
        format!("{}d", secs / 86400)
    } else if secs % 3600 == 0 && secs >= 3600 {
        format!("{}h", secs / 3600)
    } else if secs % 60 == 0 && secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

pub fn parse_port_range(key: &str, s: &str) -> Result<(u16, u16), ConfigError> {
    let (a, b) = s
        .split_once('-')
        .ok_or_else(|| err(format!("invalid {key}='{s}': expected START-END such as 4000-4099")))?;
    let start: u16 = a
        .trim()
        .parse()
        .map_err(|_| err(format!("invalid {key}='{s}': start port is not a number")))?;
    let end: u16 = b
        .trim()
        .parse()
        .map_err(|_| err(format!("invalid {key}='{s}': end port is not a number")))?;
    if start == 0 || end == 0 || start > end {
        return Err(err(format!("invalid {key}='{s}': expected 1 <= START <= END <= 65535")));
    }
    Ok((start, end))
}

pub fn parse_bool(key: &str, s: Option<&str>, default: bool) -> Result<bool, ConfigError> {
    match s.map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(default),
        Some(v) if ["true", "1", "yes", "on"].contains(&v.as_str()) => Ok(true),
        Some(v) if ["false", "0", "no", "off"].contains(&v.as_str()) => Ok(false),
        Some(v) => Err(err(format!("invalid {key}='{v}': expected true or false"))),
    }
}

pub fn parse_samesite(key: &str, s: &str) -> Result<SameSite, ConfigError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "lax" => Ok(SameSite::Lax),
        "strict" => Ok(SameSite::Strict),
        "none" => Ok(SameSite::None),
        other => Err(err(format!("invalid {key}='{other}': expected Lax, Strict or None"))),
    }
}

pub fn parse_size(key: &str, s: &str) -> Result<u64, ConfigError> {
    let t = s.trim();
    let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: u64 = num
        .parse()
        .map_err(|_| err(format!("invalid {key}='{s}': expected a size such as 500MB")))?;
    let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kb" => 1000,
        "mb" => 1000 * 1000,
        "gb" => 1000 * 1000 * 1000,
        "kib" => 1024,
        "mib" => 1024 * 1024,
        "gib" => 1024 * 1024 * 1024,
        other => return Err(err(format!("invalid {key}='{s}': unknown size unit '{other}'"))),
    };
    n.checked_mul(mult).ok_or_else(|| err(format!("invalid {key}='{s}': value too large")))
}

pub fn parse_duration(key: &str, s: &str) -> Result<Duration, ConfigError> {
    let t = s.trim();
    let split = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: u64 = num
        .parse()
        .map_err(|_| err(format!("invalid {key}='{s}': expected a duration such as 7d, 24h, 30m or 90s")))?;
    let secs = match unit.trim().to_ascii_lowercase().as_str() {
        "s" | "" => n,
        "m" => n.saturating_mul(60),
        "h" => n.saturating_mul(3600),
        "d" => n.saturating_mul(86400),
        other => return Err(err(format!("invalid {key}='{s}': unknown duration unit '{other}'"))),
    };
    if secs == 0 {
        return Err(err(format!("invalid {key}='{s}': must be greater than zero")));
    }
    Ok(Duration::from_secs(secs))
}

pub fn validate_origin(origin: &str) -> Result<(), ConfigError> {
    let key = "KRIEL_CORS_ORIGINS";
    if origin == "*" {
        return Err(err(format!("invalid {key}: wildcard '*' is not allowed with credentialed requests; list exact origins")));
    }
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .ok_or_else(|| err(format!("invalid {key} entry '{origin}': expected http://host[:port] or https://host[:port]")))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.chars().any(|c| c.is_whitespace()) {
        return Err(err(format!(
            "invalid {key} entry '{origin}': use an exact origin without path, query, trailing slash or whitespace"
        )));
    }
    if origin.starts_with("http://") && !origin.starts_with("http://localhost") && !origin.starts_with("http://127.0.0.1") {
        // allowed, but documented that cross-origin mode needs HTTPS (Secure cookies).
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes_and_durations() {
        assert_eq!(parse_size("K", "500MB").unwrap(), 500_000_000);
        assert_eq!(parse_size("K", "2MiB").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_size("K", "1024").unwrap(), 1024);
        assert!(parse_size("K", "abc").is_err());
        assert_eq!(parse_duration("K", "7d").unwrap(), Duration::from_secs(7 * 86400));
        assert_eq!(parse_duration("K", "15m").unwrap(), Duration::from_secs(900));
        assert!(parse_duration("K", "0d").is_err());
    }

    #[test]
    fn validates_origins() {
        assert!(validate_origin("https://kriel.example.com").is_ok());
        assert!(validate_origin("http://localhost:5173").is_ok());
        assert!(validate_origin("*").is_err());
        assert!(validate_origin("https://example.com/").is_err());
        assert!(validate_origin("ftp://example.com").is_err());
    }

    #[test]
    fn template_lists_exactly_the_declared_variables() {
        let template = include_str!("../../../.env.template");
        let mut keys: Vec<String> = template
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim().to_string()))
            .filter(|k| k.starts_with("KRIEL_"))
            .collect();
        keys.sort();
        let mut declared: Vec<String> = ENV_VARS.iter().map(|d| d.key.to_string()).collect();
        declared.sort();
        assert_eq!(keys, declared, "backend/.env.template must list every KRIEL_* variable exactly once");
    }

    #[test]
    fn env_template_keys_are_all_used_in_source() {
        let template = include_str!("../../../.env.template");
        let src = include_str!("config.rs");
        for line in template.lines().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some((key, _)) = line.split_once('=') {
                if key.starts_with("KRIEL_") && key != "KRIEL_ENV_FILE" {
                    assert!(src.contains(key), "template variable {key} is not read by config.rs");
                }
            }
        }
    }
}
