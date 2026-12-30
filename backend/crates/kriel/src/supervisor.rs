use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::error::ApiError;
use crate::exec_check;
use crate::logs::LogStore;
use crate::metrics::{MetricsAcc, bucket_ms, cutoffs};
use crate::models::*;
use crate::platform;
use crate::proxy::{self, BindError, ProxyHandle};
use crate::state::{AppState as ServerState, ServerEvent};

#[derive(Clone, Debug)]
pub struct ExitInfo {
    pub success: bool,
    pub code: Option<i32>,
}

fn game_pid_file(state: &ServerState, app_id: &str) -> PathBuf {
    state.config.data_dir.join("run").join(format!("{app_id}.pid"))
}

fn write_game_pid_file(path: &Path, pid: u32) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, pid.to_string());
}

fn remove_game_pid_if_matches(path: &Path, pid: u32) {
    if let Ok(text) = std::fs::read_to_string(path) {
        if text.trim() == pid.to_string() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Debug)]
pub struct ProcessCtl {
    pub pid: u32,
    pub generation: u64,
    pub exit_rx: watch::Receiver<Option<ExitInfo>>,
    pub platform: platform::PlatformHandle,
    pub started_at: i64,
    pub intentional: AtomicBool,
    pub release_id: String,
    pub port: u16,
    pub stdin: tokio::sync::Mutex<Option<tokio::process::ChildStdin>>,
}

struct RuntimeInner {
    status: RuntimeStatus,
    process: Option<Arc<ProcessCtl>>,
    last_activity_ms: i64,
    health_failures: u32,
    health_checked_at: i64,
    restart_window: Vec<i64>,
    restart_epoch: u64,
    crash_loop: bool,
}

pub struct AppRuntime {
    pub app_id: String,
    pub logs: LogStore,
    pub metrics: MetricsAcc,
    /// Serializes lifecycle operations (start/stop/restart/deploy/rebind) per app.
    pub op_lock: tokio::sync::Mutex<()>,
    /// Proxy requests hold a read guard for their lifetime; idle sleep takes a write guard.
    pub gate: Arc<tokio::sync::RwLock<()>>,
    pub proxy: tokio::sync::Mutex<Option<ProxyHandle>>,
    pub target_port: Arc<AtomicU16>,
    inner: RwLock<RuntimeInner>,
    status_tx: watch::Sender<RuntimeStatus>,
    process_sampler: Mutex<platform::ProcessSampler>,
    state_weak: Weak<ServerState>,
    next_gen: AtomicU64,
}

impl AppRuntime {
    fn new(app_id: &str, log_dir: &Path, initial: RuntimeStatus, state_weak: Weak<ServerState>) -> Arc<Self> {
        let (status_tx, _) = watch::channel(initial.clone());
        Arc::new(AppRuntime {
            app_id: app_id.to_string(),
            logs: LogStore::new(app_id, log_dir),
            metrics: MetricsAcc::new(now_ms()),
            op_lock: tokio::sync::Mutex::new(()),
            gate: Arc::new(tokio::sync::RwLock::new(())),
            proxy: tokio::sync::Mutex::new(None),
            target_port: Arc::new(AtomicU16::new(0)),
            inner: RwLock::new(RuntimeInner {
                status: initial,
                process: None,
                last_activity_ms: now_ms(),
                health_failures: 0,
                health_checked_at: 0,
                restart_window: Vec::new(),
                restart_epoch: 0,
                crash_loop: false,
            }),
            status_tx,
            process_sampler: Mutex::new(platform::ProcessSampler::new()),
            state_weak,
            next_gen: AtomicU64::new(0),
        })
    }

    pub fn upgrade_state(&self) -> Result<Arc<ServerState>, ()> {
        self.state_weak.upgrade().ok_or(())
    }

    pub fn status(&self) -> RuntimeStatus {
        let mut s = self.inner.read().unwrap_or_else(|e| e.into_inner()).status.clone();
        s.uptime_secs = match (&s.started_at, s.state) {
            (Some(st), stt) if stt.is_ready() || stt == AppState::Starting || stt == AppState::Unhealthy => {
                Some(((now_ms() - *st).max(0) / 1000) as u64)
            }
            _ => None,
        };
        s
    }

    pub fn is_ready(&self) -> bool {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).status.state.is_ready()
    }

    pub fn touch_activity(&self, now: i64) {
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.last_activity_ms = now;
    }

    pub fn state_name(&self) -> AppState {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).status.state
    }

    fn next_generation(&self) -> u64 {
        self.next_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn set_proxy_error(&self, err: Option<String>) {
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if inner.status.proxy_error != err {
            inner.status.proxy_error = err;
            let _ = self.status_tx.send(inner.status.clone());
        }
    }
}

pub struct AppManager {
    state: Weak<ServerState>,
    runtimes: RwLock<HashMap<String, Arc<AppRuntime>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    pub shutting_down: AtomicBool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartTrigger {
    Boot,
    Wake,
    Manual,
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestartDecision {
    Never,
    Restart { delay_ms: u64, token: u64 },
    CrashLoop,
}

impl AppManager {
    pub fn new(state: Weak<ServerState>) -> Self {
        AppManager {
            state,
            runtimes: RwLock::new(HashMap::new()),
            tasks: Mutex::new(Vec::new()),
            shutting_down: AtomicBool::new(false),
        }
    }

    fn state(&self) -> Result<Arc<ServerState>, ApiError> {
        self.state.upgrade().ok_or_else(|| ApiError::internal("server state is shutting down"))
    }

    pub fn get_runtime(&self, app_id: &str) -> Option<Arc<AppRuntime>> {
        self.runtimes.read().unwrap_or_else(|e| e.into_inner()).get(app_id).cloned()
    }

    pub fn all_runtimes(&self) -> Vec<Arc<AppRuntime>> {
        self.runtimes.read().unwrap_or_else(|e| e.into_inner()).values().cloned().collect()
    }

    pub fn counts(&self) -> (usize, usize) {
        let rts = self.runtimes.read().unwrap_or_else(|e| e.into_inner());
        let running = rts.values().filter(|r| r.is_ready()).count();
        (rts.len(), running)
    }

    fn initial_status(state: &ServerState, app: &AppRecord) -> RuntimeStatus {
        let mut st = RuntimeStatus::stopped();
        st.current_release_id = app.current_release_id.clone();
        st.current_release_version = app
            .current_release_id
            .as_ref()
            .and_then(|rid| state.db.get_release(rid).ok().flatten())
            .map(|r| r.version);
        st
    }

    /// Create the runtime object for an app if it does not exist yet.
    pub fn ensure_runtime(&self, app: &AppRecord) -> Arc<AppRuntime> {
        if let Some(rt) = self.get_runtime(&app.id) {
            return rt;
        }
        let state = self.state.upgrade();
        let initial = match &state {
            Some(s) => Self::initial_status(s, app),
            None => {
                let mut st = RuntimeStatus::stopped();
                st.current_release_id = app.current_release_id.clone();
                st
            }
        };
        let initial = if app.current_release_id.is_none() {
            let mut st = initial;
            st.state = AppState::Stopped;
            st.reason = Some("no release deployed yet".to_string());
            st
        } else if app.desired_state == DesiredState::Running && app.idle_sleep {
            // A running idle-sleep app starts asleep until the first request wakes it.
            let already = state.as_ref().and_then(|s| s.db.list_state_events(&app.id, 1).ok()).and_then(|v| v.first().cloned());
            let mut st = initial;
            st.state = AppState::Asleep;
            st.reason = Some("idle sleep: waiting for first request".to_string());
            st.since = already.map(|e| e.at).unwrap_or_else(now_ms);
            st
        } else {
            initial
        };
        let rt = AppRuntime::new(&app.id, &self.logs_dir(), initial, self.state.clone());
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        let mut map = self.runtimes.write().unwrap_or_else(|e| e.into_inner());
        map.entry(app.id.clone()).or_insert(rt).clone()
    }

    fn logs_dir(&self) -> PathBuf {
        self.state.upgrade().map(|s| s.logs_dir()).unwrap_or_else(|| PathBuf::from("logs"))
    }

    /// Bind every app's proxy and start always-on apps. Idle-sleep apps begin asleep.
    pub async fn startup(self: &Arc<Self>) -> Result<(), String> {
        let state = self.state.upgrade().ok_or_else(|| "state unavailable".to_string())?;
        let apps = state.db.list_apps().map_err(|e| format!("cannot list apps: {e}"))?;
        for app in &apps {
            self.ensure_runtime(app);
        }
        for app in &apps {
            let rt = self.ensure_runtime(app);
            let prev_asleep = rt.state_name() == AppState::Asleep;
            match proxy::bind_proxy(&state, &rt, &app.host_bind, app.public_port, app.proxy_mode, rt.target_port.clone()).await {
                Ok(handle) => {
                    *rt.proxy.lock().await = Some(handle);
                    rt.set_proxy_error(None);
                }
                Err(e) => {
                    tracing::error!("app '{}': {}", app.name, e.message);
                    rt.set_proxy_error(Some(e.message));
                }
            }
            if app.desired_state == DesiredState::Running {
                if app.idle_sleep {
                    if !prev_asleep {
                        self.set_state(&rt, AppState::Asleep, Some("idle sleep: waiting for first request".into()));
                    } else {
                        // Record the initial asleep state once so recent events exist.
                        let has_events = state.db.list_state_events(&app.id, 1).map(|v| !v.is_empty()).unwrap_or(false);
                        if !has_events {
                            self.set_state(&rt, AppState::Asleep, Some("idle sleep: waiting for first request".into()));
                        }
                    }
                } else {
                    let mgr = self.clone();
                    let id = app.id.clone();
                    tokio::spawn(async move {
                        if let Err(e) = mgr.ensure_awake(&id).await {
                            tracing::warn!("boot start of '{id}' failed: {}", e.message);
                        }
                    });
                }
            } else {
                let has_events = state.db.list_state_events(&app.id, 1).map(|v| !v.is_empty()).unwrap_or(false);
                if !has_events {
                    self.set_state(&rt, AppState::Stopped, Some("created".into()));
                }
            }
        }
        // Background loops
        let mut tasks = self.tasks.lock().unwrap();
        let mgr = self.clone();
        tasks.push(tokio::spawn(async move { mgr.health_loop().await }));
        let mgr = self.clone();
        tasks.push(tokio::spawn(async move { mgr.idle_loop().await }));
        let mgr = self.clone();
        tasks.push(tokio::spawn(async move { mgr.collector_loop().await }));
        // Clean uploads left over from a previous run (older than 24h at startup).
        let uploads = state.uploads_dir();
        if let Ok(rd) = std::fs::read_dir(&uploads) {
            for e in rd.flatten() {
                if let Ok(meta) = e.metadata() {
                    if meta.modified().ok().and_then(|m| m.elapsed().ok()).map(|d| d.as_secs() > 24 * 3600).unwrap_or(false) {
                        let _ = std::fs::remove_dir_all(e.path());
                    }
                }
            }
        }
        Ok(())
    }

    fn set_state(&self, rt: &Arc<AppRuntime>, new_state: AppState, reason: Option<String>) -> RuntimeStatus {
        let state = self.state.upgrade();
        let now = now_ms();
        let (prev, changed, event_id, status_after) = {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            let prev = inner.status.state;
            let changed = prev != new_state;
            let reason_same = inner.status.reason == reason;
            inner.status.state = new_state;
            inner.status.reason = reason.clone();
            if changed {
                inner.status.since = now;
            }
            let status_after = inner.status.clone();
            let mut event_id = None;
            if changed {
                if let Some(s) = &state {
                    if let Ok(id) = s.db.add_state_event(&rt.app_id, new_state, Some(prev), reason.as_deref(), now) {
                        event_id = Some(id);
                    }
                }
            }
            if changed || !reason_same {
                let _ = rt.status_tx.send(status_after.clone());
            }
            (prev, changed, event_id, status_after)
        };
        if changed {
            if let (Some(s), Some(id)) = (&state, event_id) {
                s.emit(ServerEvent::State(StateEvent {
                    id,
                    app_id: rt.app_id.clone(),
                    state: new_state,
                    previous: Some(prev),
                    reason: reason.clone(),
                    at: now,
                }));
            }
        }
        status_after
    }

    pub fn runtime_status(&self, app_id: &str) -> RuntimeStatus {
        self.get_runtime(app_id).map(|rt| rt.status()).unwrap_or_else(RuntimeStatus::stopped)
    }

    // ---------------- summary / detail builders ----------------

    pub fn app_summary(&self, state: &ServerState, app: &AppRecord) -> AppSummary {
        let runtime = self.runtime_status(&app.id);
        let (req_s, mem, cpu, active) = self.get_runtime(&app.id).map(|rt| rt.metrics.summary(now_ms())).unwrap_or((0.0, 0, 0.0, 0));
        let (pmin, pmax) = state.config.public_port_range;
        let in_range = app.public_port >= pmin && app.public_port <= pmax;
        let port_warning = if in_range {
            None
        } else {
            let fw = exec_check::host_firewall_command(state.config.public_port_range, Some(app.public_port));
            Some(format!(
                "Public port {} is outside KRIEL_PUBLIC_PORT_RANGE {}-{}. To expose it, allow the port once: {}",
                app.public_port, pmin, pmax, fw.public_range_command
            ))
        };
        AppSummary {
            id: app.id.clone(),
            name: app.name.clone(),
            public_port: app.public_port,
            internal_port: app.internal_port,
            proxy_mode: app.proxy_mode,
            idle_sleep: app.idle_sleep,
            idle_timeout_secs: app.idle_timeout_secs,
            desired_state: app.desired_state,
            health_type: app.health_type,
            runtime,
            public_port_in_range: in_range,
            port_warning,
            requests_per_sec: req_s,
            memory_bytes: mem,
            cpu_pct: cpu,
            active_connections: active,
        }
    }

    pub fn app_detail(&self, state: &ServerState, app: &AppRecord) -> AppDetail {
        let summary = self.app_summary(state, app);
        let mut notes = Vec::new();
        if !platform::RUN_AS_SUPPORTED && app.run_as_user.is_some() {
            notes.push(FeatureNote { feature: "run_as_user".into(), message: platform::features().run_as_user_note.unwrap_or_else(|| "Run-as user is not supported on this OS.".into()) });
        }
        if !platform::LIMITS_SUPPORTED && (app.limits.memory_mb.is_some() || app.limits.cpu_quota_pct.is_some()) {
            notes.push(FeatureNote { feature: "resource_limits".into(), message: platform::features().resource_limits_note.unwrap_or_else(|| "Resource limits are not supported on this OS.".into()) });
        }
        let env_file_present = Path::new(&app.data_dir).join(".env").is_file();
        AppDetail {
            summary,
            args_template: app.args_template.clone(),
            env_port_var: app.env_port_var.clone(),
            command: app.command.clone(),
            working_dir: app.working_dir.clone(),
            data_dir: app.data_dir.clone(),
            data_dir_env: "KRIEL_APP_DATA_DIR".into(),
            website: app.website.clone(),
            health_path: app.health_path.clone(),
            health_interval_secs: app.health_interval_secs,
            health_timeout_secs: app.health_timeout_secs,
            health_failure_threshold: app.health_failure_threshold,
            restart_policy: app.restart_policy,
            start_timeout_secs: app.start_timeout_secs,
            grace_secs: app.grace_secs,
            run_as_user: app.run_as_user.clone(),
            limits: app.limits.clone(),
            env_file_present,
            feature_notes: notes,
            created_at: app.created_at,
            updated_at: app.updated_at,
        }
    }

    // ---------------- port helpers ----------------

    pub fn used_ports(&self, state: &ServerState, exclude_app: Option<&str>) -> Vec<(u16, u16)> {
        state
            .db
            .list_apps()
            .unwrap_or_default()
            .into_iter()
            .filter(|a| Some(a.id.as_str()) != exclude_app)
            .map(|a| (a.public_port, a.internal_port))
            .collect()
    }

    fn os_port_free(bind: &str, port: u16) -> bool {
        std::net::TcpListener::bind((bind, port)).is_ok()
    }

    pub fn next_public_port(&self, state: &ServerState) -> Option<u16> {
        let used: Vec<u16> = self.used_ports(state, None).into_iter().map(|(p, _)| p).collect();
        let (start, end) = state.config.public_port_range;
        for p in start..=end {
            if !used.contains(&p) && Self::os_port_free("0.0.0.0", p) {
                return Some(p);
            }
        }
        None
    }

    pub fn next_internal_port(&self, state: &ServerState, extra_used: &[u16]) -> Option<u16> {
        let mut used: Vec<u16> = self.used_ports(state, None).into_iter().map(|(_, i)| i).collect();
        used.extend_from_slice(extra_used);
        let (start, end) = state.config.internal_port_range;
        for p in start..=end {
            if !used.contains(&p) && Self::os_port_free("127.0.0.1", p) {
                return Some(p);
            }
        }
        None
    }

    // ---------------- environment + process spawning ----------------

    fn validate_env_key(k: &str) -> bool {
        let mut chars = k.chars();
        match chars.next() {
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
            _ => return false,
        }
        chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    fn base_env(run_as: bool) -> BTreeMap<String, String> {
        let mut env = BTreeMap::new();
        let keys: &[&str] = if cfg!(windows) {
            &["PATH", "SystemRoot", "windir", "SystemDrive", "ComSpec", "PATHEXT", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE"]
        } else {
            &["PATH", "HOME", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR", "TEMP", "TMP", "USER", "LOGNAME"]
        };
        for k in keys {
            if run_as && ["HOME", "USER", "LOGNAME"].contains(k) {
                continue;
            }
            if let Ok(v) = std::env::var(k) {
                env.insert((*k).to_string(), v);
            }
        }
        if !env.contains_key("PATH") {
            let default_path = if cfg!(windows) { r"C:\Windows\System32;C:\Windows" } else { "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" };
            env.insert("PATH".into(), default_path.into());
        }
        env
    }

    fn split_args(template: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut has = false;
        for c in template.chars() {
            match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    } else {
                        cur.push(c);
                    }
                }
                None => {
                    if c == '"' || c == '\'' {
                        quote = Some(c);
                        has = true;
                    } else if c.is_whitespace() {
                        if has || !cur.is_empty() {
                            out.push(std::mem::take(&mut cur));
                            has = false;
                        }
                    } else {
                        cur.push(c);
                    }
                }
            }
        }
        if has || !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    fn render_args(template: &str, port: u16, data_dir: &str) -> Vec<String> {
        Self::split_args(template)
            .into_iter()
            .map(|a| a.replace("{port}", &port.to_string()).replace("{host}", "127.0.0.1").replace("{data_dir}", data_dir))
            .collect()
    }

    fn resolve_target(state: &ServerState, app: &AppRecord, release: &ReleaseRecord, port: u16) -> Result<(PathBuf, Vec<String>, PathBuf, BTreeMap<String, String>), String> {
        let release_dir = state.releases_dir().join(&app.id).join(&release.id);
        let args = Self::render_args(&app.args_template, port, &app.data_dir);
        let mut env = Self::base_env(app.run_as_user.is_some());

        // 1. `<data_dir>/.env` is loaded at every start.
        let data_env = Path::new(&app.data_dir).join(".env");
        if data_env.is_file() {
            let iter = dotenvy::from_path_iter(&data_env).map_err(|e| format!("cannot read {}: {e}", data_env.display()))?;
            for item in iter {
                let (k, v) = item.map_err(|e| format!("cannot parse {}: {e}", data_env.display()))?;
                env.insert(k, v);
            }
        }
        // 2. Dashboard env vars override the file.
        for (k, enc, _secret) in state.db.get_app_env(&app.id).map_err(|e| format!("cannot load env vars: {e}"))? {
            if !Self::validate_env_key(&k) {
                return Err(format!("invalid env var name '{k}' stored in the dashboard"));
            }
            let val = state.crypto.decrypt(&enc).ok_or_else(|| format!("cannot decrypt env var '{k}' (wrong KRIEL_SECRET_KEY?)"))?;
            env.insert(k, val);
        }
        // 3. Kriel-injected variables always win; apps must bind 127.0.0.1 on the internal port.
        let port_s = port.to_string();
        env.insert("PORT".into(), port_s.clone());
        if !app.env_port_var.is_empty() && app.env_port_var != "PORT" {
            env.insert(app.env_port_var.clone(), port_s);
        }
        env.insert("HOST".into(), "127.0.0.1".into());
        env.insert("KRIEL_APP_DATA_DIR".into(), app.data_dir.clone());
        env.insert("KRIEL_APP_ID".into(), app.id.clone());

        // Executable + working directory
        let override_cmd = app.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let (program, default_cwd) = if let Some(cmd) = override_cmd {
            let cwd = if release.source_type == SourceType::Path {
                app.executable_or_release_dir(state, release).unwrap_or_else(|| PathBuf::from(&app.data_dir))
            } else if release_dir.is_dir() {
                release_dir.clone()
            } else {
                PathBuf::from(&app.data_dir)
            };
            (PathBuf::from(cmd), cwd)
        } else {
            match release.source_type {
                SourceType::Path => {
                    let p = release.executable_path.clone().ok_or_else(|| "path release has no executable path".to_string())?;
                    let pb = PathBuf::from(p);
                    let cwd = pb.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
                    (pb, cwd)
                }
                SourceType::Upload | SourceType::Archive => {
                    let rel = release.executable_rel.clone().ok_or_else(|| "release has no entrypoint".to_string())?;
                    let pb = release_dir.join(&rel);
                    (pb, release_dir.clone())
                }
            }
        };
        let cwd = app.working_dir.as_deref().filter(|s| !s.trim().is_empty()).map(PathBuf::from).unwrap_or(default_cwd);
        if !cwd.is_dir() {
            return Err(format!("working directory {} does not exist", cwd.display()));
        }
        if override_cmd.is_none() {
            if !program.exists() {
                return Err(format!("executable {} does not exist (deleted or release folder missing?)", program.display()));
            }
            if !program.is_file() {
                return Err(format!("executable {} is not a file", program.display()));
            }
        } else if program.components().count() > 1 || program.is_absolute() {
            if !program.is_file() {
                return Err(format!("command {} does not exist or is not executable", program.display()));
            }
        }
        Ok((program, args, cwd, env))
    }

    /// Spawn a process for `release` on `port`, attach log pumps and the reaper.
    /// The process is NOT set as the runtime's current process yet; callers promote it.
    pub async fn spawn_candidate(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        app: &AppRecord,
        rt: &Arc<AppRuntime>,
        release: &ReleaseRecord,
        port: u16,
        log_target: &str,
    ) -> Result<Arc<ProcessCtl>, String> {
        let (program, args, cwd, env) = Self::resolve_target(state, app, release, port)?;
        std::fs::create_dir_all(&app.data_dir).map_err(|e| format!("cannot create data folder {}: {e}", app.data_dir))?;
        if let Some(user) = app.run_as_user.as_deref() {
            platform::prepare_run_as_data_dir(&app.data_dir, user)?;
        }
        tracing::debug!("[{}] starting {} {:?} in {} on port {port}", app.name, program.display(), args, cwd.display());
        let _ = log_target;
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&args)
            .current_dir(&cwd)
            .env_clear()
            .envs(&env)
            .stdin(if app.kind == "game" { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::configure_command(&mut cmd, app.run_as_user.as_deref())?;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err("Kriel is shutting down".into());
        }
        let mut child: Child = tokio::process::Command::from(cmd)
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    format!(
                        "failed to spawn {}: {e} (check that the executable bit is set and that KRIEL_DATA_DIR is not mounted noexec; NTFS/FAT/external mounts need exec permission)",
                        program.display()
                    )
                } else {
                    format!("failed to spawn {}: {e}", program.display())
                }
            })?;
        let pid = child.id().ok_or_else(|| "spawned process has no pid".to_string())?;
        let stdin = child.stdin.take();
        let pid_file = if app.kind == "game" {
            let pf = game_pid_file(state, &app.id);
            write_game_pid_file(&pf, pid);
            Some(pf)
        } else {
            None
        };
        let gen = rt.next_generation();
        let started_at = now_ms();
        let (exit_tx, exit_rx) = watch::channel(None);
        let (platform_handle, limit_warning) = platform::after_spawn(pid, &app.id, gen, &app.limits);
        if let Some(w) = limit_warning {
            tracing::warn!("[{}] {w}", app.name);
            rt.logs.push("stderr", &format!("kriel: warning: {w}"));
        }
        let ctl = Arc::new(ProcessCtl {
            pid,
            generation: gen,
            exit_rx,
            platform: platform_handle,
            started_at,
            intentional: AtomicBool::new(false),
            release_id: release.id.clone(),
            port,
            stdin: tokio::sync::Mutex::new(stdin),
        });
        if let Some(out) = child.stdout.take() {
            let rt2 = rt.clone();
            tokio::spawn(async move { pump_stream(rt2, out, "stdout").await; });
        }
        if let Some(err) = child.stderr.take() {
            let rt2 = rt.clone();
            tokio::spawn(async move { pump_stream(rt2, err, "stderr").await; });
        }
        let mgr = self.clone();
        let rt2 = rt.clone();
        let ctl2 = ctl.clone();
        tokio::spawn(async move {
            let info = match child.wait().await {
                Ok(s) => ExitInfo { success: s.success(), code: s.code() },
                Err(_) => ExitInfo { success: false, code: None },
            };
            if let Some(pf) = &pid_file {
                remove_game_pid_if_matches(pf, pid);
            }
            let _ = exit_tx.send(Some(info.clone()));
            // If Kriel is shutting down or the process was never promoted, the exit handler
            // simply sees that it is not the current process and ignores it.
            let _ = &ctl2;
            mgr.handle_process_exit(rt2, gen, info).await;
        });
        if self.shutting_down.load(Ordering::SeqCst) {
            if app.kind == "game" {
                self.stop_ctl_graceful_only(rt, ctl.clone()).await;
            } else {
                self.stop_ctl(rt, ctl.clone(), 3).await;
            }
            return Err("Kriel is shutting down".into());
        }
        Ok(ctl)
    }

    async fn probe_once(port: u16, health_type: HealthType, health_path: Option<&str>, timeout_secs: u32) -> bool {
        let to = Duration::from_millis((timeout_secs.max(1) as u64 * 1000).min(2000));
        match health_type {
            HealthType::Http => probe_http(port, health_path.unwrap_or("/"), to).await,
            _ => matches!(tokio::time::timeout(to, tokio::net::TcpStream::connect(("127.0.0.1", port))).await, Ok(Ok(_))),
        }
    }

    /// Wait until the internal port accepts TCP connections, or (when health_type is http) the
    /// health path returns 2xx. Game servers also count as ready when Minecraft logs its
    /// `Done (...)! For help, type "help"` line. Fails fast if the process exits or the start
    /// timeout elapses.
    pub async fn wait_candidate_ready(
        &self,
        rt: &Arc<AppRuntime>,
        app: &AppRecord,
        ctl: &Arc<ProcessCtl>,
        port: u16,
    ) -> Result<i64, String> {
        if app.proxy_mode == ProxyMode::Udp && app.health_type == HealthType::None {
            // UDP-only apps have no TCP port to probe; give the process a moment to fail fast
            // if it cannot exec, then treat it as ready.
            tokio::time::sleep(Duration::from_millis(150)).await;
            if let Some(info) = ctl.exit_rx.borrow().clone() {
                return Err(format!(
                    "process exited during startup ({})",
                    info.code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "killed by signal".into())
                ));
            }
            return Ok(now_ms());
        }
        let probe_type = if app.health_type == HealthType::Http { HealthType::Http } else { HealthType::Tcp };
        let timeout_secs = app.start_timeout_secs.max(1) as u64;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            if let Some(info) = ctl.exit_rx.borrow().clone() {
                return Err(format!(
                    "process exited during startup ({})",
                    info.code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "killed by signal".into())
                ));
            }
            if app.kind == "game" && Self::game_log_reports_ready(rt, ctl.started_at) {
                return Ok(now_ms());
            }
            let probe_timeout = app.health_timeout_secs.clamp(1, 3);
            if Self::probe_once(port, probe_type, app.health_path.as_deref(), probe_timeout).await {
                return Ok(now_ms());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "readiness check timed out after {timeout_secs}s ({} on 127.0.0.1:{port})",
                    if probe_type == HealthType::Http {
                        format!("HTTP GET {} did not return 2xx", app.health_path.as_deref().unwrap_or("/"))
                    } else {
                        "TCP port did not accept connections".to_string()
                    }
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Minecraft prints `Done (0.266s)! For help, type "help"` once the server is accepting players.
    fn game_log_reports_ready(rt: &Arc<AppRuntime>, since_ms: i64) -> bool {
        rt.logs
            .tail(None, Some("Done ("), 50, None)
            .iter()
            .any(|l| l.ts >= since_ms && l.line.contains("For help, type"))
    }

    pub async fn stop_ctl(&self, rt: &Arc<AppRuntime>, ctl: Arc<ProcessCtl>, grace_secs: u32) {
        ctl.intentional.store(true, Ordering::SeqCst);
        let pid = ctl.pid;
        tracing::debug!("[{}] stopping pid {pid} (grace {}s)", rt.app_id, grace_secs);
        platform::signal_graceful(pid, &ctl.platform);
        let mut rx = ctl.exit_rx.clone();
        let wait = async {
            loop {
                if rx.borrow().is_some() {
                    break;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
        };
        let graceful = tokio::time::timeout(Duration::from_secs(grace_secs.max(1) as u64), wait).await;
        if graceful.is_err() {
            tracing::debug!("[{}] pid {pid} did not stop within {}s; force killing process group", rt.app_id, grace_secs);
            platform::signal_force(pid, &ctl.platform);
            let mut rx2 = ctl.exit_rx.clone();
            let _ = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if rx2.borrow().is_some() {
                        break;
                    }
                    if rx2.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await;
        } else {
            // Main process exited; make sure no descendants remain in the group/job.
            platform::signal_force(pid, &ctl.platform);
        }
        platform::cleanup_after_exit(&ctl.platform);
    }

    /// Stop a process gracefully and wait for it to exit without ever force-killing it.
    /// Used for Minecraft/game servers so they can save the world and shut down normally.
    pub async fn stop_ctl_graceful_only(&self, rt: &Arc<AppRuntime>, ctl: Arc<ProcessCtl>) {
        ctl.intentional.store(true, Ordering::SeqCst);
        let pid = ctl.pid;
        tracing::info!("[{}] stopping pid {pid}; waiting for normal shutdown (no force kill)", rt.app_id);
        platform::signal_graceful(pid, &ctl.platform);
        let mut rx = ctl.exit_rx.clone();
        loop {
            if rx.borrow().is_some() {
                break;
            }
            if rx.changed().await.is_err() {
                break;
            }
        }
        platform::cleanup_after_exit(&ctl.platform);
    }

    async fn stop_ctl_for_app(&self, rt: &Arc<AppRuntime>, ctl: Arc<ProcessCtl>, grace_secs: u32, app: &AppRecord) {
        if app.kind == "game" {
            self.stop_ctl_game(rt, ctl, grace_secs).await;
        } else {
            self.stop_ctl(rt, ctl, grace_secs).await;
        }
    }

    async fn wait_ctl_exit(ctl: &Arc<ProcessCtl>, secs: u64) -> bool {
        let mut rx = ctl.exit_rx.clone();
        if rx.borrow().is_some() {
            return true;
        }
        let wait = async {
            loop {
                if rx.borrow().is_some() {
                    return;
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(secs.max(1)), wait).await.is_ok()
    }

    /// Stop a game server cleanly: ask Minecraft to stop over console (so it saves the world),
    /// then fall back to SIGTERM and finally SIGKILL if it still refuses to exit.
    pub async fn stop_ctl_game(&self, rt: &Arc<AppRuntime>, ctl: Arc<ProcessCtl>, grace_secs: u32) {
        ctl.intentional.store(true, Ordering::SeqCst);
        let pid = ctl.pid;
        tracing::info!("[{}] stopping pid {pid}; asking game server to stop (grace {}s)", rt.app_id, grace_secs);
        {
            let mut guard = ctl.stdin.lock().await;
            if let Some(stdin) = guard.as_mut() {
                let _ = tokio::time::timeout(Duration::from_secs(2), async {
                    let _ = stdin.write_all(b"stop\n").await;
                    let _ = stdin.flush().await;
                })
                .await;
            }
        }
        if !Self::wait_ctl_exit(&ctl, grace_secs.max(1) as u64).await {
            tracing::warn!("[{}] pid {pid} did not exit after console stop; sending SIGTERM", rt.app_id);
            platform::signal_graceful(pid, &ctl.platform);
            if !Self::wait_ctl_exit(&ctl, 5).await {
                tracing::warn!("[{}] pid {pid} did not exit after SIGTERM; force killing (SIGKILL)", rt.app_id);
                platform::signal_force(pid, &ctl.platform);
                let _ = Self::wait_ctl_exit(&ctl, 5).await;
            }
        }
        if let Ok(state) = self.state() {
            if let Ok(Some(app)) = state.db.get_app(&rt.app_id) {
                platform::terminate_tagged_processes(&app.id, &app.data_dir, Duration::ZERO);
            }
        }
        platform::cleanup_after_exit(&ctl.platform);
    }

    /// Force-kill the current process immediately without waiting on the lifecycle op lock,
    /// so it also works while a stop/start is stuck. Marks the app stopped.
    pub async fn kill_app(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        let rt = self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.set_desired_state(app_id, DesiredState::Stopped)?;
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.crash_loop = false;
            inner.restart_window.clear();
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
        }
        let is_easy_horizon = state
            .db
            .get_game(app_id)
            .ok()
            .flatten()
            .map(|g| g.loader == crate::game::LOADER_EASY_HORIZON)
            .unwrap_or(false);
        if let Some(ctl) = self.take_current_process(&rt) {
            ctl.intentional.store(true, Ordering::SeqCst);
            tracing::warn!("[{}] force killing pid {} (killed by user)", app.name, ctl.pid);
            let mut stopped_via_protocol = false;
            if is_easy_horizon {
                // Easy Horizon's supervisor understands this console line and kills its engine
                // (which lives in its own process group) before exiting.
                {
                    let mut guard = ctl.stdin.lock().await;
                    if let Some(stdin) = guard.as_mut() {
                        let _ = tokio::time::timeout(Duration::from_secs(2), async {
                            let _ = stdin.write_all(b"horizon:force-stop\n").await;
                            let _ = stdin.flush().await;
                        })
                        .await;
                    }
                }
                stopped_via_protocol = Self::wait_ctl_exit(&ctl, 3).await;
            }
            if !stopped_via_protocol {
                platform::signal_force(ctl.pid, &ctl.platform);
                let _ = Self::wait_ctl_exit(&ctl, 5).await;
            }
            platform::cleanup_after_exit(&ctl.platform);
        }
        platform::terminate_tagged_processes(&app.id, &app.data_dir, Duration::ZERO);
        // A stop/start may have moved the ProcessCtl out of the runtime while waiting on it.
        if app.kind == "game" {
            let pf = game_pid_file(&state, app_id);
            if let Ok(text) = std::fs::read_to_string(&pf) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    if platform::process_alive(pid) {
                        tracing::warn!("[{}] force killing pid {pid} from pid file (killed by user)", app.name);
                        platform::force_kill_pid(pid);
                        for _ in 0..50 {
                            if !platform::process_alive(pid) {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
                let _ = std::fs::remove_file(&pf);
            }
        }
        rt.metrics.clear_process();
        rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
        Self::clear_status_for_stop(&rt);
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        self.set_state(&rt, AppState::Stopped, Some("killed by user".into()));
        Ok(())
    }

    /// After a Kriel restart, a previous Minecraft process may still be shutting down.
    /// Wait for it to exit before launching a replacement on the same port.
    async fn wait_for_old_game_process(&self, state: &Arc<ServerState>, app: &AppRecord) {
        if app.kind != "game" {
            return;
        }
        let path = game_pid_file(state, &app.id);
        let mut logged = false;
        loop {
            let Ok(text) = std::fs::read_to_string(&path) else { return };
            let Ok(old_pid) = text.trim().parse::<u32>() else {
                let _ = std::fs::remove_file(&path);
                return;
            };
            if !platform::process_alive(old_pid) {
                let _ = std::fs::remove_file(&path);
                return;
            }
            if !logged {
                tracing::info!("[{}] previous game server process (pid {old_pid}) is still shutting down; waiting before starting", app.name);
                logged = true;
            }
            if self.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    pub fn take_current_process(&self, rt: &Arc<AppRuntime>) -> Option<Arc<ProcessCtl>> {
        rt.inner.write().unwrap_or_else(|e| e.into_inner()).process.take()
    }

    fn clear_status_for_stop(rt: &Arc<AppRuntime>) {
        let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.status.pid = None;
        inner.status.started_at = None;
        inner.status.ready_at = None;
        inner.status.uptime_secs = None;
        inner.health_failures = 0;
        inner.last_activity_ms = now_ms();
    }

    /// Start the current release. Must be called with `rt.op_lock` held.
    async fn start_locked(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        app: &AppRecord,
        rt: &Arc<AppRuntime>,
        trigger: StartTrigger,
    ) -> Result<(), String> {
        let release_id = app.current_release_id.clone().ok_or_else(|| "no release deployed yet: upload an executable or deploy an existing path first".to_string())?;
        let release = state.db.get_release(&release_id).map_err(|e| e.to_string())?.ok_or_else(|| "current release is missing".to_string())?;
        let (prev_state, has_process) = {
            let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
            (inner.status.state, inner.process.is_some())
        };
        if prev_state.is_ready() && has_process {
            return Ok(());
        }
        self.wait_for_old_game_process(state, app).await;
        if state.db.get_app(&app.id).ok().flatten().map(|a| a.desired_state) != Some(DesiredState::Running) {
            return Err("start cancelled: app was stopped or killed".into());
        }
        // Detached leftovers (for example a server engine that moved into its own process group)
        // would keep the port busy; clear them before launching a fresh process.
        platform::terminate_tagged_processes(&app.id, &app.data_dir, Duration::from_millis(300));
        let reason = match trigger {
            StartTrigger::Wake => "cold start: request waiting",
            StartTrigger::Manual => "start requested",
            StartTrigger::Restart => "restarting after failure",
            StartTrigger::Boot => "starting at boot",
        };
        self.set_state(rt, AppState::Starting, Some(reason.into()));
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.status.pid = None;
            inner.status.started_at = None;
            inner.status.ready_at = None;
            inner.status.cold_start_ms = None;
            inner.status.current_release_id = Some(release.id.clone());
            inner.status.current_release_version = Some(release.version);
        }
        let ctl = match self.spawn_candidate(state, app, rt, &release, app.internal_port, "start").await {
            Ok(c) => c,
            Err(e) => return Err(e),
        };
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.process = Some(ctl.clone());
            inner.status.pid = Some(ctl.pid);
            inner.status.started_at = Some(ctl.started_at);
        }
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        match self.wait_candidate_ready(rt, app, &ctl, app.internal_port).await {
            Ok(ready_at) => {
                let cold = (ready_at - ctl.started_at).max(0) as u64;
                let new_state = if app.health_type == HealthType::None { AppState::Running } else { AppState::Healthy };
                {
                    let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
                    inner.status.pid = Some(ctl.pid);
                    inner.status.started_at = Some(ctl.started_at);
                    inner.status.ready_at = Some(ready_at);
                    inner.status.cold_start_ms = Some(cold);
                    inner.health_failures = 0;
                    inner.health_checked_at = ready_at;
                    inner.last_activity_ms = ready_at;
                    if trigger == StartTrigger::Restart {
                        inner.status.restart_count = inner.status.restart_count.saturating_add(1);
                    }
                    inner.status.current_release_id = Some(release.id.clone());
                    inner.status.current_release_version = Some(release.version);
                }
                rt.metrics.record_start(cold);
                if prev_state == AppState::Asleep && trigger == StartTrigger::Wake {
                    rt.metrics.record_wake();
                }
                let state_reason = if trigger == StartTrigger::Wake { "woke on request; app is ready" } else { "app is ready" };
                self.set_state(rt, new_state, Some(state_reason.into()));
                Ok(())
            }
            Err(e) => {
                // Remove as current first so the exit handler ignores this process.
                {
                    let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
                    if inner.process.as_ref().map(|p| p.generation) == Some(ctl.generation) {
                        inner.process = None;
                    }
                    inner.status.pid = None;
                }
                self.stop_ctl_for_app(rt, ctl, app.grace_secs, app).await;
                rt.metrics.clear_process();
                rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
                Err(e)
            }
        }
    }

    /// Attempt to start after leaving Crashed with a scheduled backoff. Token guards stale tasks.
    async fn restart_attempt(self: &Arc<Self>, app_id: &str, token: u64) -> Result<(), ()> {
        let Ok(state) = self.state() else { return Err(()) };
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(());
        }
        let Ok(rt) = self.get_runtime(app_id).ok_or(()) else { return Err(()) };
        let _op = rt.op_lock.lock().await;
        let app = match state.db.get_app(app_id) {
            Ok(Some(a)) => a,
            _ => return Err(()),
        };
        if app.desired_state != DesiredState::Running {
            return Err(());
        }
        let (epoch, crash_loop, has_proc) = {
            let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
            (inner.restart_epoch, inner.crash_loop, inner.process.is_some())
        };
        if epoch != token || crash_loop || has_proc || rt.is_ready() {
            return Err(());
        }
        rt.metrics.clear_process();
        match self.start_locked(&state, &app, &rt, StartTrigger::Restart).await {
            Ok(()) => {
                state.audit("system", "app.restarted", app_id, "restarted by restart policy");
                Ok(())
            }
            Err(e) => {
                let desc = format!("restart failed: {e}");
                tracing::warn!("[{}] {desc}", app.name);
                self.record_start_failure(&state, &rt, &app, format!("start failed: {e}"), "app.start_failed");
                Err(())
            }
        }
    }

    /// Record a failure in the sliding 60s window and spawn a backoff restart if allowed.
    /// Returns the decision for tests/logging. Must not be called with `rt.op_lock` needed afterwards.
    fn schedule_restart(&self, state: &Arc<ServerState>, rt: &Arc<AppRuntime>, app: &AppRecord, allowed: bool, reason: &str) -> RestartDecision {
        if self.shutting_down.load(Ordering::SeqCst) || state.db.get_app(&app.id).ok().flatten().map(|a| a.desired_state) != Some(DesiredState::Running) {
            return RestartDecision::Never;
        }
        let now = now_ms();
        let decision = {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
            if !allowed {
                return RestartDecision::Never;
            }
            inner.restart_window.retain(|t| now - *t < 60_000);
            inner.restart_window.push(now);
            if inner.restart_window.len() > 5 {
                inner.crash_loop = true;
                RestartDecision::CrashLoop
            } else {
                let attempt = inner.restart_window.len() as u32;
                let delay_ms = (1000u64 << (attempt - 1).min(5)).min(30_000);
                RestartDecision::Restart { delay_ms, token: inner.restart_epoch }
            }
        };
        match decision {
            RestartDecision::Never => RestartDecision::Never,
            RestartDecision::CrashLoop => {
                self.set_state(rt, AppState::Crashed, Some("crash loop detected: more than 5 failures in 60 seconds; not restarting".into()));
                state.audit("system", "app.crash_loop", &app.id, reason);
                RestartDecision::CrashLoop
            }
            RestartDecision::Restart { delay_ms, token } => {
                self.set_state(
                    rt,
                    AppState::Crashed,
                    Some(format!("{reason}; restarting in {:.1}s (restart policy: {})", delay_ms as f64 / 1000.0, app.restart_policy.as_str())),
                );
                let mgr = self.clone_helper();
                let id = app.id.clone();
                if let Some(mgr) = mgr {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        let _ = mgr.restart_attempt(&id, token).await;
                    });
                }
                RestartDecision::Restart { delay_ms, token }
            }
        }
    }

    fn clone_helper(&self) -> Option<Arc<AppManager>> {
        // AppManager is always owned by Arc<ServerState>; recover it through the state.
        self.state.upgrade().map(|s| s.manager.clone())
    }

    async fn handle_process_exit(self: &Arc<Self>, rt: Arc<AppRuntime>, gen: u64, info: ExitInfo) {
        let _op = rt.op_lock.lock().await;
        // Only the current, non-intentional process triggers crash handling.
        let proc = {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            let is_current = inner.process.as_ref().map(|p| p.generation == gen && !p.intentional.load(Ordering::SeqCst)).unwrap_or(false);
            if !is_current {
                return;
            }
            let p = inner.process.take().unwrap();
            inner.status.pid = None;
            inner.status.started_at = None;
            inner.status.ready_at = None;
            inner.status.uptime_secs = None;
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
            p
        };
        drop(proc);
        rt.metrics.clear_process();
        rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
        let Ok(state) = self.state() else { return };
        let Ok(Some(app)) = state.db.get_app(&rt.app_id) else { return };
        let desc = info.code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "killed by signal".into());
        tracing::info!("[{}] process exited unexpectedly ({desc})", app.name);
        state.audit("system", "app.crashed", &app.id, &desc);
        if self.shutting_down.load(Ordering::SeqCst) || app.desired_state != DesiredState::Running {
            self.set_state(&rt, AppState::Stopped, Some(format!("process exited ({desc})")));
            return;
        }
        let allowed = match app.restart_policy {
            RestartPolicy::Never => false,
            RestartPolicy::Always => true,
            RestartPolicy::OnFailure => !info.success,
        };
        if !allowed {
            self.set_state(&rt, AppState::Crashed, Some(format!("process exited unexpectedly ({desc})")));
            return;
        }
        self.schedule_restart(&state, &rt, &app, true, &format!("process exited unexpectedly ({desc})"));
    }

    // ---------------- public lifecycle API used by handlers / proxy ----------------

    /// Record a failed start. If the operator stopped or killed the app while it was starting,
    /// leave it Stopped and do not mark it crashed or schedule a restart.
    fn record_start_failure(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        rt: &Arc<AppRuntime>,
        app: &AppRecord,
        desc: String,
        audit_action: &str,
    ) {
        let desired = state.db.get_app(&app.id).ok().flatten().map(|a| a.desired_state);
        if desired != Some(DesiredState::Running) {
            Self::clear_status_for_stop(rt);
            rt.target_port.store(app.internal_port, Ordering::Relaxed);
            self.set_state(rt, AppState::Stopped, Some("start cancelled: app was stopped or killed".into()));
            return;
        }
        self.set_state(rt, AppState::Crashed, Some(desc.clone()));
        state.audit("system", audit_action, &app.id, &desc);
        let allowed = app.restart_policy != RestartPolicy::Never;
        self.schedule_restart(state, rt, app, allowed, &desc);
    }

    /// Ensure the app is awake and ready. Concurrent cold-start callers coalesce on one startup.
    pub async fn ensure_awake(self: &Arc<Self>, app_id: &str) -> Result<Arc<AppRuntime>, ApiError> {
        let rt = self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        if rt.is_ready() {
            return Ok(rt);
        }
        let state = self.state()?;
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        if app.desired_state != DesiredState::Running {
            return Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "app_stopped", "app is stopped"));
        }
        let _op = rt.op_lock.lock().await;
        if rt.is_ready() {
            drop(_op);
            return Ok(rt);
        }
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        if app.desired_state != DesiredState::Running {
            return Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "app_stopped", "app is stopped"));
        }
        let (prev_state, crash_loop) = {
            let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
            (inner.status.state, inner.crash_loop)
        };
        if crash_loop {
            return Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "crash_loop", "app is in a crash loop; fix it and start it manually"));
        }
        {
            // Invalidate any pending backoff restart: this request is driving the start now.
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
        }
        let trigger = if prev_state == AppState::Asleep { StartTrigger::Wake } else { StartTrigger::Manual };
        let result = match self.start_locked(&state, &app, &rt, trigger).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let desc = format!("start failed: {e}");
                self.record_start_failure(&state, &rt, &app, desc.clone(), "app.start_failed");
                Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "start_failed", desc))
            }
        };
        drop(_op);
        result.map(|_| rt)
    }

    fn clear_crash_state(rt: &Arc<AppRuntime>) {
        let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
        inner.crash_loop = false;
        inner.restart_window.clear();
        inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
    }

    /// Manual start (POST /apps/{id}/start): sets desired_state=running and waits for readiness.
    /// The wait runs in a background task so a disconnected HTTP client cannot leave the runtime
    /// stuck in `starting` while the process continues to come up.
    pub async fn start_app(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.set_desired_state(app_id, DesiredState::Running)?;
        let mgr = Arc::clone(self);
        let id = app_id.to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(mgr.start_app_task(&id).await);
        });
        match rx.await {
            Ok(res) => res,
            Err(_) => Err(ApiError::internal("start task ended unexpectedly")),
        }
    }

    async fn start_app_task(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        let rt = self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        let _op = rt.op_lock.lock().await;
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        Self::clear_crash_state(&rt);
        if rt.is_ready() {
            return Ok(());
        }
        match self.start_locked(&state, &app, &rt, StartTrigger::Manual).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let desc = format!("start failed: {e}");
                self.record_start_failure(&state, &rt, &app, desc.clone(), "app.start_failed");
                Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "start_failed", desc))
            }
        }
    }

    /// Manual stop (POST /apps/{id}/stop): sets desired_state=stopped and stops gracefully.
    pub async fn stop_app(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        let rt = self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.set_desired_state(app_id, DesiredState::Stopped)?;
        let _op = rt.op_lock.lock().await;
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.crash_loop = false;
            inner.restart_window.clear();
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
        }
        let ctl = self.take_current_process(&rt);
        if let Some(ctl) = ctl {
            self.stop_ctl_for_app(&rt, ctl, app.grace_secs, &app).await;
        }
        rt.metrics.clear_process();
        rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        Self::clear_status_for_stop(&rt);
        self.set_state(&rt, AppState::Stopped, Some("stopped by user".into()));
        Ok(())
    }

    /// Manual restart: graceful stop then start, waiting for readiness in a background task.
    pub async fn restart_app(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        state.db.set_desired_state(app_id, DesiredState::Running)?;
        let mgr = Arc::clone(self);
        let id = app_id.to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(mgr.restart_app_task(&id).await);
        });
        match rx.await {
            Ok(res) => res,
            Err(_) => Err(ApiError::internal("restart task ended unexpectedly")),
        }
    }

    async fn restart_app_task(self: &Arc<Self>, app_id: &str) -> Result<(), ApiError> {
        let state = self.state()?;
        let rt = self.get_runtime(app_id).ok_or_else(|| ApiError::not_found("app not found"))?;
        let _op = rt.op_lock.lock().await;
        let app = state.db.get_app(app_id)?.ok_or_else(|| ApiError::not_found("app not found"))?;
        Self::clear_crash_state(&rt);
        let ctl = self.take_current_process(&rt);
        if let Some(ctl) = ctl {
            self.stop_ctl_for_app(&rt, ctl, app.grace_secs, &app).await;
        }
        rt.metrics.clear_process();
        rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
        Self::clear_status_for_stop(&rt);
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        if app.current_release_id.is_none() {
            self.set_state(&rt, AppState::Stopped, Some("no release deployed yet".into()));
            return Err(ApiError::validation("no release deployed yet: upload an executable first"));
        }
        match self.start_locked(&state, &app, &rt, StartTrigger::Manual).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let desc = format!("restart failed: {e}");
                self.record_start_failure(&state, &rt, &app, desc.clone(), "app.start_failed");
                Err(ApiError::new(axum::http::StatusCode::SERVICE_UNAVAILABLE, "start_failed", desc))
            }
        }
    }

    /// Restart the app in place if it is currently running (used after env changes).
    /// Must not be called with op_lock held. Returns Err only if the restart failed.
    pub async fn restart_if_active(self: &Arc<Self>, app_id: &str) -> Result<(), String> {
        let state = self.state().map_err(|e| e.message)?;
        let Some(rt) = self.get_runtime(app_id) else { return Ok(()) };
        if !rt.is_ready() {
            return Ok(());
        }
        let _op = rt.op_lock.lock().await;
        if !rt.is_ready() {
            return Ok(());
        }
        let app = state.db.get_app(app_id).map_err(|e| e.to_string())?.ok_or_else(|| "app not found".to_string())?;
        if app.desired_state != DesiredState::Running {
            return Ok(());
        }
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
        }
        let ctl = self.take_current_process(&rt);
        if let Some(ctl) = ctl {
            self.stop_ctl_for_app(&rt, ctl, app.grace_secs, &app).await;
        }
        rt.metrics.clear_process();
        Self::clear_status_for_stop(&rt);
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        match self.start_locked(&state, &app, &rt, StartTrigger::Manual).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let desc = format!("restart failed: {e}");
                self.record_start_failure(&state, &rt, &app, desc.clone(), "app.start_failed");
                Err(desc)
            }
        }
    }

    /// Apply a persisted settings change (new_record is already in the DB; old_record is the snapshot).
    /// Rebinds proxy listeners live; restarts the process if `process_changed`. On proxy bind failure
    /// the DB record is reverted to old_record and an error is returned.
    pub async fn apply_updated_app(
        self: &Arc<Self>,
        state: &Arc<ServerState>,
        old: &AppRecord,
        new: &AppRecord,
        process_changed: bool,
    ) -> Result<(), ApiError> {
        let rt = self.get_runtime(&new.id).ok_or_else(|| ApiError::internal("runtime missing"))?;
        let _op = rt.op_lock.lock().await;
        let proxy_changed = old.host_bind != new.host_bind || old.public_port != new.public_port || old.proxy_mode != new.proxy_mode || old.internal_port != new.internal_port;
        if proxy_changed {
            if let Err(e) = self.rebind_proxy_locked(state, &rt, new).await {
                // Roll back the settings record.
                let _ = state.db.update_app(old);
                let _ = self.rebind_proxy_locked(state, &rt, old).await;
                return Err(ApiError::port_in_use(e.message));
            }
        }
        if old.internal_port != new.internal_port {
            rt.target_port.store(new.internal_port, Ordering::Relaxed);
        }
        if process_changed && rt.is_ready() && new.desired_state == DesiredState::Running {
            {
                let was_ready = true;
                let _ = was_ready;
                {
                    let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
                    inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
                }
                let ctl = self.take_current_process(&rt);
                if let Some(ctl) = ctl {
                    self.stop_ctl_for_app(&rt, ctl, old.grace_secs, old).await;
                }
                rt.metrics.clear_process();
                Self::clear_status_for_stop(&rt);
                rt.target_port.store(new.internal_port, Ordering::Relaxed);
                if let Err(e) = self.start_locked(state, new, &rt, StartTrigger::Manual).await {
                    let desc = format!("settings applied, but app failed to restart: {e}");
                    self.record_start_failure(state, &rt, new, desc, "app.start_failed");
                    return Ok(());
                }
            }
        } else if !old.idle_sleep && new.idle_sleep && rt.is_ready() {
            rt.touch_activity(now_ms());
        } else if old.idle_sleep && !new.idle_sleep && rt.state_name() == AppState::Asleep && new.desired_state == DesiredState::Running {
            // Turning idle sleep off makes the app always-on: wake it now.
            let app2 = new.clone();
            let mgr = self.clone_helper();
            drop(_op);
            if let Some(mgr) = mgr {
                let st = state.clone();
                tokio::spawn(async move {
                    if let Err(e) = mgr.ensure_awake(&app2.id).await {
                        tracing::warn!("could not wake '{}' after disabling idle sleep: {}", app2.name, e.message);
                    }
                    let _ = st;
                });
            }
        }
        Ok(())
    }

    async fn rebind_proxy_locked(&self, state: &Arc<ServerState>, rt: &Arc<AppRuntime>, app: &AppRecord) -> Result<(), BindError> {
        let mut guard = rt.proxy.lock().await;
        let same_target = guard.as_ref().map(|h| h.bind_addr == format!("{}:{}", app.host_bind, app.public_port) && h.mode == app.proxy_mode).unwrap_or(false);
        if same_target {
            rt.set_proxy_error(None);
            return Ok(());
        }
        let old = guard.take();
        if let Some(old) = old {
            let same_addr = old.bind_addr == format!("{}:{}", app.host_bind, app.public_port);
            if same_addr {
                // Same port but different proxy mode: release the listener first.
                let old_host = old.bind_host.clone();
                let old_port = old.public_port;
                let old_mode = old.mode;
                old.shutdown().await;
                match proxy::bind_proxy(state, rt, &app.host_bind, app.public_port, app.proxy_mode, rt.target_port.clone()).await {
                    Ok(h) => {
                        *guard = Some(h);
                        rt.set_proxy_error(None);
                        Ok(())
                    }
                    Err(e) => {
                        // Try to restore the old mode; surface the new bind error.
                        if let Ok(h) = proxy::bind_proxy(state, rt, &old_host, old_port, old_mode, rt.target_port.clone()).await {
                            *guard = Some(h);
                        } else {
                            rt.set_proxy_error(Some(e.message.clone()));
                        }
                        Err(e)
                    }
                }
            } else {
                // New public port: bind the new listener before shutting the old one down.
                match proxy::bind_proxy(state, rt, &app.host_bind, app.public_port, app.proxy_mode, rt.target_port.clone()).await {
                    Ok(h) => {
                        *guard = Some(h);
                        old.shutdown().await;
                        rt.set_proxy_error(None);
                        Ok(())
                    }
                    Err(e) => {
                        *guard = Some(old);
                        Err(e)
                    }
                }
            }
        } else {
            match proxy::bind_proxy(state, rt, &app.host_bind, app.public_port, app.proxy_mode, rt.target_port.clone()).await {
                Ok(h) => {
                    *guard = Some(h);
                    rt.set_proxy_error(None);
                    Ok(())
                }
                Err(e) => {
                    rt.set_proxy_error(Some(e.message.clone()));
                    Err(e)
                }
            }
        }
    }

    /// Remove a runtime when an app is deleted: stop process, shutdown proxy, remove logs.
    pub async fn remove_app_runtime(self: &Arc<Self>, app_id: &str) {
        let rt = self.runtimes.write().unwrap_or_else(|e| e.into_inner()).remove(app_id);
        let Some(rt) = rt else { return };
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
            inner.crash_loop = true;
        }
        let ctl = self.take_current_process(&rt);
        let del_app = self.state.upgrade().and_then(|s| s.db.get_app(app_id).ok().flatten());
        let grace = del_app.as_ref().map(|a| a.grace_secs).unwrap_or(5);
        if let Some(ctl) = ctl {
            if let Some(app) = del_app.as_ref().filter(|a| a.kind == "game") {
                self.stop_ctl_graceful_only(&rt, ctl).await;
                let _ = app;
            } else {
                // Use a short grace so deleting a normal app does not hang the request for long.
                self.stop_ctl(&rt, ctl, grace.min(5)).await;
            }
        }
        if let Some(handle) = rt.proxy.lock().await.take() {
            handle.shutdown().await;
        }
        rt.logs.clear_disk_current();
    }

    // ---------------- lifecycle promotion used by deploy ----------------

    /// Snapshot of the runtime's current process (if any).
    pub fn current_process(&self, rt: &Arc<AppRuntime>) -> Option<Arc<ProcessCtl>> {
        rt.inner.read().unwrap_or_else(|e| e.into_inner()).process.clone()
    }

    /// Write a line to the current process's stdin (used by the game server console).
    pub async fn send_console_line(&self, app_id: &str, line: &str) -> Result<(), String> {
        let rt = self.get_runtime(app_id).ok_or_else(|| "app runtime not found".to_string())?;
        let ctl = self.current_process(&rt).ok_or_else(|| "server is not running".to_string())?;
        let mut guard = ctl.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else { return Err("console input is closed".into()); };
        stdin.write_all(line.as_bytes()).await.map_err(|e| format!("write console failed: {e}"))?;
        stdin.write_all(b"\n").await.map_err(|e| format!("write console failed: {e}"))?;
        stdin.flush().await.map_err(|e| format!("write console failed: {e}"))?;
        Ok(())
    }

    /// Pick a free, currently-unused internal port for a staging (zero-downtime deploy) candidate.
    pub fn pick_temp_port(&self, state: &ServerState, exclude: &[u16]) -> Option<u16> {
        let mut used: Vec<u16> = self.used_ports(state, None).into_iter().map(|(_, i)| i).collect();
        used.extend_from_slice(exclude);
        let (start, end) = state.config.internal_port_range;
        let span = (end as u32 - start as u32 + 1).max(1);
        let seed = (now_ms() as u64) ^ (crate::crypto::random_bytes(4)[0] as u64);
        let span_u = span as u64;
        for i in 0..span.min(4096) {
            let p = start as u32 + ((seed.wrapping_add((i as u64).wrapping_mul(7919))) % span_u) as u32;
            let p = p as u16;
            if !used.contains(&p) && Self::os_port_free("127.0.0.1", p) {
                return Some(p);
            }
        }
        None
    }

    /// Record a release as active without leaving a process running (deploy while app was
    /// stopped/asleep, or systemd import). Caller holds op_lock where applicable.
    pub fn set_release_status(&self, rt: &Arc<AppRuntime>, release: &ReleaseRecord, new_state: AppState, reason: &str, canonical_port: u16) {
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.status.current_release_id = Some(release.id.clone());
            inner.status.current_release_version = Some(release.version);
            inner.status.pid = None;
            inner.status.started_at = None;
            inner.status.ready_at = None;
            inner.status.uptime_secs = None;
            inner.last_activity_ms = now_ms();
            inner.crash_loop = false;
            inner.restart_window.clear();
            inner.health_failures = 0;
        }
        rt.target_port.store(canonical_port, Ordering::Relaxed);
        self.set_state(rt, new_state, Some(reason.into()));
    }

    /// Record the first state event for a brand-new app runtime (previous = None).
    pub fn initialize_state(&self, rt: &Arc<AppRuntime>, new_state: AppState, reason: &str) {
        let now = now_ms();
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.status.state = new_state;
            inner.status.reason = Some(reason.to_string());
            inner.status.since = now;
            let _ = rt.status_tx.send(inner.status.clone());
        }
        if let Some(s) = self.state.upgrade() {
            if let Ok(id) = s.db.add_state_event(&rt.app_id, new_state, None, Some(reason), now) {
                s.emit(ServerEvent::State(StateEvent {
                    id,
                    app_id: rt.app_id.clone(),
                    state: new_state,
                    previous: None,
                    reason: Some(reason.to_string()),
                    at: now,
                }));
            }
        }
    }


    /// Promote a ready candidate to be the runtime's current process. Caller holds op_lock.
    #[allow(clippy::too_many_arguments)]
    pub async fn promote_candidate(
        self: &Arc<Self>,
        rt: &Arc<AppRuntime>,
        app: &AppRecord,
        candidate: Arc<ProcessCtl>,
        ready_at: i64,
        release: &ReleaseRecord,
        final_state: AppState,
        reason: &str,
        count_start: bool,
    ) {
        let cold = (ready_at - candidate.started_at).max(0) as u64;
        {
            let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.process = Some(candidate.clone());
            inner.status.pid = Some(candidate.pid);
            inner.status.started_at = Some(candidate.started_at);
            inner.status.ready_at = Some(ready_at);
            inner.status.cold_start_ms = Some(cold);
            inner.status.current_release_id = Some(release.id.clone());
            inner.status.current_release_version = Some(release.version);
            inner.health_failures = 0;
            inner.health_checked_at = ready_at;
            inner.last_activity_ms = ready_at;
            inner.crash_loop = false;
            inner.restart_window.clear();
            inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
        }
        rt.target_port.store(candidate.port, Ordering::Relaxed);
        if count_start {
            rt.metrics.record_start(cold);
        }
        let _ = app;
        self.set_state(rt, final_state, Some(reason.into()));
    }

    /// Called by a deploy fallback after it had to stop the previous process and the replacement
    /// still failed to start. Marks the app crashed and applies the normal restart policy so the
    /// previous release is brought back automatically.
    pub fn deploy_fallback_failed(self: &Arc<Self>, state: &Arc<ServerState>, rt: &Arc<AppRuntime>, app: &AppRecord, reason: &str) {
        Self::clear_status_for_stop(rt);
        rt.target_port.store(app.internal_port, Ordering::Relaxed);
        if app.desired_state == DesiredState::Running && app.restart_policy != RestartPolicy::Never {
            let _ = self.schedule_restart(state, rt, app, true, reason);
        } else {
            self.set_state(rt, AppState::Crashed, Some(reason.to_string()));
        }
    }

    /// Stop the app's idle-sleep timer by recording activity (used after deploy keeps it running).
    pub fn touch(&self, rt: &Arc<AppRuntime>) {
        rt.touch_activity(now_ms());
    }

    // ---------------- background loops ----------------

    async fn health_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            let Ok(state) = self.state() else { break };
            let apps = state.db.list_apps().unwrap_or_default();
            for app in apps {
                if app.health_type == HealthType::None || app.desired_state != DesiredState::Running {
                    continue;
                }
                let Some(rt) = self.get_runtime(&app.id) else { continue };
                if !rt.is_ready() {
                    continue;
                }
                let Ok(_op) = rt.op_lock.try_lock() else { continue };
                let (ctl, last_check) = {
                    let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
                    (inner.process.clone(), inner.health_checked_at)
                };
                let Some(ctl) = ctl else { continue };
                let now = now_ms();
                if now - last_check < (app.health_interval_secs.max(1) as i64) * 1000 {
                    continue;
                }
                if !rt.is_ready() {
                    continue;
                }
                let timeout_secs = app.health_timeout_secs.max(1);
                let ok = Self::probe_once(app.internal_port, app.health_type, app.health_path.as_deref(), timeout_secs).await;
                // Re-verify the same process is still current after awaiting the probe.
                let (still_current, should_transition) = {
                    let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
                    let still = inner.process.as_ref().map(|p| p.generation == ctl.generation).unwrap_or(false) && inner.status.state.is_ready();
                    if !still {
                        (false, None)
                    } else {
                        inner.health_checked_at = now;
                        if ok {
                            inner.health_failures = 0;
                            if inner.status.state != AppState::Healthy {
                                (true, Some(AppState::Healthy))
                            } else {
                                (true, None)
                            }
                        } else {
                            inner.health_failures = inner.health_failures.saturating_add(1);
                            if inner.health_failures >= app.health_failure_threshold.max(1) && inner.status.state != AppState::Unhealthy {
                                (true, Some(AppState::Unhealthy))
                            } else {
                                (true, None)
                            }
                        }
                    }
                };
                if still_current {
                    if let Some(new_state) = should_transition {
                        match new_state {
                            AppState::Healthy => self.set_state(&rt, AppState::Healthy, Some("health check passed".into())),
                            AppState::Unhealthy => self.set_state(
                                &rt,
                                AppState::Unhealthy,
                                Some(format!("health check failed {} times in a row", app.health_failure_threshold.max(1))),
                            ),
                            _ => rt.status(),
                        };
                    }
                }
            }
        }
    }

    async fn idle_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            let Ok(state) = self.state() else { break };
            let apps = state.db.list_apps().unwrap_or_default();
            for app in apps {
                if !app.idle_sleep || app.desired_state != DesiredState::Running {
                    continue;
                }
                let Some(rt) = self.get_runtime(&app.id) else { continue };
                if !rt.is_ready() {
                    continue;
                }
                let Ok(_op) = rt.op_lock.try_lock() else { continue };
                if !rt.is_ready() {
                    continue;
                }
                // Wait for in-flight requests/connections to finish; new ones queue behind the write lock
                // and, once we release it, will see the app asleep and wake it (coalesced).
                let _write = rt.gate.write().await;
                let now = now_ms();
                let (last_activity, state_now, active) = {
                    let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
                    let active = rt.metrics.summary(now).3;
                    (inner.last_activity_ms, inner.status.state, active)
                };
                let timeout_ms = (app.idle_timeout_secs.max(1) as i64) * 1000;
                if !state_now.is_ready() || active > 0 || now - last_activity < timeout_ms {
                    continue;
                }
                // Put the app to sleep.
                let ctl = self.take_current_process(&rt);
                if let Some(ctl) = ctl {
                    tracing::info!("[{}] idle for {}s; putting to sleep", app.name, (now - last_activity) / 1000);
                    rt.metrics.record_sleep();
                    self.stop_ctl_for_app(&rt, ctl, app.grace_secs, &app).await;
                    rt.metrics.clear_process();
                    rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).reset();
                    Self::clear_status_for_stop(&rt);
                    rt.target_port.store(app.internal_port, Ordering::Relaxed);
                    self.set_state(&rt, AppState::Asleep, Some(format!("idle for {}s; sleeping until next request", app.idle_timeout_secs)));
                }
            }
        }
    }

    async fn collector_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(Duration::from_millis(500));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_bucket = bucket_ms(now_ms(), 10);
        let mut last_rollup = 0i64;
        loop {
            ticker.tick().await;
            if self.shutting_down.load(Ordering::SeqCst) {
                break;
            }
            let Ok(state) = self.state() else { break };
            let now = now_ms();
            let boundary = bucket_ms(now, 10);
            if boundary <= last_bucket {
                continue;
            }
            let bucket_ts = last_bucket;
            last_bucket = boundary;
            for rt in self.all_runtimes() {
                // Process metrics (sampled each 10s window)
                let (pid, uptime) = {
                    let inner = rt.inner.read().unwrap_or_else(|e| e.into_inner());
                    (inner.process.as_ref().map(|p| p.pid), rt.status().uptime_secs.unwrap_or(0) as i64)
                };
                if let Some(pid) = pid {
                    let sample = rt.process_sampler.lock().unwrap_or_else(|e| e.into_inner()).sample(pid);
                    rt.metrics.set_process(sample.cpu_pct, sample.mem_bytes, sample.open_fds, sample.threads);
                }
                let mut point = rt.metrics.flush(boundary, uptime);
                point.ts = bucket_ts;
                let has_activity = point.req_count > 0
                    || point.bytes_in > 0
                    || point.bytes_out > 0
                    || point.active_conns > 0.0
                    || point.starts > 0
                    || point.sleep_events > 0
                    || point.wake_events > 0
                    || point.mem_bytes > 0
                    || point.cpu_pct > 0.0
                    || pid.is_some();
                if has_activity {
                    if let Err(e) = state.db.upsert_metrics(&rt.app_id, &point) {
                        tracing::warn!("failed to store metrics for {}: {e}", rt.app_id);
                    }
                }
            }
            let mut hp = state.host_metrics.sample(&state.config.data_dir);
            hp.ts = bucket_ts;
            if let Err(e) = state.db.upsert_host_metrics(&hp) {
                tracing::warn!("failed to store host metrics: {e}");
            }
            // Rollups and retention run once a minute (and on the first tick).
            if now - last_rollup >= 60_000 {
                last_rollup = now;
                let c = cutoffs(now, state.config.metrics_retention.as_millis() as i64);
                if let Err(e) = state.db.rollup_app_metrics(c.raw_cutoff, c.min_cutoff, c.min_cutoff, c.retention_cutoff) {
                    tracing::warn!("metrics rollup failed: {e}");
                }
                if let Err(e) = state.db.rollup_host_metrics(c.raw_cutoff, c.min_cutoff, c.retention_cutoff) {
                    tracing::warn!("host metrics rollup failed: {e}");
                }
                let log_cutoff = now - state.config.log_retention.as_millis() as i64;
                if let Err(e) = state.db.cleanup(now, log_cutoff) {
                    tracing::warn!("database cleanup failed: {e}");
                }
                for rt in self.all_runtimes() {
                    rt.logs.prune_old_files(state.config.log_retention);
                }
                // Prune old upload staging folders (older than 24h).
                if let Ok(rd) = std::fs::read_dir(state.uploads_dir()) {
                    for e in rd.flatten() {
                        if let Ok(meta) = e.metadata() {
                            if meta.modified().ok().and_then(|m| m.elapsed().ok()).map(|d| d.as_secs() > 24 * 3600).unwrap_or(false) {
                                let _ = std::fs::remove_dir_all(e.path());
                            }
                        }
                    }
                }
            }
        }
    }

    pub async fn shutdown(self: &Arc<Self>) {
        self.shutting_down.store(true, Ordering::SeqCst);
        {
            let mut tasks = self.tasks.lock().unwrap();
            for t in tasks.drain(..) {
                t.abort();
            }
        }
        for rt in self.all_runtimes() {
            {
                let mut inner = rt.inner.write().unwrap_or_else(|e| e.into_inner());
                inner.restart_epoch = inner.restart_epoch.wrapping_add(1);
                inner.crash_loop = true;
            }
            let app = self.state.upgrade().and_then(|s| s.db.get_app(&rt.app_id).ok().flatten());
            let grace = app.as_ref().map(|a| a.grace_secs).unwrap_or(5).min(5);
            let ctl = self.take_current_process(&rt);
            if let Some(ctl) = ctl {
                if app.as_ref().map(|a| a.kind == "game").unwrap_or(false) {
                    self.stop_ctl_graceful_only(&rt, ctl).await;
                } else {
                    self.stop_ctl(&rt, ctl, grace).await;
                }
            }
        }
        for rt in self.all_runtimes() {
            if let Some(handle) = rt.proxy.lock().await.take() {
                handle.shutdown().await;
            }
        }
    }
}

async fn pump_stream<R: AsyncRead + Unpin>(rt: Arc<AppRuntime>, mut reader: R, stream: &'static str) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                pending.extend_from_slice(&buf[..n]);
                while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                    let mut line: Vec<u8> = pending.drain(..=pos).collect();
                    line.pop();
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    let s = String::from_utf8_lossy(&line).to_string();
                    rt.logs.push(stream, &s);
                }
                if pending.len() > 64 * 1024 {
                    let s = String::from_utf8_lossy(&pending).to_string();
                    pending.clear();
                    rt.logs.push(stream, &s);
                }
            }
            Err(_) => break,
        }
    }
    if !pending.is_empty() {
        let s = String::from_utf8_lossy(&pending).to_string();
        rt.logs.push(stream, &s);
    }
}

async fn probe_http(port: u16, path: &str, timeout: Duration) -> bool {
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    let fut = async move {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: kriel-health\r\nConnection: close\r\nAccept: */*\r\n\r\n");
        use tokio::io::AsyncWriteExt;
        stream.write_all(req.as_bytes()).await?;
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).await?;
        let text = String::from_utf8_lossy(&buf[..n]);
        let first = text.lines().next().unwrap_or("");
        let mut parts = first.split_whitespace();
        let _http = parts.next();
        let code: u16 = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        Ok::<bool, std::io::Error>((200..300).contains(&code))
    };
    matches!(tokio::time::timeout(timeout, fut).await, Ok(Ok(true)))
}

/// Helper trait to look up the release folder for path releases without needing manager context.
trait ExecutableOrReleaseDir {
    fn executable_or_release_dir(&self, state: &ServerState, release: &ReleaseRecord) -> Option<PathBuf>;
}
impl ExecutableOrReleaseDir for AppRecord {
    fn executable_or_release_dir(&self, state: &ServerState, release: &ReleaseRecord) -> Option<PathBuf> {
        if release.source_type == SourceType::Path {
            release.executable_path.as_ref().and_then(|p| PathBuf::from(p).parent().map(|p| p.to_path_buf()))
        } else {
            Some(state.releases_dir().join(&self.id).join(&release.id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arg_templates_split_and_render() {
        let args = AppManager::render_args("--port {port} --host {host} --data \"{data_dir}\" --label 'hello world'", 4001, "/tmp/a b");
        assert_eq!(args, vec!["--port", "4001", "--host", "127.0.0.1", "--data", "/tmp/a b", "--label", "hello world"]);
    }

    #[test]
    fn env_keys_are_validated() {
        assert!(AppManager::validate_env_key("FOO_BAR"));
        assert!(AppManager::validate_env_key("_x1"));
        assert!(!AppManager::validate_env_key("1FOO"));
        assert!(!AppManager::validate_env_key("FOO-BAR"));
        assert!(!AppManager::validate_env_key(""));
    }
}
