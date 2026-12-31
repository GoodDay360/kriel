# Kriel shared contract (v1)

This contract is owned by the lead. Backend and frontend build against it. JSON is snake_case.
Times are Unix epoch **milliseconds** unless a field ends in `_secs`. IDs are opaque strings.

## Repo layout

```
backend/                 Cargo workspace (members: crates/kriel, crates/kriel-testapp)
  .env.template          backend settings (KRIEL_*)
  crates/kriel/          server binary + library (binary name `kriel`)
  crates/kriel-testapp/  tiny process used by integration tests
frontend/                Vite + SolidJS app
  .env.template          VITE_* settings (public, baked into bundle)
  src/lib/types.ts       TypeScript mirror of this contract
  src/lib/env.ts         the ONLY module reading import.meta.env
docs/CONTRACT.md         this file
docs/openapi.yaml        informational OpenAPI snapshot (runtime serves utoipa at /api/openapi.json)
Dockerfile, docker-compose.yml, install.sh, install.ps1, kriel.service, com.kriel.kriel.plist
.github/workflows/build.yml
README.md
```

## Configuration (read-only in dashboard)

Backend `backend/.env` keys: `KRIEL_SERVER_HOST`, `KRIEL_SERVER_PORT`, `KRIEL_DATA_DIR`, `KRIEL_SECRET_KEY`,
`KRIEL_PUBLIC_PORT_RANGE`, `KRIEL_INTERNAL_PORT_RANGE`, `KRIEL_ALLOWED_ROOTS`,
`KRIEL_CORS_ORIGINS`, `KRIEL_SERVE_FRONTEND`, `KRIEL_COOKIE_SECURE`, `KRIEL_COOKIE_SAMESITE`,
`KRIEL_MAX_UPLOAD_SIZE`, `KRIEL_KEEP_RELEASES`, `KRIEL_METRICS_RETENTION`,
`KRIEL_LOG_RETENTION`, `KRIEL_LOG_LEVEL`, `KRIEL_ADMIN_USER`, `KRIEL_ADMIN_PASSWORD`.
(`KRIEL_ENV_FILE` is the only pre-config variable, used to locate the file.)

Frontend `frontend/.env` keys: `VITE_API_BASE_URL`, `VITE_DEFAULT_FLAVOR`, `VITE_DEFAULT_ACCENT`.
Empty API base = same origin as the page. (Vite's dev proxy always targets http://127.0.0.1:8080; no env var.)

## Errors

All non-2xx responses are JSON: `{ "error": { "code": "snake_case", "message": "human readable", "details": optional } }`.
Codes used: `bad_request`, `validation_error`, `unauthorized`, `forbidden`, `csrf_failed`, `not_found`,
`conflict`, `port_in_use`, `payload_too_large`, `rate_limited`, `entrypoint_required`, `internal_error`.
CORS headers (when the Origin is allowlisted) are added to *every* response including errors, SSE and preflights.

## Auth

- Session cookie `kriel_session` (HttpOnly, Path=/, SameSite Lax same-origin or None+Secure cross-origin).
- Every mutating request (`POST/PUT/PATCH/DELETE`) authenticated by cookie must send header
  `X-CSRF-Token` equal to the `csrf_token` returned by login/setup/me. `Authorization: Bearer <api token>`
  requests are exempt from CSRF and only allowed the scoped routes listed below.
- API tokens start with `kriel_` and are shown once. Scope `deploy` allows: `POST /api/deploys/upload`, `POST /api/deploys/fetch-url`,
  `POST /api/apps/{id}/deploys`, `POST /api/apps/{id}/deploys/path`, `POST /api/apps/{id}/rollback/{release_id}`,
  `GET /api/apps`, `GET /api/apps/{id}`, `GET /api/apps/{id}/deploys`, `GET /api/apps/{id}/deploys/{deploy_id}`,
  `GET /api/apps/{id}/releases`, `GET /api/meta`, `GET /api/health`.
- Login rate limit: 5 failed attempts per IP per 5 minutes -> 429 with `Retry-After`.
- The first account is the admin. Admin sessions can do everything and manage sub-users. Sub-users can use the
  features allowed by their permissions (`can_manage_users`, `can_delete_services`, `can_manage_services`,
  `can_manage_game_files`, `can_manage_tokens`, `can_manage_system`). Missing permissions return `403 forbidden`.
  The admin account cannot be edited or deleted through `/api/users`; managers cannot edit or delete themselves.

### Auth / meta endpoints

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/health` | – | `{ "status": "ok", "version": "0.1.0" }` (public) |
| GET | `/api/meta` | – | `Meta` (public; `authenticated`, `setup_required`, features, defaults, firewall text) |
| POST | `/api/auth/setup` | `{username,password}` | `AuthResponse`; only when no user exists (409 otherwise) |
| POST | `/api/auth/login` | `{username,password}` | `AuthResponse` |
| POST | `/api/auth/logout` | – | `{}` |
| GET | `/api/auth/me` | – | `AuthResponse` (401 if not logged in) |
| POST | `/api/auth/password` | `{current_password,new_password}` | `{}` |
| GET | `/api/users` | – | `UserAccount[]` (requires `can_manage_users`) |
| POST | `/api/users` | `UserCreate` | `UserAccount` (creates a sub-user; requires `can_manage_users`) |
| PATCH | `/api/users/{username}` | `UserUpdate` | `UserAccount` (reset password / change permissions) |
| DELETE | `/api/users/{username}` | – | `{}` (deletes sub-user and revokes sessions) |

```
UserInfo {
  username: string, role: "admin"|"subuser",
  can_manage_users, can_delete_services, can_manage_services,
  can_manage_game_files, can_manage_tokens, can_manage_system: boolean
}
UserAccount extends UserInfo { created_at: number }
UserCreate {
  username, password,
  can_manage_users?: boolean,              // default false
  can_delete_services?, can_manage_services?,
  can_manage_game_files?, can_manage_tokens?, can_manage_system?: boolean  // default true
}
UserUpdate {
  password?: string,
  can_manage_users?, can_delete_services?, can_manage_services?,
  can_manage_game_files?, can_manage_tokens?, can_manage_system?: boolean
}
AuthResponse { user: UserInfo, csrf_token: string }
Meta {
  version: string, setup_required: boolean, authenticated: boolean,
  features: {
    platform: "linux"|"macos"|"windows", arch: string,
    run_as_user: boolean, run_as_user_note?: string,
    resource_limits: boolean, limits_kind: "cgroup_v2"|"job_object"|"none", resource_limits_note?: string,
    systemd_import: boolean, cgroup_v2: boolean
  },
  defaults: {
    public_port_range: [number, number], internal_port_range: [number, number],
    next_public_port: number|null, keep_releases: number, max_upload_size: number,
    idle_timeout_secs: number, start_timeout_secs: number
  },
  firewall: {
    public_range_command: string, other_commands: [{name: string, command: string}],
    dashboard_note: string
  },
  env_file_path: string,
  data_dir: string      // KRIEL_DATA_DIR; host disk metrics track the filesystem containing this path
}
```

## Apps

`AppState = "stopped"|"asleep"|"starting"|"running"|"healthy"|"unhealthy"|"crashed"`.
`proxy_mode = "tcp"|"http"` (default `http`). `health_type = "none"|"tcp"|"http"` (default `tcp`).
`restart_policy = "never"|"on-failure"|"always"` (default `on-failure`). `desired_state = "running"|"stopped"`.

```
RuntimeStatus {
  state: AppState, reason: string|null, since: number,
  pid: number|null, started_at: number|null, ready_at: number|null,
  uptime_secs: number|null, cold_start_ms: number|null,
  current_release_id: string|null, current_release_version: number|null,
  restart_count: number, proxy_error: string|null
}
Limits { memory_mb: number|null, cpu_quota_pct: number|null }   // cpu_quota_pct 1..100*cores (100 = one core)
AppSummary {
  id, name, public_port: number, internal_port: number, proxy_mode, idle_sleep: boolean,
  idle_timeout_secs: number, desired_state, health_type,
  runtime: RuntimeStatus,
  public_port_in_range: boolean, port_warning: string|null,   // exact firewall command when outside range
  requests_per_sec: number, memory_bytes: number, cpu_pct: number, active_connections: number
}
AppDetail extends AppSummary {
  args_template: string, env_port_var: string, command: string|null, working_dir: string|null,
  data_dir: string, data_dir_env: string,          // e.g. "KRIEL_APP_DATA_DIR"
  website: string|null,                            // optional public site URL, e.g. "https://example.com"
  health_path: string|null, health_interval_secs: number, health_timeout_secs: number,
  health_failure_threshold: number, restart_policy, start_timeout_secs: number, grace_secs: number,
  run_as_user: string|null, limits: Limits,
  env_file_present: boolean,                        // <data_dir>/.env exists and is loaded at start
  feature_notes: [{ feature: string, message: string }], // e.g. run-as not supported on this OS
  created_at: number, updated_at: number
}
AppCreate {
  name: string,
  public_port?: number, internal_port?: number,   // omitted -> first free public in range / auto internal
  proxy_mode?: "tcp"|"http", idle_sleep?: boolean, idle_timeout_secs?: number,
  health_type?: "none"|"tcp"|"http", health_path?: string, health_interval_secs?: number,
  health_timeout_secs?: number, health_failure_threshold?: number,
  restart_policy?: "never"|"on-failure"|"always", start_timeout_secs?: number, grace_secs?: number,
  env_port_var?: string, args_template?: string, command?: string|null, working_dir?: string|null,
  data_dir?: string|null, run_as_user?: string|null, limits?: Limits,
  website?: string|null,                           // bare host gets https://; http(s) only
  env?: [{ key: string, value: string, is_secret?: boolean }]
}
AppUpdate = all AppCreate fields except `env`, all optional. Empty string clears nullable string fields
(command, working_dir, run_as_user, health_path, website). `limits` replaces the whole object. `data_dir` change
moves nothing; it just changes the folder used from then on.
```

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/apps` | – | `AppSummary[]` |
| POST | `/api/apps` | `AppCreate` | `AppDetail` (201) |
| GET | `/api/apps/{id}` | – | `AppDetail` |
| PATCH | `/api/apps/{id}` | `AppUpdate` | `AppDetail` (port/proxy-mode changes apply live) |
| DELETE | `/api/apps/{id}` | – | `{}` (stops app, removes releases, DB rows, data folder) |
| POST | `/api/apps/{id}/start` | – | `AppDetail` (sets desired_state running, starts, waits ready then returns; 503 on start failure) |
| POST | `/api/apps/{id}/stop` | – | `AppDetail` (sets desired_state stopped, graceful stop) |
| POST | `/api/apps/{id}/restart` | – | `AppDetail` (waits ready; 503 on failure) |
| GET | `/api/apps/{id}/events?limit=` | – | `StateEvent[]` newest first, default 100 |

`StateEvent { id, app_id, state: AppState, previous: AppState|null, reason: string|null, at: number }`.

## Env vars (per app)

Stored encrypted at rest when `is_secret`; API masks secret values as `"••••••••"` with `masked: true`.
Sending the mask back leaves the stored value unchanged. A `.env` file in the app's data folder
(`<data_dir>/.env`) is loaded on every start; dashboard values override it. Exported `.env` contains real values.

```
EnvVar { key: string, value: string, is_secret: boolean, masked: boolean, source: "dashboard"|"data_file"|"both" }
```
| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/apps/{id}/env` | – | `EnvVar[]` (dashboard vars + data-file-only vars; secret values masked by default). `?reveal=true` (admin session only, audited as `env.revealed`) returns real secret values with `masked:false`; the dashboard eye button uses this to view/edit an existing secret. |
| PUT | `/api/apps/{id}/env` | `{ items: [{key,value,is_secret}] }` | `EnvVar[]` (replaces dashboard set; mask value keeps old secret; restarts app if running) |
| POST | `/api/apps/{id}/env/import` | `{ content: string, replace?: boolean, secrets?: boolean }` | `EnvVar[]` (parses .env text; replace=true replaces dashboard set, else merges; restarts app if running) |
| GET | `/api/apps/{id}/env/export` | – | `text/plain` `.env` with real values (`Content-Disposition: attachment; filename="<name>.env"`) |

## Deploys, releases, uploads

```
UploadInfo {
  upload_id: string, kind: "executable"|"archive", filename: string, size: number, sha256: string,
  files: [{ path: string, size: number, kind: "file"|"dir"|"symlink", executable: boolean }],
  executables: [ExecutableInfo],
  suggested_entrypoint: string|null
}
ExecutableInfo { path, format: "elf"|"macho"|"pe"|"unknown", arch: string|null, compatible: boolean, recommended: boolean, warning: string|null }
Deploy {
  id, app_id, release_id: string|null, release_version: number|null, action: "deploy"|"rollback",
  status: "running"|"succeeded"|"failed", note: string|null, error: string|null,
  created_at, finished_at: number|null, log: DeployLogLine[]   // included in detail only (empty in list)
}
DeployLogLine { at: number, line: string }
Release {
  id, app_id, version: number, source_type: "upload"|"archive"|"path",
  executable_rel: string|null, executable_path: string|null, sha256, size: number,
  mtime: number|null,                             // executable file modification time (path sources: see when it changed)
  note: string|null, created_at: number, active: boolean, missing: boolean // path source file missing now
}
```

| Method | Path | Body | Response |
|---|---|---|---|
| POST | `/api/deploys/upload?filename=&kind=executable\|archive` | multipart (`file` + optional `kind`,`filename`) OR raw application/octet-stream | `UploadInfo` (streamed to disk; max size -> 413; archive validated+extracted safely) |
| POST | `/api/deploys/fetch-url` | `{ url, filename?, kind?: "executable"\|"archive" }` | `UploadInfo`; server downloads http(s) URL (max 5 redirects, size limit -> 413, network/HTTP errors -> 502 `fetch_failed`, bad URL -> 400 `validation_error`), then stages like an upload. In deploy token scope. |
| POST | `/api/apps/{id}/deploys` | `{ upload_id, entrypoint?: string, note?: string }` | `Deploy` (202; runs async; poll detail) |
| POST | `/api/apps/{id}/deploys/path` | `{ path: string, note?: string }` | `Deploy` (202; existing executable in place) |
| POST | `/api/apps/{id}/rollback/{release_id}` | – | `Deploy` (202; starts old release, switches on readiness) |
| GET | `/api/apps/{id}/deploys?limit=` | – | `Deploy[]` newest first (no log) |
| GET | `/api/apps/{id}/deploys/{deploy_id}` | – | `Deploy` with `log` |
| GET | `/api/apps/{id}/releases` | – | `Release[]` newest first |

Upload without `kind`: `.zip`, `.tar.gz`, `.tgz`, `.tar.xz` => archive, else executable. `POST /api/deploys/fetch-url` accepts only `http://`/`https://` URLs without embedded credentials, derives the filename from `filename` > `Content-Disposition` > URL path (fallback `download`), and returns the same `UploadInfo` shape.
If an archive has more than one compatible executable and `entrypoint` was not chosen, commit fails with
`400 entrypoint_required` and `details.executables` (the UI picks from the `UploadInfo` listing first).
Deploy semantics: if app is running, start candidate on a temporary internal port, wait ready, switch proxy
target, stop old process. On failure the old process keeps serving and deploy is `failed`, except when the
candidate exited on a port bind conflict (`Address already in use`): then Kriel stops the old process and retries
the candidate on the normal internal port, promoting it on success (or marking crashed and applying the restart
policy to restore the previous release if the retry fails).
If not running: start candidate, wait ready, then leave running (or asleep if app was asleep; stopped stays stopped).

## Logs, metrics, events

```
LogLine { seq: number, ts: number, app_id: string, stream: "stdout"|"stderr", line: string }
MetricPoint {
  ts: number, resolution: number,             // seconds per bucket (10, 60, 3600)
  req_count, err_count, bytes_in, bytes_out, active_conns, status: {[code:string]: number},
  lat_p50: number|null, lat_p95: number|null, lat_p99: number|null,   // ms
  cpu_pct: number, mem_bytes: number, open_fds: number, threads: number,
  uptime_secs: number, starts: number, cold_start_ms: number|null, sleep_events: number, wake_events: number
}
HostPoint {
  ts, resolution, cpu_pct, mem_used_bytes, mem_total_bytes, disk_used_bytes, disk_total_bytes,
  load1, temp_c: number|null
}
AppMetricsResponse { app_id: string, resolution: number, from: number, to: number, app: MetricPoint[], host: HostPoint[] }
Range = "15m"|"1h"|"24h"|"7d" (15m/1h -> 10s buckets; 24h -> 60s; 7d -> 3600s).
```

| Method | Path | Response |
|---|---|---|
| GET | `/api/apps/{id}/logs?stream=&search=&limit=&since_seq=` | `LogLine[]` oldest->newest (in-memory tail) |
| GET | `/api/apps/{id}/logs/stream?stream=&search=` | SSE `event: log`, `data: LogLine` (also `event: ready`) |
| GET | `/api/apps/{id}/logs/download?stream=&search=` | `text/plain` attachment |
| GET | `/api/apps/{id}/metrics?range=15m` | `AppMetricsResponse` |
| GET | `/api/host/metrics?range=15m` | `{resolution, from, to, host: HostPoint[]}` |
| GET | `/api/stream` | SSE: `event: snapshot` `data: { host: HostLive, apps: AppSummary[] }` immediately and every 2s; `event: state` `data: StateEvent`; `event: deploy` `data: { app_id, deploy_id, status }` |

`HostLive = HostPoint` minus ts/resolution plus `ts`, `uptime_secs`, `app_count`, `running_count`.
SSE frames use `event: <name>\ndata: <json>\n\n`; clients reconnect with fetch + `Last-Event-ID` ignored.

## Settings, tokens, audit, file browser

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/tokens` | – | `ApiToken[]` |
| POST | `/api/tokens` | `{ name, scopes?: ["deploy"] }` | `{ token: string, record: ApiToken }` (token shown once) |
| DELETE | `/api/tokens/{id}` | – | `{}` |
| GET | `/api/audit?limit=` | – | `AuditEntry[]` newest first |
| GET | `/api/settings/env` | – | `SettingsEnv { env_file_path, restart_note, values: [{ key, value, secret, masked, description }] }` |
| GET | `/api/fs/list?path=` | – | `FsListing { path: string|null, parent: string|null, roots: string[], entries: [{ name, path, is_dir, size, executable }] }` (only inside `KRIEL_ALLOWED_ROOTS`) |
| POST | `/api/fs/check-executable` | `{ path }` | `ExecutableInfo` (+ `path`) |

`ApiToken { id, name, token_prefix, scopes: string[], created_at, last_used_at: number|null }`.
`AuditEntry { id, at, actor, action, target, detail }`.
Settings secrets (`KRIEL_SECRET_KEY`, `KRIEL_ADMIN_PASSWORD`) are always masked `"••••••••"`; unset secret is `""`.

## Systemd import

```
SystemdProposed {
  name, unit_files: string[], public_port: number|null, internal_port: number|null,
  executable_path: string, args_template: string, working_dir: string|null, run_as_user: string|null,
  idle_sleep: boolean, idle_timeout_secs: number, proxy_mode: "tcp", env: [{key,value,is_secret:false}],
  warnings: string[]
}
```
| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/import/systemd` | – | `{ available: boolean, note: string, scan_dir: string, units: SystemdProposed[], warnings: string[] }` |
| POST | `/api/import/systemd` | `{ names: string[] }` | `{ created: AppSummary[], errors: [{ name, message }] }` |

Import creates each app, applies env, records the existing path as release v1 and starts it (always-on).
CLI: `kriel import-systemd [--dir <dir>] [--apply] [--json]`. The dashboard has no import page; import is CLI/REST API only.

## SQLite schema (migrations embedded)

`schema_migrations(version, applied_at)`; `meta(key, value)`; `users(username PK, password_hash, role, can_manage_users, can_delete_services, can_manage_services, can_manage_game_files, can_manage_tokens, can_manage_system, created_at)`;
`sessions(token_hash PK, csrf_token, username, created_at, expires_at)`;
`api_tokens(id PK, name, token_hash UNIQUE, token_prefix, scopes_json, created_at, last_used_at)`;
`apps(id PK, name UNIQUE, public_port UNIQUE, internal_port UNIQUE, host_bind, proxy_mode, idle_sleep,
idle_timeout_secs, health_type, health_path, health_interval_secs, health_timeout_secs,
health_failure_threshold, restart_policy, start_timeout_secs, grace_secs, env_port_var, args_template,
command, working_dir, data_dir, run_as_user, limits_json, desired_state, current_release_id,
created_at, updated_at)`;
`app_env(app_id, key, value_enc, is_secret, updated_at, PK(app_id,key))`;
`releases(id PK, app_id, version, source_type, executable_rel, executable_path, sha256, size, mtime, note,
created_at, UNIQUE(app_id,version))`;
`deploys(id PK, app_id, release_id, action, status, note, error, created_at, finished_at)`;
`deploy_logs(id AUTOINCREMENT, deploy_id, at, line)`;
`state_history(id AUTOINCREMENT, app_id, state, previous, reason, at)`;
`audit_log(id AUTOINCREMENT, at, actor, action, target, detail)`;
`metrics(app_id, ts, resolution, req_count, err_count, bytes_in, bytes_out, active_conns, status_json,
lat_p50, lat_p95, lat_p99, cpu_pct, mem_bytes, open_fds, threads, uptime_secs, starts, cold_start_ms,
sleep_events, wake_events, PK(app_id, ts, resolution))`;
`host_metrics(ts, resolution, cpu_pct, mem_used, mem_total, disk_used, disk_total, load1, temp_c,
PK(ts,resolution))`.
Indexes on app-scoped time columns. All timestamps are epoch ms.
