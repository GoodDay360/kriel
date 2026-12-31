use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppState {
    Stopped,
    Asleep,
    Starting,
    Running,
    Healthy,
    Unhealthy,
    Crashed,
}

impl AppState {
    pub fn as_str(&self) -> &'static str {
        match self {
            AppState::Stopped => "stopped",
            AppState::Asleep => "asleep",
            AppState::Starting => "starting",
            AppState::Running => "running",
            AppState::Healthy => "healthy",
            AppState::Unhealthy => "unhealthy",
            AppState::Crashed => "crashed",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "asleep" => AppState::Asleep,
            "starting" => AppState::Starting,
            "running" => AppState::Running,
            "healthy" => AppState::Healthy,
            "unhealthy" => AppState::Unhealthy,
            "crashed" => AppState::Crashed,
            _ => AppState::Stopped,
        }
    }
    pub fn is_ready(&self) -> bool {
        matches!(self, AppState::Running | AppState::Healthy | AppState::Unhealthy)
    }
    pub fn is_active(&self) -> bool {
        matches!(self, AppState::Running | AppState::Healthy | AppState::Unhealthy)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Tcp,
    Http,
    Ws,
    Udp,
}
impl ProxyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProxyMode::Tcp => "tcp",
            ProxyMode::Http => "http",
            ProxyMode::Ws => "ws",
            ProxyMode::Udp => "udp",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "tcp" => ProxyMode::Tcp,
            "ws" => ProxyMode::Ws,
            "udp" => ProxyMode::Udp,
            _ => ProxyMode::Http,
        }
    }
    pub fn is_http(self) -> bool {
        matches!(self, ProxyMode::Http | ProxyMode::Ws)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HealthType {
    None,
    Tcp,
    Http,
}
impl HealthType {
    pub fn as_str(&self) -> &'static str {
        match self {
            HealthType::None => "none",
            HealthType::Tcp => "tcp",
            HealthType::Http => "http",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "none" => HealthType::None,
            "http" => HealthType::Http,
            _ => HealthType::Tcp,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestartPolicy {
    Never,
    #[serde(rename = "on-failure", alias = "on_failure")]
    OnFailure,
    Always,
}
impl RestartPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            RestartPolicy::Never => "never",
            RestartPolicy::OnFailure => "on-failure",
            RestartPolicy::Always => "always",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "never" => RestartPolicy::Never,
            "always" => RestartPolicy::Always,
            _ => RestartPolicy::OnFailure,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesiredState {
    Running,
    Stopped,
}
impl DesiredState {
    pub fn as_str(&self) -> &'static str {
        match self {
            DesiredState::Running => "running",
            DesiredState::Stopped => "stopped",
        }
    }
    pub fn from_db(s: &str) -> Self {
        if s == "stopped" { DesiredState::Stopped } else { DesiredState::Running }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    Upload,
    Archive,
    Path,
}
impl SourceType {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceType::Upload => "upload",
            SourceType::Archive => "archive",
            SourceType::Path => "path",
        }
    }
    pub fn from_db(s: &str) -> Self {
        match s {
            "path" => SourceType::Path,
            "upload" => SourceType::Upload,
            _ => SourceType::Archive,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct Limits {
    pub memory_mb: Option<u64>,
    pub cpu_quota_pct: Option<u32>,
}
impl Default for Limits {
    fn default() -> Self {
        Limits { memory_mb: None, cpu_quota_pct: None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct RuntimeStatus {
    pub state: AppState,
    pub reason: Option<String>,
    pub since: i64,
    pub pid: Option<u32>,
    pub started_at: Option<i64>,
    pub ready_at: Option<i64>,
    pub uptime_secs: Option<u64>,
    pub cold_start_ms: Option<u64>,
    pub current_release_id: Option<String>,
    pub current_release_version: Option<i64>,
    pub restart_count: u32,
    pub proxy_error: Option<String>,
}

impl RuntimeStatus {
    pub fn stopped() -> Self {
        RuntimeStatus {
            state: AppState::Stopped,
            reason: None,
            since: now_ms(),
            pid: None,
            started_at: None,
            ready_at: None,
            uptime_secs: None,
            cold_start_ms: None,
            current_release_id: None,
            current_release_version: None,
            restart_count: 0,
            proxy_error: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AppSummary {
    pub id: String,
    pub name: String,
    pub public_port: u16,
    pub internal_port: u16,
    pub proxy_mode: ProxyMode,
    pub idle_sleep: bool,
    pub idle_timeout_secs: u32,
    pub desired_state: DesiredState,
    pub health_type: HealthType,
    pub runtime: RuntimeStatus,
    pub public_port_in_range: bool,
    pub port_warning: Option<String>,
    pub requests_per_sec: f64,
    pub memory_bytes: u64,
    pub cpu_pct: f64,
    pub active_connections: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FeatureNote {
    pub feature: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AppDetail {
    #[serde(flatten)]
    pub summary: AppSummary,
    pub args_template: String,
    pub env_port_var: String,
    pub command: Option<String>,
    pub working_dir: Option<String>,
    pub data_dir: String,
    pub data_dir_env: String,
    pub website: Option<String>,
    pub health_path: Option<String>,
    pub health_interval_secs: u32,
    pub health_timeout_secs: u32,
    pub health_failure_threshold: u32,
    pub restart_policy: RestartPolicy,
    pub start_timeout_secs: u32,
    pub grace_secs: u32,
    pub run_as_user: Option<String>,
    pub limits: Limits,
    pub env_file_present: bool,
    pub feature_notes: Vec<FeatureNote>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnvItem {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub is_secret: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AppCreate {
    pub name: String,
    pub public_port: Option<u16>,
    pub internal_port: Option<u16>,
    pub proxy_mode: Option<ProxyMode>,
    pub idle_sleep: Option<bool>,
    pub idle_timeout_secs: Option<u32>,
    pub health_type: Option<HealthType>,
    pub health_path: Option<String>,
    pub health_interval_secs: Option<u32>,
    pub health_timeout_secs: Option<u32>,
    pub health_failure_threshold: Option<u32>,
    pub restart_policy: Option<RestartPolicy>,
    pub start_timeout_secs: Option<u32>,
    pub grace_secs: Option<u32>,
    pub env_port_var: Option<String>,
    pub args_template: Option<String>,
    pub command: Option<String>,
    pub working_dir: Option<String>,
    pub data_dir: Option<String>,
    pub run_as_user: Option<String>,
    pub limits: Option<Limits>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub env: Vec<EnvItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
pub struct AppUpdate {
    pub name: Option<String>,
    pub public_port: Option<u16>,
    pub internal_port: Option<u16>,
    pub proxy_mode: Option<ProxyMode>,
    pub idle_sleep: Option<bool>,
    pub idle_timeout_secs: Option<u32>,
    pub health_type: Option<HealthType>,
    pub health_path: Option<String>,
    pub health_interval_secs: Option<u32>,
    pub health_timeout_secs: Option<u32>,
    pub health_failure_threshold: Option<u32>,
    pub restart_policy: Option<RestartPolicy>,
    pub start_timeout_secs: Option<u32>,
    pub grace_secs: Option<u32>,
    pub env_port_var: Option<String>,
    pub args_template: Option<String>,
    pub command: Option<String>,
    pub working_dir: Option<String>,
    pub data_dir: Option<String>,
    pub run_as_user: Option<String>,
    pub limits: Option<Limits>,
    pub website: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AppEnvUpdate {
    pub items: Vec<EnvItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnvImport {
    pub content: String,
    #[serde(default)]
    pub replace: bool,
    #[serde(default)]
    pub secrets: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    pub is_secret: bool,
    pub masked: bool,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct StateEvent {
    pub id: i64,
    pub app_id: String,
    pub state: AppState,
    pub previous: Option<AppState>,
    pub reason: Option<String>,
    pub at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DeployLogLine {
    pub at: i64,
    pub line: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Deploy {
    pub id: String,
    pub app_id: String,
    pub release_id: Option<String>,
    pub release_version: Option<i64>,
    pub action: String,
    pub status: String,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    pub log: Vec<DeployLogLine>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Release {
    pub id: String,
    pub app_id: String,
    pub version: i64,
    pub source_type: SourceType,
    pub executable_rel: Option<String>,
    pub executable_path: Option<String>,
    pub sha256: String,
    pub size: i64,
    pub mtime: Option<i64>,
    pub note: Option<String>,
    pub created_at: i64,
    pub active: bool,
    pub missing: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ExecutableInfo {
    pub path: String,
    pub format: String,
    pub arch: Option<String>,
    pub compatible: bool,
    pub recommended: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ArchiveFile {
    pub path: String,
    pub size: u64,
    pub kind: String,
    pub executable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UploadInfo {
    pub upload_id: String,
    pub kind: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
    pub files: Vec<ArchiveFile>,
    pub executables: Vec<ExecutableInfo>,
    pub suggested_entrypoint: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DeployFromUpload {
    pub upload_id: String,
    pub entrypoint: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DeployFromPath {
    pub path: String,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct LogLine {
    pub seq: u64,
    pub ts: i64,
    pub app_id: String,
    pub stream: String,
    pub line: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct MetricPoint {
    pub ts: i64,
    pub resolution: i64,
    pub req_count: i64,
    pub err_count: i64,
    pub bytes_in: i64,
    pub bytes_out: i64,
    pub active_conns: f64,
    pub status: BTreeMap<String, i64>,
    pub lat_p50: Option<f64>,
    pub lat_p95: Option<f64>,
    pub lat_p99: Option<f64>,
    pub cpu_pct: f64,
    pub mem_bytes: u64,
    pub open_fds: i64,
    pub threads: i64,
    pub uptime_secs: i64,
    pub starts: i64,
    pub cold_start_ms: Option<u64>,
    pub sleep_events: i64,
    pub wake_events: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HostPoint {
    pub ts: i64,
    pub resolution: i64,
    pub cpu_pct: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub load1: f64,
    pub temp_c: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DiskUsage {
    pub mount: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HostLive {
    pub ts: i64,
    pub cpu_pct: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub load1: f64,
    pub temp_c: Option<f64>,
    pub uptime_secs: u64,
    pub app_count: usize,
    pub running_count: usize,
    pub disks: Vec<DiskUsage>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AppMetricsResponse {
    pub app_id: String,
    pub resolution: i64,
    pub from: i64,
    pub to: i64,
    pub app: Vec<MetricPoint>,
    pub host: Vec<HostPoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HostMetricsResponse {
    pub resolution: i64,
    pub from: i64,
    pub to: i64,
    pub host: Vec<HostPoint>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub token_prefix: String,
    pub scopes: Vec<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ApiTokenCreate {
    pub name: String,
    pub scopes: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ApiTokenCreated {
    pub token: String,
    pub record: ApiToken,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub executable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FsListing {
    pub path: Option<String>,
    pub parent: Option<String>,
    pub roots: Vec<String>,
    pub entries: Vec<FsEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FsCheckRequest {
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FsCheckResponse {
    pub path: String,
    pub format: String,
    pub arch: Option<String>,
    pub compatible: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct UserPermissions {
    pub can_manage_users: bool,
    pub can_delete_services: bool,
    pub can_manage_services: bool,
    pub can_manage_game_files: bool,
    pub can_manage_tokens: bool,
    pub can_manage_system: bool,
}

impl UserPermissions {
    pub fn all() -> Self {
        UserPermissions {
            can_manage_users: true,
            can_delete_services: true,
            can_manage_services: true,
            can_manage_game_files: true,
            can_manage_tokens: true,
            can_manage_system: true,
        }
    }
    pub fn subuser_default() -> Self {
        UserPermissions { can_manage_users: false, ..Self::all() }
    }
    pub fn none() -> Self {
        UserPermissions {
            can_manage_users: false,
            can_delete_services: false,
            can_manage_services: false,
            can_manage_game_files: false,
            can_manage_tokens: false,
            can_manage_system: false,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UserInfo {
    pub username: String,
    pub role: String,
    pub can_manage_users: bool,
    pub can_delete_services: bool,
    pub can_manage_services: bool,
    pub can_manage_game_files: bool,
    pub can_manage_tokens: bool,
    pub can_manage_system: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UserAccount {
    pub username: String,
    pub role: String,
    pub can_manage_users: bool,
    pub can_delete_services: bool,
    pub can_manage_services: bool,
    pub can_manage_game_files: bool,
    pub can_manage_tokens: bool,
    pub can_manage_system: bool,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UserCreate {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub can_manage_users: bool,
    #[serde(default = "default_true")]
    pub can_delete_services: bool,
    #[serde(default = "default_true")]
    pub can_manage_services: bool,
    #[serde(default = "default_true")]
    pub can_manage_game_files: bool,
    #[serde(default = "default_true")]
    pub can_manage_tokens: bool,
    #[serde(default = "default_true")]
    pub can_manage_system: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UserUpdate {
    pub password: Option<String>,
    pub can_manage_users: Option<bool>,
    pub can_delete_services: Option<bool>,
    pub can_manage_services: Option<bool>,
    pub can_manage_game_files: Option<bool>,
    pub can_manage_tokens: Option<bool>,
    pub can_manage_system: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct UserRecord {
    pub username: String,
    pub password_hash: String,
    pub role: String,
    pub permissions: UserPermissions,
    pub created_at: i64,
}

impl UserRecord {
    pub fn effective_permissions(&self) -> UserPermissions {
        if self.role == "admin" {
            UserPermissions::all()
        } else {
            self.permissions.clone()
        }
    }
    pub fn info(&self) -> UserInfo {
        let p = self.effective_permissions();
        UserInfo {
            username: self.username.clone(),
            role: self.role.clone(),
            can_manage_users: p.can_manage_users,
            can_delete_services: p.can_delete_services,
            can_manage_services: p.can_manage_services,
            can_manage_game_files: p.can_manage_game_files,
            can_manage_tokens: p.can_manage_tokens,
            can_manage_system: p.can_manage_system,
        }
    }
    pub fn account(&self) -> UserAccount {
        let p = self.effective_permissions();
        UserAccount {
            username: self.username.clone(),
            role: self.role.clone(),
            can_manage_users: p.can_manage_users,
            can_delete_services: p.can_delete_services,
            can_manage_services: p.can_manage_services,
            can_manage_game_files: p.can_manage_game_files,
            can_manage_tokens: p.can_manage_tokens,
            can_manage_system: p.can_manage_system,
            created_at: self.created_at,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AuthResponse {
    pub user: UserInfo,
    pub csrf_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PasswordChange {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Features {
    pub platform: String,
    pub arch: String,
    pub run_as_user: bool,
    pub run_as_user_note: Option<String>,
    pub resource_limits: bool,
    pub limits_kind: String,
    pub resource_limits_note: Option<String>,
    pub systemd_import: bool,
    pub cgroup_v2: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct MetaDefaults {
    pub public_port_range: [u16; 2],
    pub internal_port_range: [u16; 2],
    pub next_public_port: Option<u16>,
    pub keep_releases: u32,
    pub max_upload_size: u64,
    pub idle_timeout_secs: u32,
    pub start_timeout_secs: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FirewallCommand {
    pub name: String,
    pub command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct FirewallInfo {
    pub public_range_command: String,
    pub other_commands: Vec<FirewallCommand>,
    pub dashboard_note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Meta {
    pub version: String,
    pub setup_required: bool,
    pub authenticated: bool,
    pub features: Features,
    pub defaults: MetaDefaults,
    pub firewall: FirewallInfo,
    pub env_file_path: String,
    /// Absolute data directory; the dashboard's "Data disk" metric tracks the filesystem containing this path.
    pub data_dir: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SettingsEnv {
    pub env_file_path: String,
    pub restart_note: String,
    pub values: Vec<crate::config::EnvVarSetting>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub can_install: bool,
    pub installing: bool,
    pub asset_name: Option<String>,
    pub asset_size: Option<u64>,
    pub release_url: Option<String>,
    pub published_at: Option<String>,
    pub release_notes: String,
    pub checked_at: i64,
    pub auto_update: String,
    pub install_note: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct UpdateInstallResponse {
    pub from_version: String,
    pub to_version: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SystemdProposed {
    pub name: String,
    pub unit_files: Vec<String>,
    pub public_port: Option<u16>,
    pub internal_port: Option<u16>,
    pub executable_path: String,
    pub args_template: String,
    pub working_dir: Option<String>,
    pub run_as_user: Option<String>,
    pub idle_sleep: bool,
    pub idle_timeout_secs: u32,
    pub proxy_mode: ProxyMode,
    pub env: Vec<EnvItem>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SystemdScan {
    pub available: bool,
    pub note: String,
    pub scan_dir: String,
    pub units: Vec<SystemdProposed>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SystemdImportRequest {
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SystemdImportError {
    pub name: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SystemdImportResponse {
    pub created: Vec<AppSummary>,
    pub errors: Vec<SystemdImportError>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

/// Database row for an app (settings, not runtime state).
#[derive(Clone, Debug)]
pub struct AppRecord {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub public_port: u16,
    pub internal_port: u16,
    pub host_bind: String,
    pub proxy_mode: ProxyMode,
    pub idle_sleep: bool,
    pub idle_timeout_secs: u32,
    pub health_type: HealthType,
    pub health_path: Option<String>,
    pub health_interval_secs: u32,
    pub health_timeout_secs: u32,
    pub health_failure_threshold: u32,
    pub restart_policy: RestartPolicy,
    pub start_timeout_secs: u32,
    pub grace_secs: u32,
    pub env_port_var: String,
    pub args_template: String,
    pub command: Option<String>,
    pub working_dir: Option<String>,
    pub data_dir: String,
    pub run_as_user: Option<String>,
    pub limits: Limits,
    pub desired_state: DesiredState,
    pub current_release_id: Option<String>,
    pub website: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct ReleaseRecord {
    pub id: String,
    pub app_id: String,
    pub version: i64,
    pub source_type: SourceType,
    pub executable_rel: Option<String>,
    pub executable_path: Option<String>,
    pub sha256: String,
    pub size: i64,
    pub mtime: Option<i64>,
    pub note: Option<String>,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct DeployRecord {
    pub id: String,
    pub app_id: String,
    pub release_id: Option<String>,
    pub action: String,
    pub status: String,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct SessionRecord {
    pub token_hash: String,
    pub csrf_token: String,
    pub username: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct LimitsJson {
    pub memory_mb: Option<u64>,
    pub cpu_quota_pct: Option<u32>,
}


// ===================== Game services =====================

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameTypeInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub loader: String,
    pub available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameMeta {
    pub games: Vec<GameTypeInfo>,
    pub roots: Vec<String>,
    pub default_root: Option<String>,
    pub backup_roots: Vec<String>,
    pub default_backup_root: Option<String>,
    pub platform: String,
    pub arch: String,
    pub java_provider: String,
    pub java_note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct McVersionInfo {
    pub version: String,
    pub stable: bool,
    pub java_major: u32,
    pub loader_version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct McVersionsResponse {
    pub versions: Vec<McVersionInfo>,
    pub recommended: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EasyHorizonVersionInfo {
    pub version: String,
    pub latest_release: String,
    #[serde(default)]
    pub releases: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EasyHorizonVersionsResponse {
    pub versions: Vec<EasyHorizonVersionInfo>,
    pub recommended: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct LoaderVersionInfo {
    pub version: String,
    pub stable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct LoaderVersionsResponse {
    pub versions: Vec<LoaderVersionInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameServerSummary {
    pub id: String,
    pub name: String,
    pub game: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub java_major: Option<u32>,
    pub java_path: Option<String>,
    pub server_dir: String,
    pub install_state: String,
    pub install_error: Option<String>,
    pub memory_mb: u32,
    pub xms_mb: u32,
    pub custom_args: String,
    pub public_port: u16,
    pub internal_port: u16,
    pub desired_state: DesiredState,
    pub runtime: RuntimeStatus,
    pub memory_bytes: u64,
    pub cpu_pct: f64,
    pub mods_count: usize,
    pub backup_enabled: bool,
    pub backup_interval_hours: u32,
    pub backup_count: u32,
    pub backup_root: Option<String>,
    pub last_backup_at: Option<i64>,
    pub last_backup_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameServerDetail {
    #[serde(flatten)]
    pub summary: GameServerSummary,
    pub install_log: String,
    pub motd: String,
    pub accept_eula: bool,
    pub data_dir_env: String,
    pub app: AppDetail,
    pub horizon_update: Option<HorizonUpdateStatus>,
    pub horizon_release: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HorizonUpdateStatus {
    pub state: String,
    pub message: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameCreate {
    #[serde(default)]
    pub game: Option<String>,
    #[serde(default)]
    pub loader: Option<String>,
    pub name: String,
    #[serde(default)]
    pub root: Option<String>,
    pub mc_version: String,
    #[serde(default)]
    pub memory_mb: Option<u32>,
    #[serde(default)]
    pub public_port: Option<u16>,
    #[serde(default)]
    pub accept_eula: bool,
    #[serde(default)]
    pub motd: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameUpdate {
    pub name: Option<String>,
    pub memory_mb: Option<u32>,
    pub xms_mb: Option<u32>,
    pub custom_args: Option<String>,
    pub public_port: Option<u16>,
    pub internal_port: Option<u16>,
    pub motd: Option<String>,
    pub mc_version: Option<String>,
    pub loader_version: Option<String>,
    pub backup_enabled: Option<bool>,
    pub backup_interval_hours: Option<u32>,
    pub backup_count: Option<u32>,
    pub backup_root: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameModInfo {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    pub icon_url: Option<String>,
    pub auto_update: bool,
    pub enabled: Option<bool>,
    pub installed_at: i64,
    pub updated_at: i64,
    pub update_available: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModrinthSearchResult {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub author: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModSearchResponse {
    pub query: String,
    pub results: Vec<ModrinthSearchResult>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModInstallRequest {
    pub project_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModUpdateRequest {
    #[serde(default)]
    pub project_ids: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModsUpdateResponse {
    pub updated: Vec<String>,
    pub failed: Vec<ModActionError>,
    pub mods: Vec<GameModInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ModActionError {
    pub project_id: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ConsoleCommand {
    pub command: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
    pub editable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileListing {
    pub path: String,
    pub parent: Option<String>,
    pub server_dir: String,
    pub entries: Vec<GameFileEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileRead {
    pub path: String,
    pub content: String,
    pub size: u64,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileWrite {
    pub path: String,
    pub content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFilePath {
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileRename {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileExtract {
    pub path: String,
    #[serde(default)]
    pub target: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameFileActionResponse {
    pub path: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameBackupFile {
    pub filename: String,
    pub size: u64,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct GameBackupsResponse {
    pub dir: String,
    pub files: Vec<GameBackupFile>,
    pub last_backup_at: Option<i64>,
    pub last_backup_error: Option<String>,
}


#[derive(Clone, Debug)]
pub struct GameRecord {
    pub app_id: String,
    pub game: String,
    pub mc_version: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub java_major: Option<u32>,
    pub java_path: Option<String>,
    pub server_dir: String,
    pub install_state: String,
    pub install_error: Option<String>,
    pub install_log: String,
    pub memory_mb: u32,
    pub xms_mb: u32,
    pub custom_args: String,
    pub motd: String,
    pub accept_eula: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub backup_enabled: bool,
    pub backup_interval_hours: u32,
    pub backup_count: u32,
    pub backup_root: Option<String>,
    pub last_backup_at: Option<i64>,
    pub last_backup_error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GameModRecord {
    pub app_id: String,
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub filename: String,
    pub icon_url: Option<String>,
    pub auto_update: bool,
    pub installed_at: i64,
    pub updated_at: i64,
}
