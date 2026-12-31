//! End-to-end integration tests. They spawn the real `kriel` binary and the tiny
//! `kriel-testapp` helper process; no external tools are required. Run with:
//!     cargo test --workspace
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, ACCEPT, AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN};
use reqwest::StatusCode;
use serde_json::{json, Value};
use tempfile::TempDir;

const ADMIN_PASSWORD: &str = "integration-test-password";
const SECRET_KEY: &str = "integration-test-secret-key-0123456789";

fn kriel_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kriel"))
}

fn testapp_bin() -> PathBuf {
    let mut p = kriel_bin();
    p.pop();
    let name = if cfg!(windows) { "kriel-testapp.exe" } else { "kriel-testapp" };
    p.push(name);
    p
}

fn free_port() -> u16 {
    let l = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
    l.local_addr().unwrap().port()
}

/// Find a contiguous range of `len` free TCP ports on all interfaces.
fn free_range(len: u16) -> u16 {
    let mut seed = (std::process::id() as u64) ^ (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos() as u64);
    for _ in 0..400 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let start = 20000 + (seed >> 33) as u16 % 30000;
        if start + len >= 60000 {
            continue;
        }
        let mut held = Vec::new();
        let mut ok = true;
        for p in start..start + len {
            match TcpListener::bind(("0.0.0.0", p)) {
                Ok(l) => held.push(l),
                Err(_) => {
                    ok = false;
                    break;
                }
            }
        }
        drop(held);
        if ok {
            return start;
        }
    }
    panic!("could not find a free contiguous port range of {len} ports");
}

/// Find a free contiguous range of `len` ports that does not overlap an existing range.
fn free_range_outside(len: u16, avoid_start: u16, avoid_len: u16) -> u16 {
    let avoid_end = avoid_start + avoid_len - 1;
    for _ in 0..400 {
        let start = free_range(len);
        let end = start + len - 1;
        if end < avoid_start || start > avoid_end {
            return start;
        }
    }
    panic!("could not find a free contiguous port range of {len} ports outside {avoid_start}-{avoid_end}");
}

async fn read_sse_until(resp: &mut reqwest::Response, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut buf = String::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for SSE containing {needle:?}; got so far:\n{buf}");
        }
        match tokio::time::timeout(remaining, resp.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                if buf.contains(needle) {
                    return buf;
                }
            }
            Ok(Ok(None)) => panic!("SSE stream ended waiting for {needle:?}; got:\n{buf}"),
            Ok(Err(e)) => panic!("SSE stream error: {e}; got so far:\n{buf}"),
            Err(_) => panic!("timed out waiting for SSE containing {needle:?}; got so far:\n{buf}"),
        }
    }
}

fn make_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut cursor);
        for (name, data, mode) in entries {
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(*mode);
            w.start_file(*name, opts).expect("zip start_file");
            w.write_all(data).expect("zip write");
        }
        w.finish().expect("zip finish");
    }
    cursor.into_inner()
}

fn env_line_value(v: &str) -> String {
    if v.contains(char::is_whitespace) && !(v.starts_with('"') && v.ends_with('"')) {
        format!("\"{}\"", v.replace('"', "\\\""))
    } else {
        v.to_string()
    }
}

fn write_env_file(dir: &Path, dashboard_port: u16, public_range: (u16, u16), internal_range: (u16, u16), extra: &[(&str, &str)]) -> PathBuf {
    let mut vars: Vec<(String, String)> = vec![
        ("KRIEL_SERVER_HOST".into(), "127.0.0.1".into()),
        ("KRIEL_SERVER_PORT".into(), dashboard_port.to_string()),
        ("KRIEL_DATA_DIR".into(), dir.join("data").display().to_string()),
        ("KRIEL_SECRET_KEY".into(), SECRET_KEY.into()),
        ("KRIEL_PUBLIC_PORT_RANGE".into(), format!("{}-{}", public_range.0, public_range.1)),
        ("KRIEL_INTERNAL_PORT_RANGE".into(), format!("{}-{}", internal_range.0, internal_range.1)),
        ("KRIEL_ALLOWED_ROOTS".into(), format!("{},{}", dir.display(), testapp_bin().parent().unwrap().display())),
        ("KRIEL_CORS_ORIGINS".into(), "".into()),
        ("KRIEL_SERVE_FRONTEND".into(), "true".into()),
        ("KRIEL_COOKIE_SECURE".into(), "".into()),
        ("KRIEL_COOKIE_SAMESITE".into(), "".into()),
        ("KRIEL_MAX_UPLOAD_SIZE".into(), "100MB".into()),
        ("KRIEL_KEEP_RELEASES".into(), "5".into()),
        ("KRIEL_METRICS_RETENTION".into(), "7d".into()),
        ("KRIEL_LOG_RETENTION".into(), "7d".into()),
        ("KRIEL_LOG_LEVEL".into(), "info".into()),
        ("KRIEL_ADMIN_USER".into(), "admin".into()),
        ("KRIEL_ADMIN_PASSWORD".into(), ADMIN_PASSWORD.into()),
    ];
    for (k, v) in extra {
        if let Some(slot) = vars.iter_mut().find(|(key, _)| key == k) {
            slot.1 = (*v).to_string();
        } else {
            vars.push(((*k).to_string(), (*v).to_string()));
        }
    }
    let path = dir.join("kriel.env");
    let body: String = vars.iter().map(|(k, v)| format!("{k}={}\n", env_line_value(v))).collect();
    std::fs::write(&path, body).expect("write env file");
    path
}

fn base_command(env_path: &Path) -> Command {
    let mut cmd = Command::new(kriel_bin());
    for k in [
        "KRIEL_SERVER_HOST", "KRIEL_SERVER_PORT", "KRIEL_DASHBOARD_ADDR", "KRIEL_DATA_DIR", "KRIEL_SECRET_KEY", "KRIEL_PUBLIC_PORT_RANGE", "KRIEL_INTERNAL_PORT_RANGE",
        "KRIEL_ALLOWED_ROOTS", "KRIEL_CORS_ORIGINS", "KRIEL_SERVE_FRONTEND", "KRIEL_COOKIE_SECURE", "KRIEL_COOKIE_SAMESITE",
        "KRIEL_MAX_UPLOAD_SIZE", "KRIEL_KEEP_RELEASES", "KRIEL_METRICS_RETENTION", "KRIEL_LOG_RETENTION", "KRIEL_LOG_LEVEL",
        "KRIEL_ADMIN_USER", "KRIEL_ADMIN_PASSWORD", "KRIEL_ENV_FILE",
    ] {
        cmd.env_remove(k);
    }
    cmd.env("KRIEL_ENV_FILE", env_path);
    cmd
}

struct TestServer {
    child: Option<Child>,
    base: String,
    client: reqwest::Client,
    csrf: String,
    public_range: (u16, u16),
    internal_range: (u16, u16),
    data_dir: PathBuf,
    log_path: PathBuf,
    _dir: TempDir,
}

impl TestServer {
    async fn start(extra: &[(&str, &str)]) -> TestServer {
        Self::start_with(extra, true).await
    }

    async fn start_with(extra: &[(&str, &str)], login: bool) -> TestServer {
        let dir = tempfile::tempdir().expect("tempdir");
        let pub_len = 60;
        let int_len = 120;
        let public_start = free_range(pub_len);
        let public_range = (public_start, public_start + pub_len - 1);
        let internal_start = free_range_outside(int_len, public_start, pub_len);
        let internal_range = (internal_start, internal_start + int_len - 1);
        let dashboard = free_port();
        Self::spawn_in(dir, dashboard, public_range, internal_range, extra, login).await
    }

    async fn spawn_in(dir: TempDir, dashboard: u16, public_range: (u16, u16), internal_range: (u16, u16), extra: &[(&str, &str)], login: bool) -> TestServer {
        let env_path = write_env_file(dir.path(), dashboard, public_range, internal_range, extra);
        let log_path = dir.path().join("kriel.log");
        let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path).unwrap();
        let out = log.try_clone().unwrap();
        let mut cmd = base_command(&env_path);
        cmd.arg("--env-file").arg(&env_path).arg("run").stdout(Stdio::from(out)).stderr(Stdio::from(log));
        let child = cmd.spawn().expect("spawn kriel");
        let base = format!("http://127.0.0.1:{dashboard}");
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let client = reqwest::Client::builder().cookie_provider(jar).redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap();
        let mut srv = TestServer {
            child: Some(child),
            base,
            client,
            csrf: String::new(),
            public_range,
            internal_range,
            data_dir: dir.path().join("data"),
            log_path,
            _dir: dir,
        };
        srv.wait_ready().await;
        if login {
            srv.login().await;
        }
        srv
    }

    fn logs(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    async fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(child) = self.child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    panic!("kriel exited early ({status}). Logs:\n{}", self.logs());
                }
            }
            if let Ok(resp) = self.client.get(format!("{}/api/health", self.base)).send().await {
                if resp.status() == StatusCode::OK {
                    return;
                }
            }
            if Instant::now() > deadline {
                panic!("kriel did not become ready. Logs:\n{}", self.logs());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn login(&mut self) {
        let resp = self
            .client
            .post(format!("{}/api/auth/login", self.base))
            .json(&json!({"username": "admin", "password": ADMIN_PASSWORD}))
            .send()
            .await
            .expect("login request");
        let status = resp.status();
        let text = resp.text().await.unwrap();
        assert!(status.is_success(), "login failed: {status} {text}\nlogs:\n{}", self.logs());
        let v: Value = serde_json::from_str(&text).expect("login json");
        self.csrf = v["csrf_token"].as_str().expect("csrf token").to_string();
    }

    async fn request(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> (StatusCode, Value, HeaderMap) {
        let mut rb = self.client.request(method.clone(), format!("{}{}", self.base, path));
        if let Some(b) = body {
            rb = rb.json(b);
        }
        if matches!(method, reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH | reqwest::Method::DELETE) && !self.csrf.is_empty() {
            rb = rb.header("X-CSRF-Token", &self.csrf);
        }
        let resp = rb.send().await.unwrap_or_else(|e| panic!("request {method} {path} failed: {e}\nlogs:\n{}", self.logs()));
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await.unwrap();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (status, value, headers)
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        let (s, v, _) = self.request(reqwest::Method::GET, path, None).await;
        (s, v)
    }
    async fn get_ok(&self, path: &str) -> Value {
        let (s, v) = self.get(path).await;
        assert!(s.is_success(), "GET {path} -> {s}: {v}\nlogs:\n{}", self.logs());
        v
    }
    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.request(reqwest::Method::POST, path, Some(&body)).await;
        (s, v)
    }
    async fn patch(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.request(reqwest::Method::PATCH, path, Some(&body)).await;
        (s, v)
    }
    async fn put(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let (s, v, _) = self.request(reqwest::Method::PUT, path, Some(&body)).await;
        (s, v)
    }

    async fn create_app(&self, body: Value) -> Value {
        let (s, v) = self.post("/api/apps", body).await;
        assert!(s.is_success(), "create_app failed: {s} {v}\nlogs:\n{}", self.logs());
        v
    }

    async fn deploy_path(&self, app_id: &str, path: &Path) -> (StatusCode, Value) {
        self.post(&format!("/api/apps/{app_id}/deploys/path"), json!({"path": path.display().to_string()})).await
    }

    async fn deploy_upload(&self, app_id: &str, upload_id: &str, entrypoint: Option<&str>, note: Option<&str>) -> (StatusCode, Value) {
        let mut body = json!({"upload_id": upload_id});
        if let Some(e) = entrypoint {
            body["entrypoint"] = json!(e);
        }
        if let Some(n) = note {
            body["note"] = json!(n);
        }
        self.post(&format!("/api/apps/{app_id}/deploys"), body).await
    }

    async fn wait_deploy(&self, app_id: &str, deploy_id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (s, v) = self.get(&format!("/api/apps/{app_id}/deploys/{deploy_id}")).await;
            assert!(s.is_success(), "deploy detail {deploy_id} -> {s} {v}");
            if v["status"] != "running" {
                return v;
            }
            if Instant::now() > deadline {
                panic!("deploy {deploy_id} did not finish. Last: {v}\nlogs:\n{}", self.logs());
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn wait_state(&self, app_id: &str, states: &[&str], timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let (s, v) = self.get(&format!("/api/apps/{app_id}")).await;
            assert!(s.is_success(), "GET app -> {s} {v}");
            let state = v["runtime"]["state"].as_str().unwrap_or("");
            if states.contains(&state) {
                return v;
            }
            if Instant::now() > deadline {
                panic!("app {app_id} did not reach {states:?}; current: {state} {}\nlogs:\n{}", v["runtime"], self.logs());
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }

    async fn upload_raw(&self, filename: &str, kind: &str, bytes: &[u8]) -> (StatusCode, Value) {
        let resp = self
            .client
            .post(format!("{}/api/deploys/upload?filename={}&kind={}", self.base, filename, kind))
            .header("X-CSRF-Token", &self.csrf)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(bytes.to_vec())
            .send()
            .await
            .expect("raw upload");
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    async fn upload_multipart(&self, filename: &str, kind: &str, bytes: &[u8]) -> (StatusCode, Value) {
        let form = reqwest::multipart::Form::new()
            .text("kind", kind.to_string())
            .part("file", reqwest::multipart::Part::bytes(bytes.to_vec()).file_name(filename.to_string()));
        let resp = self
            .client
            .post(format!("{}/api/deploys/upload?filename={}", self.base, filename))
            .header("X-CSRF-Token", &self.csrf)
            .multipart(form)
            .send()
            .await
            .expect("multipart upload");
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    async fn public_get(&self, port: u16, path: &str) -> Result<(StatusCode, String, HeaderMap), String> {
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(15)).build().unwrap();
        match client.get(format!("http://127.0.0.1:{port}{path}")).send().await {
            Ok(r) => {
                let status = r.status();
                let headers = r.headers().clone();
                let text = r.text().await.map_err(|e| e.to_string())?;
                Ok((status, text, headers))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        #[cfg(unix)]
        {
            unsafe {
                libc::kill(child.id() as i32, libc::SIGTERM);
            }
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(8) {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

async fn start_ok(resp: &Value) -> String {
    resp["id"].as_str().expect("id").to_string()
}

// ============================================================================
// Test 1: cold start with held connections (HTTP and TCP proxy), coalescing,
// idle sleep, live port/proxy-mode rebinding, port validation.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cold_start_http_tcp_proxy_and_live_rebind() {
    let s = TestServer::start(&[]).await;
    let pub1 = s.public_range.0;
    let pub2 = pub1 + 1;
    let int1 = s.internal_range.0;
    let app = s
        .create_app(json!({
            "name": "web", "public_port": pub1, "internal_port": int1, "proxy_mode": "http",
            "idle_sleep": true, "idle_timeout_secs": 1, "health_type": "tcp",
            "start_timeout_secs": 10, "grace_secs": 2, "restart_policy": "on-failure"
        }))
        .await;
    let id = start_ok(&app).await;
    assert_eq!(app["runtime"]["state"], "stopped");
    assert_eq!(app["runtime"]["current_release_id"], Value::Null);

    let (st, dep) = s.deploy_path(&id, &testapp_bin()).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy path failed: {dep}");
    let d = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d["status"], "succeeded", "deploy failed: {d}\nlogs:\n{}", s.logs());
    let detail = s.wait_state(&id, &["healthy", "running"], Duration::from_secs(8)).await;
    assert_eq!(detail["runtime"]["state"], "healthy", "TCP health check should make it healthy");

    // HTTP mode adds X-Forwarded-* headers.
    let (code, body, _) = s.public_get(pub1, "/").await.expect("public GET");
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("kriel-testapp"), "unexpected body: {body}");
    let (_, headers_body, _) = s.public_get(pub1, "/headers").await.expect("headers GET");
    let h: Value = serde_json::from_str(&headers_body).unwrap();
    assert_eq!(h["x-forwarded-proto"], "http");
    assert_eq!(h["x-forwarded-host"], format!("127.0.0.1:{pub1}"));
    assert!(h["x-forwarded-for"].as_str().unwrap_or("").contains("127.0.0.1"), "xff: {h}");

    // Idle sleep after 1s of no traffic.
    s.wait_state(&id, &["asleep"], Duration::from_secs(7)).await;
    let events_before = s.get_ok(&format!("/api/apps/{id}/events?limit=100")).await;
    let starts_before = events_before.as_array().unwrap().iter().filter(|e| e["state"] == "starting").count();

    // Three concurrent requests hit the sleeping app: all must be held until ready, none may error,
    // and only ONE startup may happen (coalescing).
    let (a, b, c) = tokio::join!(s.public_get(pub1, "/?r=1"), s.public_get(pub1, "/?r=2"), s.public_get(pub1, "/?r=3"));
    for (i, r) in [a, b, c].into_iter().enumerate() {
        let (code, body, _) = r.unwrap_or_else(|e| panic!("cold request {i} failed: {e}\nlogs:\n{}", s.logs()));
        assert_eq!(code, StatusCode::OK, "cold request {i} returned {code}: {body}");
        assert!(body.contains("kriel-testapp"));
    }
    s.wait_state(&id, &["healthy"], Duration::from_secs(5)).await;
    let events_after = s.get_ok(&format!("/api/apps/{id}/events?limit=100")).await;
    let starts_after = events_after.as_array().unwrap().iter().filter(|e| e["state"] == "starting").count();
    assert_eq!(starts_after, starts_before + 1, "concurrent cold-start requests must coalesce into one start; events: {events_after}");

    // Disable idle sleep so the app stays awake for the live-rebind checks, then record its pid.
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"idle_sleep": false})).await;
    assert!(st.is_success(), "patch idle_sleep failed: {st} {patched}");
    let detail = s.wait_state(&id, &["healthy", "running"], Duration::from_secs(6)).await;
    let pid_before_rebind = detail["runtime"]["pid"].as_u64().expect("pid before rebind");
    assert_eq!(s.public_get(pub1, "/").await.expect("wake after idle off").0, StatusCode::OK);

    // Live rebind: public port + TCP mode without restarting the process or Kriel.
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"public_port": pub2, "proxy_mode": "tcp"})).await;
    assert!(st.is_success(), "patch failed: {st} {patched}");
    assert_eq!(patched["public_port"], pub2);
    assert_eq!(patched["proxy_mode"], "tcp");
    assert_eq!(patched["runtime"]["pid"].as_u64(), Some(pid_before_rebind), "public port/proxy mode changes must not restart the app");
    assert!(s.public_get(pub1, "/").await.is_err(), "old public port should no longer be bound");
    let (code, body, _) = s.public_get(pub2, "/").await.expect("TCP proxy GET");
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("kriel-testapp"));

    // Switch the same port back to HTTP mode.
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"proxy_mode": "http"})).await;
    assert!(st.is_success(), "patch proxy_mode failed: {st} {patched}");
    assert_eq!(patched["runtime"]["pid"].as_u64(), Some(pid_before_rebind));
    let (code, _, headers) = s.public_get(pub2, "/").await.expect("HTTP proxy GET after mode switch");
    assert_eq!(code, StatusCode::OK);
    let (_, headers_body, _) = s.public_get(pub2, "/headers").await.expect("headers after switch");
    let h: Value = serde_json::from_str(&headers_body).unwrap();
    assert_eq!(h["x-forwarded-proto"], "http", "{headers:?}");
    assert_eq!(s.patch(&format!("/api/apps/{id}"), json!({"proxy_mode": "tcp"})).await.0, StatusCode::OK);
    assert!(s.patch(&format!("/api/apps/{id}"), json!({"proxy_mode": "http"})).await.0 == StatusCode::OK);

    // Port outside the public range is allowed but flagged with a firewall warning/command.
    let outside = free_port();
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"public_port": outside})).await;
    assert!(st.is_success(), "patch outside range: {st} {patched}");
    assert_eq!(patched["public_port_in_range"], false);
    let warn = patched["port_warning"].as_str().expect("port_warning");
    assert!(warn.contains("outside KRIEL_PUBLIC_PORT_RANGE"), "{warn}");
    assert!(warn.contains(&outside.to_string()), "{warn}");
    assert!(s.public_get(outside, "/").await.is_ok(), "outside-range port should still be proxied");

    // Duplicate ports are rejected clearly.
    let app2 = s
        .create_app(json!({"name": "second", "public_port": pub1, "internal_port": s.internal_range.1, "idle_sleep": true, "idle_timeout_secs": 1, "proxy_mode": "tcp"}))
        .await;
    let id2 = start_ok(&app2).await;
    let (st, err) = s.patch(&format!("/api/apps/{id2}"), json!({"public_port": outside})).await;
    assert_eq!(st, StatusCode::CONFLICT, "duplicate public port must fail: {err}");
    assert_eq!(err["error"]["code"], "conflict");
    let (st, err) = s.patch(&format!("/api/apps/{id2}"), json!({"internal_port": int1})).await;
    assert_eq!(st, StatusCode::CONFLICT, "duplicate internal port must fail: {err}");
    assert_eq!(err["error"]["code"], "conflict");

    // TCP-mode app with idle sleep: a raw TCP connection to the sleeping app is held until it is awake.
    let pub3 = pub1 + 2;
    let int2 = s.internal_range.1.max(s.internal_range.0 + 7);
    let (st, _) = s.patch(&format!("/api/apps/{id2}"), json!({"public_port": pub3, "internal_port": int2})).await;
    assert!(st.is_success(), "moving app2 to free ports failed: {st}");
    let (st, dep2) = s.deploy_path(&id2, &testapp_bin()).await;
    assert_eq!(st, StatusCode::ACCEPTED, "app2 deploy: {dep2}");
    let d2 = s.wait_deploy(&id2, dep2["id"].as_str().unwrap()).await;
    assert_eq!(d2["status"], "succeeded", "app2 deploy failed: {d2}\nlogs:\n{}", s.logs());
    s.wait_state(&id2, &["asleep"], Duration::from_secs(8)).await;
    let (code, body, _) = s.public_get(pub3, "/").await.expect("TCP cold-start request must be held and succeed");
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(body.contains("kriel-testapp"));
    let detail2 = s.wait_state(&id2, &["healthy"], Duration::from_secs(5)).await;
    assert_eq!(detail2["proxy_mode"], "tcp");
}

// ============================================================================
// Test 2: health checks, crash + restart policy, env vars (dashboard, secrets,
// data folder .env precedence, import/export), logs, log SSE, state events.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn health_crash_restart_env_logs_and_state_events() {
    let s = TestServer::start(&[]).await;
    let pub_port = s.public_range.0 + 2;
    let int_port = s.internal_range.0 + 2;
    let app = s
        .create_app(json!({
            "name": "healthapp", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http",
            "idle_sleep": false, "health_type": "http", "health_path": "/health",
            "health_interval_secs": 1, "health_timeout_secs": 1, "health_failure_threshold": 2,
            "restart_policy": "on-failure", "start_timeout_secs": 10, "grace_secs": 2,
            "args_template": "--port {port} --data-dir {data_dir} --label \"hello world\""
        }))
        .await;
    let id = start_ok(&app).await;
    let (st, dep) = s.deploy_path(&id, &testapp_bin()).await;
    assert_eq!(st, StatusCode::ACCEPTED, "{dep}");
    let d = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d["status"], "succeeded", "{d}");
    let detail = s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    let data_dir = PathBuf::from(detail["data_dir"].as_str().unwrap());
    assert!(detail["env_file_present"] == false);
    assert_eq!(detail["args_template"], "--port {port} --data-dir {data_dir} --label \"hello world\"");

    // Custom executable arguments are split shell-like (quotes keep spaces) and placeholders are rendered.
    let (_, args_body, _) = s.public_get(pub_port, "/args").await.expect("GET /args");
    let got_args: Value = serde_json::from_str(&args_body).expect("args json");
    assert_eq!(
        got_args,
        json!(["--port", int_port.to_string(), "--data-dir", data_dir.display().to_string(), "--label", "hello world"]),
        "custom executable arguments mismatch"
    );
    // Optional website note: bare host gets https://, persists on the detail, can be cleared/rejected.
    assert_eq!(detail["website"], Value::Null);
    let (st, with_site) = s.patch(&format!("/api/apps/{id}"), json!({"website": "example.com"})).await;
    assert!(st.is_success(), "patch website failed: {st} {with_site}");
    assert_eq!(with_site["website"], "https://example.com");
    let (_, got_site) = s.get(&format!("/api/apps/{id}")).await;
    assert_eq!(got_site["website"], "https://example.com");
    let (st, bad_site) = s.patch(&format!("/api/apps/{id}"), json!({"website": "ftp://example.com"})).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "non-http website should be rejected: {bad_site}");
    assert_eq!(bad_site["error"]["code"], "validation_error");
    let (st, cleared_site) = s.patch(&format!("/api/apps/{id}"), json!({"website": ""})).await;
    assert!(st.is_success(), "clearing website failed: {st} {cleared_site}");
    assert_eq!(cleared_site["website"], Value::Null);
    // Settings update can change the arguments (and clearing them is allowed).
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"args_template": "--label \"changed args\""})).await;
    assert!(st.is_success(), "patch args_template failed: {st} {patched}");
    let _ = s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    let (_, args_body, _) = s.public_get(pub_port, "/args").await.expect("GET /args after settings change");
    assert_eq!(serde_json::from_str::<Value>(&args_body).unwrap(), json!(["--label", "changed args"]));
    // The settings change restarted the process; remember its pid for the crash-restart check below.
    let detail_after_args = s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    let pid1 = detail_after_args["runtime"]["pid"].as_u64().unwrap();

    // Crash via the app endpoint -> exit code 1 -> on-failure restarts it with backoff.
    let (code, _, _) = s.public_get(pub_port, "/crash").await.expect("crash request");
    assert_eq!(code, StatusCode::OK);
    let deadline = Instant::now() + Duration::from_secs(15);
    let detail = loop {
        let (_, v) = s.get(&format!("/api/apps/{id}")).await;
        let pid = v["runtime"]["pid"].as_u64();
        if v["runtime"]["state"] == "healthy" && pid.is_some() && pid != Some(pid1) {
            break v;
        }
        assert!(Instant::now() < deadline, "app did not restart after crash; detail: {v}\nlogs:\n{}", s.logs());
        tokio::time::sleep(Duration::from_millis(150)).await;
    };
    assert!(detail["runtime"]["restart_count"].as_u64().unwrap() >= 1, "restart_count: {}", detail["runtime"]);
    let pid2 = detail["runtime"]["pid"].as_u64().unwrap();
    assert_ne!(pid1, pid2);
    let (code, _, _) = s.public_get(pub_port, "/").await.expect("GET after restart");
    assert_eq!(code, StatusCode::OK);
    let events = s.get_ok(&format!("/api/apps/{id}/events?limit=100")).await;
    let states: Vec<&str> = events.as_array().unwrap().iter().filter_map(|e| e["state"].as_str()).collect();
    assert!(states.contains(&"crashed"), "state history should contain crashed: {states:?}");
    assert!(states.contains(&"starting") && states.contains(&"healthy"));

    // Env vars: non-secret plain, secret masked in API, auto restart picks up changes.
    let (st, env_list) = s
        .put(
            &format!("/api/apps/{id}/env"),
            json!({"items": [
                {"key": "KRIEL_TEST_MARKER", "value": "hello-env", "is_secret": false},
                {"key": "MY_SECRET", "value": "s3cret-value", "is_secret": true}
            ]}),
        )
        .await;
    assert!(st.is_success(), "put env failed: {st} {env_list}");
    let secret_entry = env_list.as_array().unwrap().iter().find(|e| e["key"] == "MY_SECRET").unwrap();
    assert_eq!(secret_entry["value"], "••••••••");
    assert_eq!(secret_entry["masked"], true);
    // The eye button's reveal request returns the real secret and is audited; the default listing stays masked.
    let (st, revealed) = s.get(&format!("/api/apps/{id}/env?reveal=true")).await;
    assert_eq!(st, StatusCode::OK);
    let shown = revealed.as_array().unwrap().iter().find(|e| e["key"] == "MY_SECRET").unwrap();
    assert_eq!(shown["value"], "s3cret-value");
    assert_eq!(shown["masked"], false);
    let (_, still_masked) = s.get(&format!("/api/apps/{id}/env")).await;
    assert_eq!(still_masked.as_array().unwrap().iter().find(|e| e["key"] == "MY_SECRET").unwrap()["value"], "••••••••");
    let audit_reveal = s.get_ok("/api/audit?limit=50").await;
    assert!(
        audit_reveal.as_array().unwrap().iter().any(|e| e["action"] == "env.revealed"),
        "revealing secrets must be written to the audit log"
    );
    let detail = s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    assert_ne!(detail["runtime"]["pid"].as_u64(), Some(pid2), "env change should restart running app");
    let (_, env_body, _) = s.public_get(pub_port, "/env").await.expect("/env");
    let env_json: Value = serde_json::from_str(&env_body).unwrap();
    assert_eq!(env_json["KRIEL_TEST_MARKER"], "hello-env");
    assert_eq!(env_json["PORT"], int_port.to_string());
    assert_eq!(env_json["KRIEL_APP_DATA_DIR"], data_dir.display().to_string());

    // Data-folder .env is loaded at every start; dashboard values override it.
    std::fs::write(data_dir.join(".env"), "KRIEL_TEST_MARKER=from-file\nFILE_ONLY=one\n").unwrap();
    let detail = s.wait_state(&id, &["healthy"], Duration::from_secs(4)).await;
    assert_eq!(detail["env_file_present"], true);
    let (st, _) = s.post(&format!("/api/apps/{id}/restart"), json!({})).await;
    assert!(st.is_success(), "restart failed");
    s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    let (_, env_body, _) = s.public_get(pub_port, "/env").await.expect("/env after data .env");
    let env_json: Value = serde_json::from_str(&env_body).unwrap();
    assert_eq!(env_json["KRIEL_TEST_MARKER"], "hello-env", "dashboard env must override the data folder .env");
    let listed = s.get_ok(&format!("/api/apps/{id}/env")).await;
    let arr = listed.as_array().unwrap();
    let file_only = arr.iter().find(|e| e["key"] == "FILE_ONLY").expect("FILE_ONLY in list");
    assert_eq!(file_only["source"], "data_file");
    assert_eq!(file_only["value"], "one");
    let marker = arr.iter().find(|e| e["key"] == "KRIEL_TEST_MARKER").unwrap();
    assert_eq!(marker["source"], "both");

    // Import .env content (meaningful for env, keep existing) and export real values.
    let (st, imported) = s
        .post(&format!("/api/apps/{id}/env/import"), json!({"content": "IMPORTED_A=alpha\nMY_SECRET=updated-secret\n", "replace": false}))
        .await;
    assert!(st.is_success(), "env import failed: {st} {imported}");
    let imported_list = imported.as_array().unwrap();
    assert!(imported_list.iter().any(|e| e["key"] == "IMPORTED_A" && e["value"] == "alpha"));
    assert!(imported_list.iter().any(|e| e["key"] == "MY_SECRET" && e["value"] == "••••••••" && e["masked"] == true));
    s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    let (st, export, headers) = s.request(reqwest::Method::GET, &format!("/api/apps/{id}/env/export"), None).await;
    assert_eq!(st, StatusCode::OK);
    let export_text = export.as_str().unwrap_or("");
    assert!(export_text.contains("MY_SECRET=updated-secret"), "export: {export_text}");
    assert!(export_text.contains("FILE_ONLY=one"), "export: {export_text}");
    assert!(export_text.contains("KRIEL_TEST_MARKER=hello-env"), "export: {export_text}");
    assert!(headers.get("content-disposition").and_then(|v| v.to_str().ok()).unwrap_or("").contains("healthapp.env"));

    // Logs: tail endpoint, download, and live SSE.
    let logs = s.get_ok(&format!("/api/apps/{id}/logs?limit=200")).await;
    let joined: String = logs.as_array().unwrap().iter().filter_map(|l| l["line"].as_str()).collect::<Vec<_>>().join("\n");
    assert!(joined.contains("listening on"), "logs should contain app stderr: {joined}");
    let (st, text, _) = s.request(reqwest::Method::GET, &format!("/api/apps/{id}/logs/download?stream=stderr"), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(text.as_str().unwrap_or("").contains("[stderr]"));
    let mut resp = s.client.get(format!("{}/api/apps/{id}/logs/stream", s.base)).header(ACCEPT, "text/event-stream").send().await.expect("logs SSE");
    assert_eq!(resp.status(), StatusCode::OK);
    let sse = read_sse_until(&mut resp, "event: log", Duration::from_secs(5)).await;
    assert!(sse.contains("event: ready"), "{sse}");
}

// ============================================================================
// Test 3: executable upload, archive upload with safe extraction + entrypoint
// picker, path traversal rejection, zero-downtime swap, failed readiness keeps
// old release, rollback, persistent data folder, pruning.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deploys_archive_entrypoint_rollback_failure_and_pruning() {
    let s = TestServer::start(&[("KRIEL_KEEP_RELEASES", "3")]).await;
    let pub_port = s.public_range.0 + 3;
    let int_port = s.internal_range.0 + 3;
    let app = s
        .create_app(json!({
            "name": "deployapp", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http",
            "idle_sleep": false, "health_type": "tcp", "start_timeout_secs": 10, "grace_secs": 2, "restart_policy": "on-failure"
        }))
        .await;
    let id = start_ok(&app).await;
    let bin = std::fs::read(testapp_bin()).expect("read testapp binary");
    assert!(bin.len() > 100_000);
    // On Windows the entrypoint must keep its .exe suffix to be spawned directly.
    let app_file = if cfg!(windows) { "kriel-testapp.exe" } else { "kriel-testapp" };

    // v1: single executable upload (raw stream).
    let (st, up) = s.upload_raw(app_file, "executable", &bin).await;
    assert!(st.is_success(), "executable upload failed: {st} {up}");
    assert_eq!(up["kind"], "executable");
    assert_eq!(up["files"][0]["executable"], true);
    let exes = up["executables"].as_array().unwrap();
    assert_eq!(exes.len(), 1);
    assert_eq!(exes[0]["compatible"], true, "upload: {up}");
    assert!(exes[0]["format"].as_str().unwrap().len() >= 2);
    let up_v1 = up["upload_id"].as_str().unwrap().to_string();
    let (st, dep) = s.deploy_upload(&id, &up_v1, None, Some("v1 executable")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy v1: {dep}");
    let d = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d["status"], "succeeded", "v1 deploy failed: {d}\nlogs:\n{}", s.logs());
    assert_eq!(d["release_version"], 1);
    let detail = s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    let pid_v1 = detail["runtime"]["pid"].as_u64().unwrap();
    let data_dir = PathBuf::from(detail["data_dir"].as_str().unwrap());
    std::fs::write(data_dir.join("VERSION"), "persist-me").unwrap();
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "unknown");
    let (_, v, _) = s.public_get(pub_port, "/data-version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "persist-me");

    // v2: archive upload (multipart) with the executable + extra files. App is running:
    // candidate starts on a temporary port, becomes ready, proxy switches, old process stops.
    let v2_entry = format!("bin/{app_file}");
    let zip_v2 = make_zip(&[("VERSION", b"2".as_slice(), 0o644), ("README.md", b"hello archive".as_slice(), 0o644), (v2_entry.as_str(), bin.as_slice(), 0o755)]);
    let (st, up2) = s.upload_multipart("demo.tar.gz", "archive", &zip_v2).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "a zip uploaded as .tar.gz kind=archive should be rejected as invalid archive: {st} {up2}");
    let (st, up2) = s.upload_multipart("demo.zip", "archive", &zip_v2).await;
    assert!(st.is_success(), "archive upload failed: {st} {up2}");
    assert_eq!(up2["kind"], "archive");
    let files: Vec<&str> = up2["files"].as_array().unwrap().iter().filter_map(|f| f["path"].as_str()).collect();
    assert!(files.contains(&"VERSION") && files.contains(&v2_entry.as_str()) && files.contains(&"README.md"), "files: {files:?}");
    let exes = up2["executables"].as_array().unwrap();
    assert_eq!(exes.len(), 1);
    assert_eq!(exes[0]["path"], v2_entry.as_str());
    assert_eq!(exes[0]["compatible"], true, "{up2}");
    assert_eq!(up2["suggested_entrypoint"], v2_entry.as_str());
    let up_v2 = up2["upload_id"].as_str().unwrap().to_string();
    let (st, dep) = s.deploy_upload(&id, &up_v2, Some(v2_entry.as_str()), Some("v2 archive")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy v2: {dep}");
    let d2 = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d2["status"], "succeeded", "v2 deploy failed: {d2}\nlogs:\n{}", s.logs());
    assert_eq!(d2["release_version"], 2);
    let log_text: String = d2["log"].as_array().unwrap().iter().filter_map(|l| l["line"].as_str()).collect::<Vec<_>>().join("\n");
    assert!(log_text.contains("archive sha256"), "deploy log: {log_text}");
    assert!(log_text.contains("executable check"), "deploy log: {log_text}");
    assert!(log_text.contains("proxy target switched"), "running app deploy should use the zero-downtime-ish swap: {log_text}");
    assert!(log_text.contains("previous process"), "deploy log: {log_text}");
    let detail = s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    assert_ne!(detail["runtime"]["pid"].as_u64(), Some(pid_v1), "new release should run in a new process");
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "2");
    let (_, v, _) = s.public_get(pub_port, "/data-version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "persist-me", "data folder must survive releases and be passed via KRIEL_APP_DATA_DIR");

    // v3: two compatible executables; committing without choosing an entrypoint must return entrypoint_required.
    let v3_one = format!("one/{app_file}");
    let v3_two = format!("two/{app_file}");
    let zip_v3 = make_zip(&[
        ("VERSION", b"3".as_slice(), 0o644),
        (v3_one.as_str(), bin.as_slice(), 0o755),
        (v3_two.as_str(), bin.as_slice(), 0o755),
        ("notes.txt", b"not an executable".as_slice(), 0o644),
    ]);
    let (st, up3) = s.upload_multipart("multi.zip", "archive", &zip_v3).await;
    assert!(st.is_success(), "upload v3: {st} {up3}");
    assert_eq!(up3["executables"].as_array().unwrap().len(), 2, "{up3}");
    let up_v3 = up3["upload_id"].as_str().unwrap().to_string();
    let (st, err) = s.deploy_upload(&id, &up_v3, None, None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "ambiguous archive must require an entrypoint: {err}");
    assert_eq!(err["error"]["code"], "entrypoint_required");
    assert_eq!(err["error"]["details"]["executables"].as_array().unwrap().len(), 2);
    let (st, err) = s.deploy_upload(&id, &up_v3, Some("notes.txt"), None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "non-executable entrypoint must be rejected: {err}");
    let (st, dep) = s.deploy_upload(&id, &up_v3, Some(v3_two.as_str()), Some("v3 multi")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy v3: {dep}");
    let d3 = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d3["status"], "succeeded", "{d3}\nlogs:\n{}", s.logs());
    assert_eq!(d3["release_version"], 3);
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "3");

    // Path traversal is rejected at upload/inspection time and nothing escapes the staging folder.
    let evil = make_zip(&[("ok.txt", b"ok", 0o644), ("../../escape.txt", b"pwned", 0o644)]);
    let (st, err) = s.upload_multipart("evil.zip", "archive", &evil).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "traversal archive must be rejected: {st} {err}");
    assert_eq!(err["error"]["code"], "validation_error");
    assert!(err["error"]["message"].as_str().unwrap_or("").contains("archive rejected"), "{err}");
    assert!(!s.data_dir.join("escape.txt").exists());
    assert!(!s.data_dir.join("uploads").join("escape.txt").exists());

    // Rollback to v2: deploy log, active flag and actually served version change.
    let releases = s.get_ok(&format!("/api/apps/{id}/releases")).await;
    let rels = releases.as_array().unwrap();
    assert_eq!(rels.len(), 3, "releases: {releases}");
    let v2 = rels.iter().find(|r| r["version"] == 2).expect("v2");
    let v2_id = v2["id"].as_str().unwrap().to_string();
    assert!(v2["mtime"].is_number(), "release should record mtime: {v2}");
    assert_eq!(v2["active"], false);
    let (st, rb) = s.post(&format!("/api/apps/{id}/rollback/{v2_id}"), json!({})).await;
    assert_eq!(st, StatusCode::ACCEPTED, "rollback: {rb}");
    assert_eq!(rb["action"], "rollback");
    let rbd = s.wait_deploy(&id, rb["id"].as_str().unwrap()).await;
    assert_eq!(rbd["status"], "succeeded", "rollback failed: {rbd}\nlogs:\n{}", s.logs());
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "2");
    let releases = s.get_ok(&format!("/api/apps/{id}/releases")).await;
    let active: Vec<i64> = releases.as_array().unwrap().iter().filter(|r| r["active"] == true).filter_map(|r| r["version"].as_i64()).collect();
    assert_eq!(active, vec![2]);

    // Failed readiness: new release takes 4s to start but start_timeout is 1s -> deploy fails, old keeps serving.
    let (st, _) = s.put(&format!("/api/apps/{id}/env"), json!({"items": [{"key": "START_DELAY_MS", "value": "4000", "is_secret": false}]})).await;
    assert!(st.is_success());
    s.wait_state(&id, &["healthy"], Duration::from_secs(10)).await;
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"start_timeout_secs": 1})).await;
    assert!(st.is_success(), "{patched}");
    let zip_v4 = make_zip(&[("VERSION", b"4".as_slice(), 0o644), (app_file, bin.as_slice(), 0o755)]);
    let (st, up4) = s.upload_multipart("slow.zip", "archive", &zip_v4).await;
    assert!(st.is_success(), "{up4}");
    let up_v4 = up4["upload_id"].as_str().unwrap().to_string();
    let (st, dep4) = s.deploy_upload(&id, &up_v4, Some(app_file), Some("v4 slow")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "{dep4}");
    let d4 = s.wait_deploy(&id, dep4["id"].as_str().unwrap()).await;
    assert_eq!(d4["status"], "failed", "slow deploy should fail readiness: {d4}");
    assert!(d4["error"].as_str().unwrap_or("").to_lowercase().contains("readiness") || d4["error"].as_str().unwrap_or("").to_lowercase().contains("timed out"), "{d4}");
    let log4: String = d4["log"].as_array().unwrap().iter().filter_map(|l| l["line"].as_str()).collect::<Vec<_>>().join("\n");
    assert!(log4.contains("previous release stays active") || log4.contains("unchanged and keeps serving"), "{log4}");
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "2", "old release must keep serving after a failed deploy");
    let releases = s.get_ok(&format!("/api/apps/{id}/releases")).await;
    assert!(releases.as_array().unwrap().iter().any(|r| r["version"] == 4 && r["active"] == false), "{releases}");

    // Clear the delay, allow more start time, wait for the auto-restart, deploy v5, check pruning to KEEP_RELEASES=3.
    let (st, _) = s.put(&format!("/api/apps/{id}/env"), json!({"items": []})).await;
    assert!(st.is_success());
    let (st, patched) = s.patch(&format!("/api/apps/{id}"), json!({"start_timeout_secs": 10})).await;
    assert!(st.is_success(), "{patched}");
    s.wait_state(&id, &["healthy"], Duration::from_secs(10)).await;
    let zip_v5 = make_zip(&[("VERSION", b"5".as_slice(), 0o644), (app_file, bin.as_slice(), 0o755)]);
    let (st, up5) = s.upload_multipart("v5.zip", "archive", &zip_v5).await;
    assert!(st.is_success(), "{up5}");
    let (st, dep5) = s.deploy_upload(&id, up5["upload_id"].as_str().unwrap(), Some(app_file), Some("v5")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "{dep5}");
    let d5 = s.wait_deploy(&id, dep5["id"].as_str().unwrap()).await;
    assert_eq!(d5["status"], "succeeded", "{d5}\nlogs:\n{}", s.logs());
    let releases = s.get_ok(&format!("/api/apps/{id}/releases")).await;
    let arr = releases.as_array().unwrap();
    assert_eq!(arr.len(), 3, "KRIEL_KEEP_RELEASES=3 should prune old releases: {releases}");
    assert_eq!(arr.iter().filter(|r| r["active"] == true).count(), 1);
    assert_eq!(arr[0]["version"], 5);
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "5");

    // Existing path deploy for a missing file fails cleanly.
    let (st, err) = s.deploy_path(&id, Path::new("/definitely/not/here/kriel-app")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["error"]["code"], "validation_error");
}

// ============================================================================
// Test 3b: deploy fallback when the app ignores PORT and hardcodes its port.
// Candidate on the temporary port hits EADDRINUSE; Kriel must stop the old
// process automatically and retry the new release on the normal internal port.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deploy_fixed_port_fallback_stops_old_and_replaces() {
    let s = TestServer::start(&[]).await;
    let pub_port = s.public_range.0 + 4;
    let int_port = s.internal_range.0 + 4;
    let app = s
        .create_app(json!({
            "name": "fixedport", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http",
            "idle_sleep": false, "health_type": "tcp", "start_timeout_secs": 10, "grace_secs": 2,
            "restart_policy": "on-failure",
            "env": [{"key": "BIND_PORT", "value": int_port.to_string(), "is_secret": false}]
        }))
        .await;
    let id = start_ok(&app).await;
    let bin = testapp_bin();

    let (st, dep1) = s.deploy_path(&id, &bin).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy v1: {dep1}");
    let d1 = s.wait_deploy(&id, dep1["id"].as_str().unwrap()).await;
    assert_eq!(d1["status"], "succeeded", "v1 deploy failed: {d1}\nlogs:\n{}", s.logs());
    let detail1 = s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    let pid1 = detail1["runtime"]["pid"].as_u64().unwrap();
    let (code, body, _) = s.public_get(pub_port, "/").await.expect("public GET v1");
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("kriel-testapp"));

    let (st, dep2) = s.deploy_path(&id, &bin).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy v2: {dep2}");
    let d2 = s.wait_deploy(&id, dep2["id"].as_str().unwrap()).await;
    assert_eq!(d2["status"], "succeeded", "v2 fixed-port deploy should auto-stop old and succeed: {d2}\nlogs:\n{}", s.logs());
    let log_text: String = d2["log"].as_array().unwrap().iter().filter_map(|l| l["line"].as_str()).collect::<Vec<_>>().join("\n");
    assert!(log_text.contains("temporary internal port"), "deploy log: {log_text}");
    assert!(log_text.contains("could not bind its fixed port"), "fallback should detect the bind conflict: {log_text}");
    assert!(log_text.contains("stopping previous process"), "fallback should stop old process: {log_text}");
    assert!(log_text.contains("replacement candidate started"), "fallback should retry on internal port: {log_text}");
    assert!(log_text.contains("retrying automatically"), "fallback should explain the auto retry: {log_text}");
    assert!(!log_text.to_ascii_lowercase().contains("failed"), "successful recovered deploy log should not say failed: {log_text}");
    assert!(!log_text.to_ascii_lowercase().contains("error"), "successful recovered deploy log should not say error: {log_text}");
    assert!(!log_text.contains("previous release stays active"), "old must not keep serving after fallback: {log_text}");
    let detail2 = s.wait_state(&id, &["healthy"], Duration::from_secs(8)).await;
    let pid2 = detail2["runtime"]["pid"].as_u64().unwrap();
    assert_ne!(pid1, pid2, "new process must replace the old process");
    assert_eq!(detail2["runtime"]["current_release_version"], 2);
    let (code, body, _) = s.public_get(pub_port, "/").await.expect("public GET v2");
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("kriel-testapp"));
}

// ============================================================================
// Test 4: embedded frontend, live SSE updates, log SSE already in test 2,
// 10s metrics collection + percentiles + status codes + host metrics.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn embedded_frontend_sse_and_metrics() {
    let s = TestServer::start(&[]).await;
    // Embedded frontend + SPA fallback + CSP.
    let (st, index, headers) = s.request(reqwest::Method::GET, "/", None).await;
    assert_eq!(st, StatusCode::OK);
    let html = index.as_str().unwrap_or("");
    assert!(html.to_ascii_lowercase().contains("<!doctype html"), "index should be embedded frontend: {}", &html.chars().take(200).collect::<String>());
    assert!(headers.get("content-security-policy").is_some(), "embedded index should carry CSP");
    let (st, html2, _) = s.request(reqwest::Method::GET, "/apps/some-client-route", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(html2.as_str().unwrap_or("").is_empty(), false, "SPA fallback should serve index.html");
    let (st, _, _) = s.request(reqwest::Method::GET, "/assets/does-not-exist-123.js", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, nf) = s.get("/api/definitely-not-a-route").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(nf["error"]["code"], "not_found");

    let pub_port = s.public_range.0 + 4;
    let int_port = s.internal_range.0 + 4;
    let app = s
        .create_app(json!({
            "name": "metricsapp", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http",
            "idle_sleep": false, "health_type": "tcp", "start_timeout_secs": 10, "grace_secs": 2, "restart_policy": "on-failure"
        }))
        .await;
    let id = start_ok(&app).await;
    let (st, dep) = s.deploy_path(&id, &testapp_bin()).await;
    assert_eq!(st, StatusCode::ACCEPTED, "{dep}");
    let d = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d["status"], "succeeded", "{d}");
    s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;

    // Unified live SSE: immediate snapshot with host metrics and app summaries.
    let mut resp = s.client.get(format!("{}/api/stream", s.base)).header(ACCEPT, "text/event-stream").send().await.expect("stream");
    assert_eq!(resp.status(), StatusCode::OK);
    let chunk = read_sse_until(&mut resp, "event: snapshot", Duration::from_secs(5)).await;
    let data_line = chunk.lines().find(|l| l.starts_with("data:")).expect("snapshot data line");
    let snap: Value = serde_json::from_str(data_line.trim_start_matches("data:").trim()).expect("snapshot json");
    assert!(snap["host"]["mem_total_bytes"].as_u64().unwrap_or(0) > 0, "host snapshot: {}", snap["host"]);
    assert!(snap["host"]["ts"].is_number());
    let apps = snap["apps"].as_array().expect("apps array");
    assert!(apps.iter().any(|a| a["id"] == id.as_str() && a["name"] == "metricsapp"), "snapshot apps: {snap}");
    // A second snapshot arrives on the 2s timer (live updates keep flowing).
    let _ = read_sse_until(&mut resp, "event: snapshot", Duration::from_secs(6)).await;
    // Trigger a state change and see the state event over the same stream.
    let (_, _) = s.post(&format!("/api/apps/{id}/restart"), json!({})).await;
    let state_chunk = read_sse_until(&mut resp, "event: state", Duration::from_secs(8)).await;
    assert!(state_chunk.contains("event: state"), "{state_chunk}");
    s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;

    // Make a few requests, then wait for the 10s collector to flush a bucket.
    for i in 0..4 {
        let (code, _, _) = s.public_get(pub_port, &format!("/?i={i}")).await.unwrap();
        assert_eq!(code, StatusCode::OK);
    }
    tokio::time::sleep(Duration::from_millis(11_500)).await;
    // One more batch and wait another flush to be robust against bucket alignment.
    for i in 0..2 {
        let (code, _, _) = s.public_get(pub_port, &format!("/late={i}")).await.unwrap();
        assert_eq!(code, StatusCode::OK);
    }
    // Allow up to 12s more for the next flush if the previous bucket did not include the requests.
    let deadline = Instant::now() + Duration::from_secs(13);
    loop {
        let metrics = s.get_ok(&format!("/api/apps/{id}/metrics?range=15m")).await;
        let pts = metrics["app"].as_array().cloned().unwrap_or_default();
        let total_reqs: i64 = pts.iter().filter_map(|p| p["req_count"].as_i64()).sum();
        let total_ok: i64 = pts.iter().filter_map(|p| p["status"].get("200").and_then(|v| v.as_i64())).sum();
        let has_latency = pts.iter().any(|p| p["lat_p95"].as_f64().is_some());
        let has_host = metrics["host"].as_array().map(|h| !h.is_empty()).unwrap_or(false);
        if total_reqs >= 4 && total_ok >= 4 && has_latency && has_host {
            assert_eq!(metrics["resolution"], 10);
            let any_mem = pts.iter().any(|p| p["mem_bytes"].as_u64().unwrap_or(0) > 0);
            assert!(any_mem, "process metrics (RSS) should be sampled while running: {metrics}");
            let host_pt = &metrics["host"][0];
            assert!(host_pt["mem_total_bytes"].as_u64().unwrap_or(0) > 0);
            assert!(host_pt["disk_total_bytes"].as_u64().unwrap_or(0) > 0);
            assert!(pts.iter().any(|p| p["cpu_pct"].is_number() && p["threads"].is_number()));
            break;
        }
        if Instant::now() > deadline {
            panic!("metrics were not flushed in time. Last: {metrics}\nlogs:\n{}", s.logs());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let host = s.get_ok("/api/host/metrics?range=15m").await;
    assert_eq!(host["resolution"], 10);
    assert!(!host["host"].as_array().unwrap().is_empty());
    // Disk metrics must describe the filesystem containing KRIEL_DATA_DIR (statvfs on that path).
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let data_dir = s.data_dir.clone();
        let c = std::ffi::CString::new(data_dir.as_os_str().as_bytes()).unwrap();
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::statvfs(c.as_ptr(), &mut st) }, 0);
        let total = st.f_blocks as u64 * st.f_frsize as u64;
        let used = total.saturating_sub(st.f_bavail as u64 * st.f_frsize as u64);
        let hp = &host["host"][0];
        assert_eq!(hp["disk_total_bytes"].as_u64().unwrap(), total, "dashboard disk total should come from KRIEL_DATA_DIR's filesystem");
        let got_used = hp["disk_used_bytes"].as_u64().unwrap() as i128;
        let expected = used as i128;
        assert!((got_used - expected).abs() < 256 * 1024 * 1024, "disk used ({got_used}) should track statvfs(KRIEL_DATA_DIR) ({expected})");
    }
    let (st, err) = s.get(&format!("/api/apps/{id}/metrics?range=1y")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "validation_error");
}

// ============================================================================
// Test 5: deployment mode 2 — separate frontend origin, CORS preflight/errors,
// cross-origin cookie (SameSite=None; Secure), CSRF, SSE, multipart upload,
// scoped API token, KRIEL_SERVE_FRONTEND=false.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cross_origin_frontend_cors_sse_upload_and_tokens() {
    // A tiny static "frontend" on its own origin (different port).
    let fe_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let fe_port = fe_listener.local_addr().unwrap().port();
    let origin = format!("http://127.0.0.1:{fe_port}");
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = fe_listener.accept().await else { break };
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let body = "<!doctype html><title>separate frontend</title><h1>Kriel frontend on another origin</h1>";
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    let fe_client = reqwest::Client::builder().no_proxy().build().unwrap();
    let fe_page = fe_client.get(format!("{origin}/")).send().await.unwrap().text().await.unwrap();
    assert!(fe_page.contains("separate frontend"));

    let s = TestServer::start_with(&[("KRIEL_CORS_ORIGINS", origin.as_str()), ("KRIEL_SERVE_FRONTEND", "false")], false).await;
    let client = &s.client;

    // Backend does not serve the frontend in this mode.
    let (st, body) = s.get("/").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");

    // Preflight for allowed origin.
    let resp = client
        .request(reqwest::Method::OPTIONS, format!("{}/api/apps", s.base))
        .header(ORIGIN, &origin)
        .header("Access-Control-Request-Method", "POST")
        .header("Access-Control-Request-Headers", "content-type, x-csrf-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let h = resp.headers().clone();
    assert_eq!(h.get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(h.get("access-control-allow-credentials").unwrap(), "true");
    let methods = h.get("access-control-allow-methods").unwrap().to_str().unwrap();
    assert!(methods.contains("POST") && methods.contains("DELETE") && methods.contains("PATCH"), "{methods}");
    let allow_headers = h.get("access-control-allow-headers").unwrap().to_str().unwrap().to_ascii_lowercase();
    assert!(allow_headers.contains("x-csrf-token") && allow_headers.contains("content-type"), "{allow_headers}");
    assert!(h.get("access-control-max-age").is_some());
    // Preflight for an origin that is not allowlisted.
    let resp = client
        .request(reqwest::Method::OPTIONS, format!("{}/api/apps", s.base))
        .header(ORIGIN, "http://evil.example")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(resp.headers().get("access-control-allow-origin").is_none());

    // Login cross-origin: wrong password error still carries CORS headers.
    let resp = client
        .post(format!("{}/api/auth/login", s.base))
        .header(ORIGIN, &origin)
        .json(&json!({"username": "admin", "password": "wrong-password"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(resp.headers().get("access-control-allow-credentials").unwrap(), "true");
    let err_body: Value = resp.json().await.unwrap();
    assert_eq!(err_body["error"]["code"], "unauthorized");

    let resp = client
        .post(format!("{}/api/auth/login", s.base))
        .header(ORIGIN, &origin)
        .json(&json!({"username": "admin", "password": ADMIN_PASSWORD}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let h = resp.headers().clone();
    assert_eq!(h.get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(h.get("access-control-allow-credentials").unwrap(), "true");
    let set_cookie = h.get("set-cookie").expect("set-cookie").to_str().unwrap().to_string();
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=None"), "cross-origin cookie must be SameSite=None: {set_cookie}");
    assert!(set_cookie.contains("Secure"), "SameSite=None requires Secure: {set_cookie}");
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();
    let login_body: Value = resp.json().await.unwrap();
    let csrf = login_body["csrf_token"].as_str().unwrap().to_string();

    // Simulate a browser over HTTPS sending the Secure cookie cross-origin: explicit Cookie header.
    let get_cors = |path: String| {
        let client = client.clone();
        let base = s.base.clone();
        let origin = origin.clone();
        let cookie = cookie_pair.clone();
        async move {
            let resp = client.get(format!("{base}{path}")).header(ORIGIN, &origin).header(COOKIE, &cookie).send().await.unwrap();
            let status = resp.status();
            let headers = resp.headers().clone();
            let text = resp.text().await.unwrap();
            (status, headers, serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
        }
    };
    let (st, h, me) = get_cors("/api/auth/me".into()).await;
    assert_eq!(st, StatusCode::OK, "{me}");
    assert_eq!(h.get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(me["user"]["username"], "admin");
    let (st, h, _) = get_cors("/api/apps".into()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h.get("access-control-allow-origin").unwrap(), origin.as_str());
    // Error responses include CORS headers too (browser can read the real error).
    let (st, h, err) = get_cors("/api/apps/does-not-exist".into()).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(err["error"]["code"], "not_found");
    assert_eq!(h.get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(h.get("access-control-allow-credentials").unwrap(), "true");

    // CSRF still applies cross-origin: POST without X-CSRF-Token is rejected, with CORS headers.
    let resp = client
        .post(format!("{}/api/apps", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .json(&json!({"name": "corsapp"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let err: Value = resp.json().await.unwrap();
    assert_eq!(err["error"]["code"], "csrf_failed");

    let pub_port = s.public_range.0 + 5;
    let int_port = s.internal_range.0 + 5;
    let resp = client
        .post(format!("{}/api/apps", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({"name": "corsapp", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http", "idle_sleep": false, "health_type": "tcp", "start_timeout_secs": 10, "grace_secs": 2}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let app: Value = resp.json().await.unwrap();
    let app_id = app["id"].as_str().unwrap().to_string();

    // Cross-origin SSE: response is streamable and carries CORS headers.
    let mut sse_resp = client
        .get(format!("{}/api/stream", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .header(ACCEPT, "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    assert_eq!(sse_resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    assert_eq!(sse_resp.headers().get("access-control-allow-credentials").unwrap(), "true");
    let first = read_sse_until(&mut sse_resp, "event: snapshot", Duration::from_secs(5)).await;
    assert!(first.contains("corsapp"), "snapshot should include the new app: {first}");

    // Cross-origin multipart upload + commit deploy (cookie + CSRF + Origin).
    let bin = std::fs::read(testapp_bin()).unwrap();
    let app_file = if cfg!(windows) { "kriel-testapp.exe" } else { "kriel-testapp" };
    let zip_bytes = make_zip(&[("VERSION", b"cors-1".as_slice(), 0o644), (app_file, bin.as_slice(), 0o755)]);
    let form = reqwest::multipart::Form::new()
        .text("kind", "archive".to_string())
        .part("file", reqwest::multipart::Part::bytes(zip_bytes.clone()).file_name("cors.zip".to_string()));
    let resp = client
        .post(format!("{}/api/deploys/upload?filename=cors.zip", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .header("X-CSRF-Token", &csrf)
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "cross-origin upload failed: {}", resp.text().await.unwrap_or_default());
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let upload: Value = resp.json().await.unwrap();
    assert_eq!(upload["kind"], "archive");
    let upload_id = upload["upload_id"].as_str().unwrap().to_string();
    let resp = client
        .post(format!("{}/api/apps/{app_id}/deploys", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({"upload_id": upload_id, "entrypoint": app_file}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let dep: Value = resp.json().await.unwrap();
    let dep_id = dep["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (st, _, d) = get_cors(format!("/api/apps/{app_id}/deploys/{dep_id}")).await;
        assert_eq!(st, StatusCode::OK, "{d}");
        if d["status"] != "running" {
            assert_eq!(d["status"], "succeeded", "cross-origin deploy failed: {d}\nlogs:\n{}", s.logs());
            break;
        }
        assert!(Instant::now() < deadline, "cross-origin deploy timed out: {d}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let (code, body, _) = s.public_get(pub_port, "/version").await.expect("public version");
    assert_eq!(code, StatusCode::OK);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["version"], "cors-1");

    // Scoped API token: create via session, then upload with Authorization: Bearer (no cookie/CSRF).
    let resp = client
        .post(format!("{}/api/tokens", s.base))
        .header(ORIGIN, &origin)
        .header(COOKIE, &cookie_pair)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({"name": "ci", "scopes": ["deploy"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let tok: Value = resp.json().await.unwrap();
    let token = tok["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("kriel_"));
    assert!(tok["record"]["token_prefix"].as_str().unwrap().len() >= 8);

    let resp = client
        .post(format!("{}/api/deploys/upload?filename=ci.zip&kind=archive", s.base))
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(zip_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "CI upload failed: {}", resp.text().await.unwrap_or_default());
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let ci_upload: Value = resp.json().await.unwrap();
    assert_eq!(ci_upload["executables"][0]["compatible"], true);
    // Fetch-from-URL is in the deploy scope too: a bad URL is a validation error, not a 403 scope error.
    let resp = client
        .post(format!("{}/api/deploys/fetch-url", s.base))
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({"url": "ftp://example.com/app", "kind": "executable"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let bad_url: Value = resp.json().await.unwrap();
    assert_eq!(bad_url["error"]["code"], "validation_error");
    // Deploy token is limited to deploy routes; admin/session routes are forbidden (with CORS headers).
    let resp = client.get(format!("{}/api/tokens", s.base)).header(ORIGIN, &origin).header(AUTHORIZATION, format!("Bearer {token}")).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(resp.headers().get("access-control-allow-origin").unwrap(), origin.as_str());
    let err: Value = resp.json().await.unwrap();
    assert_eq!(err["error"]["code"], "forbidden");
    let resp = client
        .post(format!("{}/api/apps", s.base))
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({"name": "nope"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    // Deploy the CI-uploaded archive using the bearer token (no CSRF needed).
    let resp = client
        .post(format!("{}/api/apps/{app_id}/deploys", s.base))
        .header(ORIGIN, &origin)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({"upload_id": ci_upload["upload_id"], "entrypoint": app_file}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::ACCEPTED);
    let dep2: Value = resp.json().await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let resp = client
            .get(format!("{}/api/apps/{app_id}/deploys/{}", s.base, dep2["id"].as_str().unwrap()))
            .header(ORIGIN, &origin)
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let d: Value = resp.json().await.unwrap();
        if d["status"] != "running" {
            assert_eq!(d["status"], "succeeded", "token deploy failed: {d}\nlogs:\n{}", s.logs());
            break;
        }
        assert!(Instant::now() < deadline, "token deploy timed out");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let rels = s.get_ok(&format!("/api/apps/{app_id}/releases")).await;
    assert_eq!(rels.as_array().unwrap().len(), 2);
}

// ============================================================================
// Test 6: CLI systemd import (dry run + --apply) followed by server start,
// file browser restricted to KRIEL_ALLOWED_ROOTS, executable check.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cli_systemd_import_and_allowed_roots_file_browser() {
    let dir = tempfile::tempdir().unwrap();
    let pub_len = 20;
    let public_start = free_range(pub_len);
    let public_range = (public_start, public_start + pub_len - 1);
    let internal_start = free_range_outside(80, public_start, pub_len);
    let internal_range = (internal_start, internal_start + 79);
    let dashboard = free_port();
    let root_path = dir.path().to_path_buf();
    let env_path = write_env_file(dir.path(), dashboard, public_range, internal_range, &[]);
    let unit_dir = dir.path().join("units");
    std::fs::create_dir_all(&unit_dir).unwrap();
    let p1 = public_range.0 + 2;
    let p2 = internal_range.0 + 2;
    let exe = testapp_bin();
    std::fs::write(unit_dir.join("demo-proxy.socket"), format!("[Unit]\nDescription=demo socket\n[Socket]\nListenStream=0.0.0.0:{p1}\n")).unwrap();
    std::fs::write(unit_dir.join("demo-proxy.service"), format!("[Service]\nExecStart=/lib/systemd/systemd-socket-proxyd --exit-idle-time=10min 127.0.0.1:{p2}\n")).unwrap();
    std::fs::write(
        unit_dir.join("demo.service"),
        format!(
            "[Unit]\nDescription=demo\n[Service]\nEnvironment=PORT={p2} GREETING=\"hello systemd\"\nWorkingDirectory={}\nExecStart={} --port {p2}\n",
            dir.path().display(),
            exe.display()
        ),
    )
    .unwrap();

    // CLI dry run.
    let out = base_command(&env_path).arg("import-systemd").arg("--dir").arg(&unit_dir).arg("--json").output().expect("run import dry-run");
    assert!(out.status.success(), "dry-run failed: {}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let scan: Value = serde_json::from_slice(&out.stdout).expect("scan json");
    if !cfg!(target_os = "linux") {
        assert_eq!(scan["available"], false);
        return;
    }
    let units = scan["units"].as_array().unwrap();
    assert_eq!(units.len(), 1, "{scan}");
    let unit = &units[0];
    assert_eq!(unit["name"], "demo");
    assert_eq!(unit["public_port"], p1);
    assert_eq!(unit["internal_port"], p2);
    assert_eq!(unit["idle_timeout_secs"], 600);
    assert_eq!(unit["proxy_mode"], "tcp");
    assert_eq!(unit["executable_path"], exe.display().to_string());
    let args = unit["args_template"].as_str().unwrap();
    assert!(args.contains("--port {port}"), "args_template should replace the internal port with {{port}}: {args}");
    let env_names: Vec<&str> = unit["env"].as_array().unwrap().iter().filter_map(|e| e["key"].as_str()).collect();
    assert!(env_names.contains(&"GREETING") && !env_names.contains(&"PORT"), "{env_names:?}");

    // CLI apply (imports into the database; the app starts asleep and is served by Kriel on next start).
    let out = base_command(&env_path).arg("import-systemd").arg("--dir").arg(&unit_dir).arg("--apply").arg("--name").arg("demo").arg("--json").output().expect("run import apply");
    assert!(out.status.success(), "apply failed: {}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let applied: Value = serde_json::from_slice(&out.stdout).expect("apply json");
    assert_eq!(applied["created"].as_array().unwrap().len(), 1, "{applied}");
    assert_eq!(applied["errors"].as_array().unwrap().len(), 0, "{applied}");

    // Now start Kriel on that data dir and log in.
    let mut srv = TestServer::spawn_in(dir, dashboard, public_range, internal_range, &[], true).await;
    let apps = srv.get_ok("/api/apps").await;
    let apps = apps.as_array().unwrap();
    assert_eq!(apps.len(), 1, "{apps:?}");
    let app = &apps[0];
    assert_eq!(app["name"], "demo");
    assert_eq!(app["public_port"], p1);
    assert_eq!(app["internal_port"], p2);
    assert_eq!(app["proxy_mode"], "tcp");
    assert_eq!(app["idle_sleep"], true);
    assert_eq!(app["runtime"]["state"], "asleep", "imported socket-activated app starts asleep: {app}");
    let app_id = app["id"].as_str().unwrap().to_string();
    let detail = srv.get_ok(&format!("/api/apps/{app_id}")).await;
    assert_eq!(detail["health_type"], "tcp");
    assert_eq!(detail["runtime"]["current_release_version"], 1);
    assert!(detail["args_template"].as_str().unwrap().contains("{port}"));
    let releases = srv.get_ok(&format!("/api/apps/{app_id}/releases")).await;
    let rel = &releases.as_array().unwrap()[0];
    assert_eq!(rel["source_type"], "path");
    assert_eq!(rel["active"], true);
    assert!(rel["sha256"].as_str().unwrap().len() == 64);
    assert!(rel["mtime"].is_number());
    // Waking the imported app via its public port works and env was imported.
    let (code, body, _) = srv.public_get(p1, "/env").await.expect("imported app cold start");
    assert_eq!(code, StatusCode::OK, "{body}");
    let env_json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(env_json["KRIEL_TEST_MARKER"], "", "env: {env_json}");
    let (_, body2, _) = srv.public_get(p1, "/headers").await.unwrap();
    let h: Value = serde_json::from_str(&body2).unwrap();
    assert!(h["host"].as_str().unwrap().contains(&p1.to_string()), "TCP proxy preserves Host: {h}");

    // File browser: only inside KRIEL_ALLOWED_ROOTS.
    let listing = srv.get_ok(&format!("/api/fs/list?path={}", root_path.display())).await;
    assert_eq!(listing["path"].as_str().unwrap().ends_with(""), true);
    let names: Vec<&str> = listing["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert!(names.contains(&"units"), "entries: {names:?}");
    let units_listing = srv.get_ok(&format!("/api/fs/list?path={}", unit_dir.display())).await;
    let names: Vec<&str> = units_listing["entries"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
    assert!(names.contains(&"demo.service"), "entries: {names:?}");
    // Asking for a folder outside the roots is forbidden.
    let outside = if cfg!(windows) { std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()) } else { "/".to_string() };
    let (st, err) = srv.get(&format!("/api/fs/list?path={outside}")).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "outside root should be forbidden: {err}");
    assert_eq!(err["error"]["code"], "forbidden");
    // Executable check works inside an allowed root.
    let (st, chk) = srv.post("/api/fs/check-executable", json!({"path": exe.display().to_string()})).await;
    assert!(st.is_success(), "check-executable failed: {st} {chk}");
    assert_eq!(chk["compatible"], true, "{chk}");
    let (st, _) = srv.post("/api/fs/check-executable", json!({"path": outside})).await;
    assert!(st == StatusCode::FORBIDDEN || st == StatusCode::BAD_REQUEST, "outside path must not be inspected: {st}");

    // API scan endpoint responds (on Linux it scans /etc/systemd/system).
    let api_scan = srv.get_ok("/api/import/systemd").await;
    assert_eq!(api_scan["available"], cfg!(target_os = "linux"));

    // Restart Kriel in-process state is clean: shutdown happens on drop via SIGTERM.
    srv.csrf.clear();
}



// ============================================================================
// Test 7: URL upload source — server-side download (redirect + chunked + archive),
// deploy, size limit, scheme validation and audit entry.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn url_fetch_single_executable_and_archive() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let bin = std::fs::read(testapp_bin()).expect("read testapp binary");
    let app_file = if cfg!(windows) { "kriel-testapp.exe" } else { "kriel-testapp" };
    let zip_bytes = make_zip(&[("VERSION", b"url-v2".as_slice(), 0o644), (format!("bin/{app_file}").as_str(), bin.as_slice(), 0o755)]);
    let fetch_name = format!("my-testapp{}", if cfg!(windows) { ".exe" } else { ".bin" });

    // A tiny local artifact server: redirect, chunked executable with Content-Disposition,
    // zip archive by URL filename, oversized Content-Length and a 404.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let artifact_port = listener.local_addr().unwrap().port();
    let bin_srv = bin.clone();
    let zip_srv = zip_bytes.clone();
    let fetch_name_srv = fetch_name.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let bin = bin_srv.clone();
            let zip = zip_srv.clone();
            let fetch_name = fetch_name_srv.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 2048];
                loop {
                    match tokio::time::timeout(Duration::from_secs(5), sock.read(&mut tmp)).await {
                        Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
                        Ok(Ok(n)) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                let head = String::from_utf8_lossy(&buf);
                let path = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("/").to_string();
                match path.as_str() {
                    "/redirect" => {
                        let _ = sock.write_all(b"HTTP/1.1 302 Found\r\nLocation: /download/chunked-app\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                    "/download/chunked-app" => {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{fetch_name}\"\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        );
                        if sock.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        for chunk in bin.chunks(256 * 1024) {
                            let size = format!("{:x}\r\n", chunk.len());
                            if sock.write_all(size.as_bytes()).await.is_err() || sock.write_all(chunk).await.is_err() || sock.write_all(b"\r\n").await.is_err() {
                                return;
                            }
                        }
                        let _ = sock.write_all(b"0\r\n\r\n").await;
                    }
                    "/archive.zip" => {
                        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", zip.len());
                        let _ = sock.write_all(header.as_bytes()).await;
                        let _ = sock.write_all(&zip).await;
                    }
                    "/too-big" => {
                        let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 999999999\r\nConnection: close\r\n\r\n").await;
                    }
                    _ => {
                        let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                }
                let _ = sock.shutdown().await;
            });
        }
    });
    let artifact = format!("http://127.0.0.1:{artifact_port}");

    let s = TestServer::start(&[]).await;
    let pub_port = s.public_range.0 + 6;
    let int_port = s.internal_range.0 + 6;
    let app = s
        .create_app(json!({
            "name": "urlapp", "public_port": pub_port, "internal_port": int_port, "proxy_mode": "http",
            "idle_sleep": false, "health_type": "tcp", "start_timeout_secs": 10, "grace_secs": 2, "restart_policy": "on-failure"
        }))
        .await;
    let id = start_ok(&app).await;

    // Validation errors never touch the network.
    for bad in ["", "ftp://example.com/app", "file:///etc/passwd", "https://user:pass@example.com/app", "not a url"] {
        let (st, err) = s.post("/api/deploys/fetch-url", json!({"url": bad, "kind": "executable"})).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "bad url {bad:?} should be rejected: {err}");
        assert_eq!(err["error"]["code"], "validation_error", "{err}");
    }
    // A 404 from the remote server is a 502 fetch_failed (not an empty upload).
    let (st, err) = s.post("/api/deploys/fetch-url", json!({"url": format!("{artifact}/missing"), "kind": "executable"})).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{err}");
    assert_eq!(err["error"]["code"], "fetch_failed");
    // Content-Length above KRIEL_MAX_UPLOAD_SIZE is rejected with 413 before downloading.
    let (st, err) = s.post("/api/deploys/fetch-url", json!({"url": format!("{artifact}/too-big"), "kind": "executable"})).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE, "{err}");
    assert_eq!(err["error"]["code"], "payload_too_large");

    // v1: redirect -> chunked executable, filename from Content-Disposition.
    let (st, info) = s.post("/api/deploys/fetch-url", json!({"url": format!("{artifact}/redirect"), "kind": "executable"})).await;
    assert!(st.is_success(), "fetch-url failed: {st} {info}\nlogs:\n{}", s.logs());
    assert_eq!(info["kind"], "executable");
    assert_eq!(info["filename"], fetch_name.as_str());
    assert_eq!(info["size"], bin.len());
    assert_eq!(info["executables"][0]["compatible"], true, "{info}");
    let up1 = info["upload_id"].as_str().unwrap().to_string();
    let (st, dep) = s.deploy_upload(&id, &up1, None, Some("from url")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "deploy fetched executable: {dep}");
    let d = s.wait_deploy(&id, dep["id"].as_str().unwrap()).await;
    assert_eq!(d["status"], "succeeded", "deploy from URL failed: {d}\nlogs:\n{}", s.logs());
    assert_eq!(d["release_version"], 1);
    s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    let (code, body, _) = s.public_get(pub_port, "/").await.expect("public GET after URL deploy");
    assert_eq!(code, StatusCode::OK);
    assert!(body.contains("kriel-testapp"));

    // v2: archive fetched by URL; kind is inferred from the URL filename (.zip).
    let (st, info2) = s.post("/api/deploys/fetch-url", json!({"url": format!("{artifact}/archive.zip")})).await;
    assert!(st.is_success(), "fetch archive failed: {st} {info2}");
    assert_eq!(info2["kind"], "archive");
    assert_eq!(info2["filename"], "archive.zip");
    assert_eq!(info2["executables"][0]["compatible"], true, "{info2}");
    let entry = format!("bin/{app_file}");
    let up2 = info2["upload_id"].as_str().unwrap().to_string();
    let (st, dep2) = s.deploy_upload(&id, &up2, Some(entry.as_str()), Some("archive from url")).await;
    assert_eq!(st, StatusCode::ACCEPTED, "{dep2}");
    let d2 = s.wait_deploy(&id, dep2["id"].as_str().unwrap()).await;
    assert_eq!(d2["status"], "succeeded", "{d2}\nlogs:\n{}", s.logs());
    assert_eq!(d2["release_version"], 2);
    s.wait_state(&id, &["healthy"], Duration::from_secs(6)).await;
    let (_, v, _) = s.public_get(pub_port, "/version").await.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&v).unwrap()["version"], "url-v2");

    // The fetch was audited.
    let audit = s.get_ok("/api/audit?limit=100").await;
    assert!(
        audit.as_array().unwrap().iter().any(|e| e["action"] == "deploy.fetched_url"),
        "audit should record URL fetches: {audit}"
    );
}

// ============================================================================
// Test 8: Ctrl+C / SIGINT shutdown is not blocked by open SSE live streams.
// ============================================================================
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sigint_shutdown_closes_open_sse_streams_and_exits() {
    let mut s = TestServer::start(&[]).await;
    let mut sse = s
        .client
        .get(format!("{}/api/stream", s.base))
        .header(ACCEPT, "text/event-stream")
        .send()
        .await
        .expect("open /api/stream");
    assert_eq!(sse.status(), StatusCode::OK);
    let first = read_sse_until(&mut sse, "event: snapshot", Duration::from_secs(5)).await;
    assert!(first.contains("event: snapshot"));

    // Keep the SSE response open (like a browser dashboard tab) and send Ctrl+C (SIGINT).
    let mut child = s.child.take().expect("child process");
    let started = Instant::now();
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    let mut status = None;
    while started.elapsed() < Duration::from_secs(6) {
        if let Ok(Some(st)) = child.try_wait() {
            status = Some(st);
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let elapsed = started.elapsed();
    assert!(status.is_some(), "Kriel did not exit within 6s after SIGINT with an open SSE connection");
    assert!(status.unwrap().success(), "Kriel should exit cleanly after SIGINT");
    assert!(elapsed < Duration::from_secs(4), "shutdown took too long with an open SSE stream: {elapsed:?}");
    // The SSE response must have ended too (or been reset) rather than hanging forever.
    let ended = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match sse.chunk().await {
                Ok(Some(_)) => continue,
                _ => break,
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "SSE stream did not end after shutdown");
}

// ============================================================================
// Test 9: Sub-users and per-user permissions.
// ============================================================================
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn subuser_permissions_and_management() {
    async fn call(
        client: &reqwest::Client,
        base: &str,
        csrf: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut rb = client.request(method.clone(), format!("{base}{path}"));
        if let Some(b) = body {
            rb = rb.json(&b);
        }
        if matches!(method, reqwest::Method::POST | reqwest::Method::PUT | reqwest::Method::PATCH | reqwest::Method::DELETE) {
            rb = rb.header("X-CSRF-Token", csrf);
        }
        let resp = rb.send().await.expect("subuser request");
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    let s = TestServer::start(&[]).await;

    // Admin creates a sub-user without delete permission and without user management.
    let (st, created) = s
        .post(
            "/api/users",
            json!({
                "username": "helper",
                "password": "helper-password-123",
                "can_manage_users": false,
                "can_delete_services": false,
            }),
        )
        .await;
    assert!(st.is_success(), "create sub-user failed: {st} {created}");
    assert_eq!(created["role"], "subuser");
    assert_eq!(created["can_manage_users"], false);
    assert_eq!(created["can_delete_services"], false);
    assert_eq!(created["can_manage_services"], true);
    assert_eq!(created["can_manage_game_files"], true);

    // Sub-user signs in with their own session.
    let jar = Arc::new(reqwest::cookie::Jar::default());
    let hclient = reqwest::Client::builder()
        .cookie_provider(jar)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .unwrap();
    let resp = hclient
        .post(format!("{}/api/auth/login", s.base))
        .json(&json!({"username": "helper", "password": "helper-password-123"}))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "sub-user login failed: {}", resp.status());
    let login: Value = resp.json().await.unwrap();
    assert_eq!(login["user"]["role"], "subuser");
    assert_eq!(login["user"]["can_delete_services"], false);
    let hcsrf = login["csrf_token"].as_str().unwrap().to_string();

    // Full read access and service creation are allowed.
    let (st, me) = call(&hclient, &s.base, &hcsrf, reqwest::Method::GET, "/api/auth/me", None).await;
    assert_eq!(st, StatusCode::OK, "{me}");
    assert_eq!(me["user"]["username"], "helper");
    let (st, apps) = call(&hclient, &s.base, &hcsrf, reqwest::Method::GET, "/api/apps", None).await;
    assert_eq!(st, StatusCode::OK, "{apps}");
    let (st, app) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::POST,
        "/api/apps",
        Some(json!({"name": "helper-app"})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "sub-user should create apps: {app}");
    let app_id = app["id"].as_str().unwrap().to_string();

    // User management is denied until permission is granted.
    let (st, body) = call(&hclient, &s.base, &hcsrf, reqwest::Method::GET, "/api/users", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "forbidden");

    // Delete service permission is denied.
    let (st, body) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::DELETE,
        &format!("/api/apps/{app_id}"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "sub-user deleted app without permission: {body}");

    // Admin grants delete permission; sub-user can now delete.
    let (st, updated) = s.patch("/api/users/helper", json!({"can_delete_services": true})).await;
    assert!(st.is_success(), "grant delete failed: {st} {updated}");
    assert_eq!(updated["can_delete_services"], true);
    let (st, body) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::DELETE,
        &format!("/api/apps/{app_id}"),
        None,
    )
    .await;
    assert!(st.is_success(), "delete after grant failed: {st} {body}");

    // Admin grants user-management permission; sub-user can manage other sub-users but not admin or self.
    let (st, updated) = s.patch("/api/users/helper", json!({"can_manage_users": true})).await;
    assert!(st.is_success(), "grant manage users failed: {st} {updated}");
    assert_eq!(updated["can_manage_users"], true);
    let (st, users) = call(&hclient, &s.base, &hcsrf, reqwest::Method::GET, "/api/users", None).await;
    assert_eq!(st, StatusCode::OK, "{users}");
    let (st, second) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::POST,
        "/api/users",
        Some(json!({"username": "second", "password": "second-password-123"})),
    )
    .await;
    assert!(st.is_success(), "sub-user manager should create sub-users: {st} {second}");
    assert_eq!(second["role"], "subuser");
    let (st, body) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::PATCH,
        "/api/users/admin",
        Some(json!({"can_delete_services": false})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "sub-user must not modify admin: {body}");
    let (st, body) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::DELETE,
        "/api/users/helper",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN, "sub-user must not delete self: {body}");
    let (st, body) = call(
        &hclient,
        &s.base,
        &hcsrf,
        reqwest::Method::DELETE,
        "/api/users/second",
        None,
    )
    .await;
    assert!(st.is_success(), "sub-user manager should delete other sub-user: {st} {body}");

    // Deleting a user revokes their sessions immediately.
    let (st, _) = s.patch("/api/users/helper", json!({"password": "helper-password-456"})).await;
    assert!(st.is_success());
    let (st, body) = call(&hclient, &s.base, &hcsrf, reqwest::Method::GET, "/api/auth/me", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "password reset should sign the sub-user out: {body}");
}
