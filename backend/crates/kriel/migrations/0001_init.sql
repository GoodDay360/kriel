CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    username TEXT PRIMARY KEY,
    password_hash TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    csrf_token TEXT NOT NULL,
    username TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS api_tokens (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    scopes_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE TABLE IF NOT EXISTS apps (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    public_port INTEGER NOT NULL UNIQUE,
    internal_port INTEGER NOT NULL UNIQUE,
    host_bind TEXT NOT NULL DEFAULT '0.0.0.0',
    proxy_mode TEXT NOT NULL DEFAULT 'http',
    idle_sleep INTEGER NOT NULL DEFAULT 1,
    idle_timeout_secs INTEGER NOT NULL DEFAULT 600,
    health_type TEXT NOT NULL DEFAULT 'tcp',
    health_path TEXT,
    health_interval_secs INTEGER NOT NULL DEFAULT 15,
    health_timeout_secs INTEGER NOT NULL DEFAULT 3,
    health_failure_threshold INTEGER NOT NULL DEFAULT 3,
    restart_policy TEXT NOT NULL DEFAULT 'on-failure',
    start_timeout_secs INTEGER NOT NULL DEFAULT 30,
    grace_secs INTEGER NOT NULL DEFAULT 10,
    env_port_var TEXT NOT NULL DEFAULT 'PORT',
    args_template TEXT NOT NULL DEFAULT '',
    command TEXT,
    working_dir TEXT,
    data_dir TEXT NOT NULL,
    run_as_user TEXT,
    limits_json TEXT NOT NULL DEFAULT '{}',
    desired_state TEXT NOT NULL DEFAULT 'running',
    current_release_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_env (
    app_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value_enc TEXT NOT NULL,
    is_secret INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (app_id, key),
    FOREIGN KEY (app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS releases (
    id TEXT PRIMARY KEY,
    app_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    source_type TEXT NOT NULL,
    executable_rel TEXT,
    executable_path TEXT,
    sha256 TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime INTEGER,
    note TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE (app_id, version),
    FOREIGN KEY (app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS deploys (
    id TEXT PRIMARY KEY,
    app_id TEXT NOT NULL,
    release_id TEXT,
    action TEXT NOT NULL,
    status TEXT NOT NULL,
    note TEXT,
    error TEXT,
    created_at INTEGER NOT NULL,
    finished_at INTEGER,
    FOREIGN KEY (app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS deploy_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    deploy_id TEXT NOT NULL,
    at INTEGER NOT NULL,
    line TEXT NOT NULL,
    FOREIGN KEY (deploy_id) REFERENCES deploys(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS state_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    app_id TEXT NOT NULL,
    state TEXT NOT NULL,
    previous TEXT,
    reason TEXT,
    at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    detail TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS metrics (
    app_id TEXT NOT NULL,
    ts INTEGER NOT NULL,
    resolution INTEGER NOT NULL,
    req_count INTEGER NOT NULL DEFAULT 0,
    err_count INTEGER NOT NULL DEFAULT 0,
    bytes_in INTEGER NOT NULL DEFAULT 0,
    bytes_out INTEGER NOT NULL DEFAULT 0,
    active_conns REAL NOT NULL DEFAULT 0,
    status_json TEXT NOT NULL DEFAULT '{}',
    lat_p50 REAL,
    lat_p95 REAL,
    lat_p99 REAL,
    cpu_pct REAL NOT NULL DEFAULT 0,
    mem_bytes INTEGER NOT NULL DEFAULT 0,
    open_fds INTEGER NOT NULL DEFAULT 0,
    threads INTEGER NOT NULL DEFAULT 0,
    uptime_secs INTEGER NOT NULL DEFAULT 0,
    starts INTEGER NOT NULL DEFAULT 0,
    cold_start_ms INTEGER,
    sleep_events INTEGER NOT NULL DEFAULT 0,
    wake_events INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (app_id, ts, resolution)
);

CREATE TABLE IF NOT EXISTS host_metrics (
    ts INTEGER NOT NULL,
    resolution INTEGER NOT NULL,
    cpu_pct REAL NOT NULL DEFAULT 0,
    mem_used INTEGER NOT NULL DEFAULT 0,
    mem_total INTEGER NOT NULL DEFAULT 0,
    disk_used INTEGER NOT NULL DEFAULT 0,
    disk_total INTEGER NOT NULL DEFAULT 0,
    load1 REAL NOT NULL DEFAULT 0,
    temp_c REAL,
    PRIMARY KEY (ts, resolution)
);

CREATE INDEX IF NOT EXISTS idx_state_history_app_at ON state_history(app_id, at DESC);
CREATE INDEX IF NOT EXISTS idx_metrics_app_ts ON metrics(app_id, resolution, ts DESC);
CREATE INDEX IF NOT EXISTS idx_metrics_ts ON metrics(resolution, ts);
CREATE INDEX IF NOT EXISTS idx_host_metrics_ts ON host_metrics(resolution, ts);
CREATE INDEX IF NOT EXISTS idx_deploys_app_at ON deploys(app_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_deploy_logs_deploy ON deploy_logs(deploy_id, id);
CREATE INDEX IF NOT EXISTS idx_releases_app_version ON releases(app_id, version DESC);
CREATE INDEX IF NOT EXISTS idx_audit_at ON audit_log(at DESC);
CREATE INDEX IF NOT EXISTS idx_state_history_at ON state_history(at);
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions(expires_at);
