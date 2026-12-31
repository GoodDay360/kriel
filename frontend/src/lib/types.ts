// TypeScript mirror of docs/CONTRACT.md (v1). JSON is snake_case.
// Times are Unix epoch milliseconds unless a field ends in `_secs`.

export type AppState =
  | "stopped"
  | "asleep"
  | "starting"
  | "running"
  | "healthy"
  | "unhealthy"
  | "crashed";

export type ProxyMode = "tcp" | "http" | "ws" | "udp";
export type HealthType = "none" | "tcp" | "http";
export type RestartPolicy = "never" | "on-failure" | "always";
export type DesiredState = "running" | "stopped";
export type MetricRange = "15m" | "1h" | "24h" | "7d";

export interface ErrorEnvelope {
  error: {
    code: string;
    message: string;
    details?: unknown;
  };
}

export interface UserPermissions {
  can_manage_users: boolean;
  can_delete_services: boolean;
  can_manage_services: boolean;
  can_manage_game_files: boolean;
  can_manage_tokens: boolean;
  can_manage_system: boolean;
}

export interface User extends UserPermissions {
  username: string;
  role: "admin" | "subuser";
}

export interface UserAccount extends User {
  created_at: number;
}

export type UserUpdate = Partial<UserPermissions> & {
  password?: string;
};

export interface AuthResponse {
  user: User;
  csrf_token: string;
}

export interface FeatureFlags {
  platform: "linux" | "macos" | "windows";
  arch: string;
  run_as_user: boolean;
  run_as_user_note?: string;
  resource_limits: boolean;
  limits_kind: "cgroup_v2" | "job_object" | "none";
  resource_limits_note?: string;
  systemd_import: boolean;
  cgroup_v2: boolean;
}

export interface MetaDefaults {
  public_port_range: [number, number];
  internal_port_range: [number, number];
  next_public_port: number | null;
  keep_releases: number;
  max_upload_size: number;
  idle_timeout_secs: number;
  start_timeout_secs: number;
}

export interface FirewallInfo {
  public_range_command: string;
  other_commands: { name: string; command: string }[];
  dashboard_note: string;
}

export interface Meta {
  version: string;
  setup_required: boolean;
  authenticated: boolean;
  features: FeatureFlags;
  defaults: MetaDefaults;
  firewall: FirewallInfo;
  env_file_path: string;
  data_dir: string;
}

export interface Health {
  status: "ok";
  version: string;
}

export interface RuntimeStatus {
  state: AppState;
  reason: string | null;
  since: number;
  pid: number | null;
  started_at: number | null;
  ready_at: number | null;
  uptime_secs: number | null;
  cold_start_ms: number | null;
  current_release_id: string | null;
  current_release_version: number | null;
  restart_count: number;
  proxy_error: string | null;
}

export interface Limits {
  memory_mb: number | null;
  cpu_quota_pct: number | null;
}

export interface AppSummary {
  id: string;
  name: string;
  public_port: number;
  internal_port: number;
  proxy_mode: ProxyMode;
  idle_sleep: boolean;
  idle_timeout_secs: number;
  desired_state: DesiredState;
  health_type: HealthType;
  runtime: RuntimeStatus;
  public_port_in_range: boolean;
  port_warning: string | null;
  requests_per_sec: number;
  memory_bytes: number;
  cpu_pct: number;
  active_connections: number;
}

export interface FeatureNote {
  feature: string;
  message: string;
}

export interface AppDetail extends AppSummary {
  args_template: string;
  env_port_var: string;
  command: string | null;
  working_dir: string | null;
  data_dir: string;
  data_dir_env: string;
  website: string | null;
  health_path: string | null;
  health_interval_secs: number;
  health_timeout_secs: number;
  health_failure_threshold: number;
  restart_policy: RestartPolicy;
  start_timeout_secs: number;
  grace_secs: number;
  run_as_user: string | null;
  limits: Limits;
  env_file_present: boolean;
  feature_notes: FeatureNote[];
  created_at: number;
  updated_at: number;
}

export interface AppCreate {
  name: string;
  public_port?: number;
  internal_port?: number;
  proxy_mode?: ProxyMode;
  idle_sleep?: boolean;
  idle_timeout_secs?: number;
  health_type?: HealthType;
  health_path?: string;
  health_interval_secs?: number;
  health_timeout_secs?: number;
  health_failure_threshold?: number;
  restart_policy?: RestartPolicy;
  start_timeout_secs?: number;
  grace_secs?: number;
  env_port_var?: string;
  args_template?: string;
  command?: string | null;
  working_dir?: string | null;
  data_dir?: string | null;
  run_as_user?: string | null;
  limits?: Limits;
  website?: string | null;
  env?: { key: string; value: string; is_secret?: boolean }[];
}

export type AppUpdate = Partial<Omit<AppCreate, "env">>;

export interface StateEvent {
  id: string;
  app_id: string;
  state: AppState;
  previous: AppState | null;
  reason: string | null;
  at: number;
}

export interface EnvVar {
  key: string;
  value: string;
  is_secret: boolean;
  masked: boolean;
  source: "dashboard" | "data_file" | "both";
}

export interface EnvItemInput {
  key: string;
  value: string;
  is_secret: boolean;
}

export interface FsEntry {
  path: string;
  name: string;
  is_dir: boolean;
  size: number;
  executable: boolean;
}

export interface UploadFileEntry {
  path: string;
  size: number;
  kind: "file" | "dir" | "symlink";
  executable: boolean;
}

export interface ExecutableInfo {
  path: string;
  format: "elf" | "macho" | "pe" | "unknown";
  arch: string | null;
  compatible: boolean;
  recommended: boolean;
  warning: string | null;
}

export interface UploadInfo {
  upload_id: string;
  kind: "executable" | "archive";
  filename: string;
  size: number;
  sha256: string;
  files: UploadFileEntry[];
  executables: ExecutableInfo[];
  suggested_entrypoint: string | null;
}

export interface DeployLogLine {
  at: number;
  line: string;
}

export interface Deploy {
  id: string;
  app_id: string;
  release_id: string | null;
  release_version: number | null;
  action: "deploy" | "rollback";
  status: "running" | "succeeded" | "failed";
  note: string | null;
  error: string | null;
  created_at: number;
  finished_at: number | null;
  log: DeployLogLine[];
}

export interface Release {
  id: string;
  app_id: string;
  version: number;
  source_type: "upload" | "archive" | "path";
  executable_rel: string | null;
  executable_path: string | null;
  sha256: string;
  size: number;
  note: string | null;
  created_at: number;
  mtime: number | null;
  active: boolean;
  missing: boolean;
}

export interface LogLine {
  seq: number;
  ts: number;
  app_id: string;
  stream: "stdout" | "stderr";
  line: string;
}

export interface MetricPoint {
  ts: number;
  resolution: number;
  req_count: number;
  err_count: number;
  bytes_in: number;
  bytes_out: number;
  active_conns: number;
  status: Record<string, number>;
  lat_p50: number | null;
  lat_p95: number | null;
  lat_p99: number | null;
  cpu_pct: number;
  mem_bytes: number;
  open_fds: number;
  threads: number;
  uptime_secs: number;
  starts: number;
  cold_start_ms: number | null;
  sleep_events: number;
  wake_events: number;
}

export interface HostPoint {
  ts: number;
  resolution: number;
  cpu_pct: number;
  mem_used_bytes: number;
  mem_total_bytes: number;
  disk_used_bytes: number;
  disk_total_bytes: number;
  load1: number;
  temp_c: number | null;
}

export interface AppMetricsResponse {
  app_id: string;
  resolution: number;
  from: number;
  to: number;
  app: MetricPoint[];
  host: HostPoint[];
}

export interface HostMetricsResponse {
  resolution: number;
  from: number;
  to: number;
  host: HostPoint[];
}

export interface DiskUsage {
  mount: string;
  used_bytes: number;
  total_bytes: number;
}

export type HostLive = Omit<HostPoint, "ts" | "resolution"> & {
  ts: number;
  uptime_secs: number;
  app_count: number;
  running_count: number;
  disks?: DiskUsage[];
};

export interface SnapshotEvent {
  host: HostLive;
  apps: AppSummary[];
}

export interface DeployEvent {
  app_id: string;
  deploy_id: string;
  status: Deploy["status"];
}

export interface ApiToken {
  id: string;
  name: string;
  token_prefix: string;
  scopes: string[];
  created_at: number;
  last_used_at: number | null;
}

export interface ApiTokenCreated {
  token: string;
  record: ApiToken;
}

export interface AuditEntry {
  id: string;
  at: number;
  actor: string;
  action: string;
  target: string;
  detail: string;
}

export interface SettingsEnvValue {
  key: string;
  value: string;
  secret: boolean;
  masked: boolean;
  description: string;
}

export interface SettingsEnv {
  env_file_path: string;
  restart_note: string;
  values: SettingsEnvValue[];
}

export interface UpdateInfo {
  current_version: string;
  latest_version: string | null;
  update_available: boolean;
  can_install: boolean;
  installing: boolean;
  asset_name: string | null;
  asset_size: number | null;
  release_url: string | null;
  published_at: string | null;
  release_notes: string;
  checked_at: number;
  auto_update: string;
  install_note: string | null;
  error: string | null;
}

export interface UpdateInstallResponse {
  from_version: string;
  to_version: string;
  message: string;
}

export interface FsListing {
  path: string | null;
  parent: string | null;
  roots: string[];
  entries: FsEntry[];
}

export interface CheckExecutableResponse extends ExecutableInfo {
  path: string;
}



// ---------------- Game services ----------------

export type GameInstallState = "installing" | "ready" | "failed" | "pending";

export interface GameTypeInfo {
  id: string;
  name: string;
  description: string;
  loader: string;
  available: boolean;
}

export interface GameMeta {
  games: GameTypeInfo[];
  roots: string[];
  default_root: string | null;
  backup_roots: string[];
  default_backup_root: string | null;
  platform: string;
  arch: string;
  java_provider: string;
  java_note: string;
}

export interface McVersionInfo {
  version: string;
  stable: boolean;
  java_major: number;
  loader_version: string;
}

export interface McVersionsResponse {
  versions: McVersionInfo[];
  recommended: string | null;
}

export interface EasyHorizonVersionInfo {
  version: string;
  latest_release: string;
  releases: string[];
}

export interface EasyHorizonVersionsResponse {
  versions: EasyHorizonVersionInfo[];
  recommended: string | null;
}

export interface LoaderVersionInfo {
  version: string;
  stable: boolean;
}

export interface LoaderVersionsResponse {
  versions: LoaderVersionInfo[];
}

export interface GameServerSummary {
  id: string;
  name: string;
  game: string;
  mc_version: string;
  loader: string;
  loader_version: string | null;
  java_major: number | null;
  java_path: string | null;
  server_dir: string;
  install_state: GameInstallState;
  install_error: string | null;
  memory_mb: number;
  xms_mb: number;
  custom_args: string;
  public_port: number;
  internal_port: number;
  desired_state: DesiredState;
  runtime: RuntimeStatus;
  memory_bytes: number;
  cpu_pct: number;
  mods_count: number;
  backup_enabled: boolean;
  backup_interval_hours: number;
  backup_count: number;
  backup_root: string | null;
  last_backup_at: number | null;
  last_backup_error: string | null;
  created_at: number;
  updated_at: number;
}

export interface HorizonUpdateStatus {
  state: string;
  message: string | null;
  started_at: number;
  finished_at: number | null;
}

export interface GameServerDetail extends GameServerSummary {
  install_log: string;
  motd: string;
  accept_eula: boolean;
  data_dir_env: string;
  app: AppDetail;
  horizon_update: HorizonUpdateStatus | null;
  horizon_release?: string | null;
}

export interface GameCreate {
  game?: string;
  loader?: string;
  name: string;
  root?: string | null;
  mc_version: string;
  memory_mb?: number;
  public_port?: number;
  accept_eula: boolean;
  motd?: string;
}

export interface GameUpdate {
  name?: string;
  memory_mb?: number;
  xms_mb?: number;
  custom_args?: string;
  public_port?: number;
  internal_port?: number;
  motd?: string;
  mc_version?: string;
  loader_version?: string;
  backup_enabled?: boolean;
  backup_interval_hours?: number;
  backup_count?: number;
  backup_root?: string;
}

export interface GameBackupFile {
  filename: string;
  size: number;
  created_at: number;
}

export interface GameBackupsResponse {
  dir: string;
  files: GameBackupFile[];
  last_backup_at: number | null;
  last_backup_error: string | null;
}

export interface GameModInfo {
  project_id: string;
  slug: string;
  title: string;
  version_id: string;
  version_number: string;
  filename: string;
  icon_url: string | null;
  auto_update: boolean;
  enabled: boolean | null;
  installed_at: number;
  updated_at: number;
  update_available: string | null;
}

export interface ModrinthSearchResult {
  project_id: string;
  slug: string;
  title: string;
  description: string;
  icon_url: string | null;
  downloads: number;
  author: string;
}

export interface ModSearchResponse {
  query: string;
  results: ModrinthSearchResult[];
}

export interface ModsUpdateResponse {
  updated: string[];
  failed: { project_id: string; message: string }[];
  mods: GameModInfo[];
}

export interface GameFileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified: number | null;
  editable: boolean;
}

export interface GameFileListing {
  path: string;
  parent: string | null;
  server_dir: string;
  entries: GameFileEntry[];
}

export interface GameFileRead {
  path: string;
  content: string;
  size: number;
  truncated: boolean;
}

export interface GameFileActionResponse {
  path: string;
  message: string;
}
