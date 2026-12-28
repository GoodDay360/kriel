//! Built-in reverse proxy (replaces systemd-socket-proxyd).
//! * TCP mode: raw bidirectional copy with connection/byte counters.
//! * HTTP mode: hyper reverse proxy with status/latency metrics, X-Forwarded-* headers and
//!   WebSocket/HTTP upgrade support.
//! In both modes a request/connection arriving while the app sleeps holds until the app is ready
//! (cold start), coalesced by the supervisor, and never fails just because the app was asleep.
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use futures_util::StreamExt;
use http_body_util::BodyExt;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use std::collections::HashMap;

use crate::models::ProxyMode;
use crate::state::AppState as ServerState;
use crate::supervisor::AppRuntime;

pub struct BindError {
    pub message: String,
    pub addr_in_use: bool,
}

pub struct ProxyHandle {
    pub app_id: String,
    pub mode: ProxyMode,
    pub bind_host: String,
    pub bind_addr: String,
    pub public_port: u16,
    pub target_port: Arc<AtomicU16>,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl ProxyHandle {
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(Duration::from_secs(3), &mut task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
        }
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        // If shutdown() was not awaited, the accept loop still receives the signal and exits on its own.
    }
}

fn map_bind_error(host: &str, port: u16, e: std::io::Error) -> BindError {
    let in_use = e.kind() == std::io::ErrorKind::AddrInUse;
    BindError {
        message: if in_use {
            format!("public port {port} on {host} is already in use by another program")
        } else {
            format!("cannot bind public port {port} on {host}: {e}")
        },
        addr_in_use: in_use,
    }
}

pub async fn bind_proxy(
    state: &Arc<ServerState>,
    rt: &Arc<AppRuntime>,
    bind_host: &str,
    public_port: u16,
    mode: ProxyMode,
    target_port: Arc<AtomicU16>,
) -> Result<ProxyHandle, BindError> {
    let (tx, rx) = oneshot::channel::<()>();
    let app_id = rt.app_id.clone();
    let bind_addr = format!("{bind_host}:{public_port}");
    let task = if mode == ProxyMode::Udp {
        let sock = UdpSocket::bind((bind_host, public_port)).await.map_err(|e| map_bind_error(bind_host, public_port, e))?;
        tokio::spawn(udp_accept_loop(sock, rt.clone(), target_port.clone(), rx))
    } else {
        let listener = TcpListener::bind((bind_host, public_port)).await.map_err(|e| map_bind_error(bind_host, public_port, e))?;
        if mode.is_http() {
            let client = Client::builder(TokioExecutor::new())
                .pool_max_idle_per_host(0)
                .build_http::<Body>();
            let ctx = ProxyCtx { state: state.clone(), rt: rt.clone(), target_port: target_port.clone(), client };
            let app = Router::new().fallback(any(http_proxy_handler)).with_state(ctx);
            tokio::spawn(async move {
                let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                    .with_graceful_shutdown(async move {
                        let _ = rx.await;
                    })
                    .await;
            })
        } else {
            let rt2 = rt.clone();
            tokio::spawn(tcp_accept_loop(listener, rt2, rx))
        }
    };
    Ok(ProxyHandle {
        app_id,
        mode,
        bind_host: bind_host.to_string(),
        bind_addr,
        public_port,
        target_port,
        shutdown: Some(tx),
        task: Some(task),
    })
}

async fn tcp_accept_loop(listener: TcpListener, rt: Arc<AppRuntime>, mut shutdown: oneshot::Receiver<()>) {
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            res = listener.accept() => {
                match res {
                    Ok((stream, _peer)) => {
                        let rt = rt.clone();
                        tokio::spawn(async move { handle_tcp_connection(rt, stream).await; });
                    }
                    Err(e) => {
                        tracing::warn!("proxy accept error for {}: {e}", rt.app_id);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
}

/// Holds an active connection/request slot: keeps an owned read lock on the runtime gate (so the
/// idle monitor cannot put the app to sleep while traffic is in flight) and updates metrics.
struct ActiveGuard {
    rt: Arc<AppRuntime>,
    _gate: tokio::sync::OwnedRwLockReadGuard<()>,
}

impl ActiveGuard {
    async fn acquire(rt: Arc<AppRuntime>) -> Self {
        let gate = rt.gate.clone().read_owned().await;
        let now = crate::models::now_ms();
        rt.metrics.active_inc(now);
        rt.touch_activity(now);
        ActiveGuard { rt, _gate: gate }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let now = crate::models::now_ms();
        self.rt.metrics.active_dec(now);
        self.rt.touch_activity(now);
    }
}

async fn ensure_ready_with_slot(rt: &Arc<AppRuntime>, state: &Arc<ServerState>) -> Result<ActiveGuard, String> {
    // Fast path: app ready, take a slot, re-check (idle monitor may have slept it between checks).
    loop {
        if rt.is_ready() {
            let guard = ActiveGuard::acquire(rt.clone()).await;
            if rt.is_ready() {
                return Ok(guard);
            }
            drop(guard);
            continue;
        }
        state.manager.ensure_awake(&rt.app_id).await.map_err(|e| e.message.clone())?;
    }
}

async fn handle_tcp_connection(rt: Arc<AppRuntime>, mut client: TcpStream) {
    let Ok(state) = rt.upgrade_state() else { return };
    let guard = match ensure_ready_with_slot(&rt, &state).await {
        Ok(g) => g,
        Err(e) => {
            tracing::debug!("tcp proxy {} closing connection: {e}", rt.app_id);
            return;
        }
    };
    let port = rt.target_port.load(Ordering::Relaxed);
    let upstream = match tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(("127.0.0.1", port))).await {
        Ok(Ok(s)) => s,
        _ => {
            tracing::debug!("tcp proxy {} could not connect to 127.0.0.1:{port}", rt.app_id);
            return;
        }
    };
    let mut upstream = upstream;
    match tokio::io::copy_bidirectional(&mut client, &mut upstream).await {
        Ok((from_client, from_server)) => {
            rt.metrics.add_tcp_bytes(from_client, from_server);
        }
        Err(e) => tracing::debug!("tcp proxy {} connection ended: {e}", rt.app_id),
    }
    drop(guard);
}

#[derive(Clone)]
struct ProxyCtx {
    state: Arc<ServerState>,
    rt: Arc<AppRuntime>,
    target_port: Arc<AtomicU16>,
    client: Client<HttpConnector, Body>,
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str().to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization" | "proxy-connection" | "te" | "trailer" | "transfer-encoding" | "upgrade"
    )
}

fn error_503(message: &str) -> Response {
    let body = json!({ "error": { "code": "start_failed", "message": message } });
    (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
}

async fn http_proxy_handler(
    State(ctx): State<ProxyCtx>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
) -> Response {
    let started = Instant::now();
    let rt = ctx.rt.clone();
    let is_upgrade = req.headers().get(header::UPGRADE).is_some();

    let guard = match ensure_ready_with_slot(&rt, &ctx.state).await {
        Ok(g) => g,
        Err(e) => {
            rt.metrics.record_request(503, started.elapsed().as_secs_f64() * 1000.0, 0);
            return error_503(&e);
        }
    };

    let client_upgrade = if is_upgrade { Some(hyper::upgrade::on(&mut req)) } else { None };

    let original_headers = req.headers().clone();
    let bytes_in: u64 = original_headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let forwarded_for = match original_headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        Some(existing) if !existing.is_empty() => format!("{existing}, {}", peer.ip()),
        _ => peer.ip().to_string(),
    };
    let original_host = original_headers.get(header::HOST).cloned();
    let path_and_query = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_else(|| "/".into());
    let method = req.method().clone();
    let port = ctx.target_port.load(Ordering::Relaxed);

    let mut fwd_headers = HeaderMap::new();
    for (name, value) in original_headers.iter() {
        if name == header::HOST {
            continue;
        }
        if is_hop_by_hop(name) && !(is_upgrade && (name == header::CONNECTION || name == header::UPGRADE)) {
            continue;
        }
        fwd_headers.append(name.clone(), value.clone());
    }
    if let Some(h) = &original_host {
        fwd_headers.insert(header::HOST, h.clone());
    }
    if let Ok(v) = HeaderValue::from_str(&forwarded_for) {
        fwd_headers.insert("x-forwarded-for", v);
    }
    fwd_headers.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    if let Some(h) = &original_host {
        fwd_headers.insert("x-forwarded-host", h.clone());
    }
    if let Ok(v) = HeaderValue::from_str(&peer.ip().to_string()) {
        fwd_headers.insert("x-real-ip", v);
    }

    let uri = match format!("http://127.0.0.1:{port}{path_and_query}").parse::<hyper::Uri>() {
        Ok(u) => u,
        Err(e) => {
            rt.metrics.record_request(502, started.elapsed().as_secs_f64() * 1000.0, bytes_in);
            return (StatusCode::BAD_GATEWAY, format!("invalid request URI: {e}")).into_response();
        }
    };

    let mut fwd = hyper::Request::builder().method(method).uri(uri).body(req.into_body()).expect("request build");
    *fwd.headers_mut() = fwd_headers;

    let mut upstream = match ctx.client.request(fwd).await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!("http proxy {} upstream error on 127.0.0.1:{port}: {e}", rt.app_id);
            rt.metrics.record_request(502, started.elapsed().as_secs_f64() * 1000.0, bytes_in);
            return (StatusCode::BAD_GATEWAY, "Bad Gateway: app did not accept the request").into_response();
        }
    };

    let status = upstream.status();
    let latency_ms = started.elapsed().as_secs_f64() * 1000.0;

    if status == StatusCode::SWITCHING_PROTOCOLS {
        // WebSocket / HTTP upgrade: forward the 101 response and splice both upgraded streams.
        let server_upgrade = hyper::upgrade::on(&mut upstream);
        if let Some(client_upgrade) = client_upgrade {
            let rt2 = rt.clone();
            tokio::spawn(async move {
                let _guard = guard;
                match tokio::try_join!(server_upgrade, client_upgrade) {
                    Ok((server_io, client_io)) => {
                        let mut a = TokioIo::new(server_io);
                        let mut b = TokioIo::new(client_io);
                        match tokio::io::copy_bidirectional(&mut a, &mut b).await {
                            Ok((from_client, from_server)) => {
                                rt2.metrics.add_tcp_bytes(from_client, from_server);
                            }
                            Err(e) => tracing::debug!("websocket proxy {} ended: {e}", rt2.app_id),
                        }
                    }
                    Err(e) => tracing::debug!("websocket upgrade {} failed: {e}", rt2.app_id),
                }
                rt2.metrics.record_request(101, latency_ms, bytes_in);
            });
        } else {
            rt.metrics.record_request(101, latency_ms, bytes_in);
            drop(guard);
        }
        let mut out = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
        for (k, v) in upstream.headers() {
            if k != header::CONNECTION && k != header::UPGRADE && k != header::TRANSFER_ENCODING {
                out = out.header(k, v);
            }
        }
        if let Some(u) = upstream.headers().get(header::UPGRADE) {
            out = out.header(header::UPGRADE, u.clone());
        }
        out = out.header(header::CONNECTION, "Upgrade");
        return out.body(Body::empty()).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }

    rt.metrics.record_request(status.as_u16(), latency_ms, bytes_in);

    let mut out = Response::builder().status(status);
    for (k, v) in upstream.headers() {
        if is_hop_by_hop(k) {
            continue;
        }
        out = out.header(k, v);
    }
    let rt_body = rt.clone();
    let data_stream = upstream.into_body().into_data_stream();
    let guarded = async_stream::stream! {
        let mut data = Box::pin(data_stream);
        let _keep_guard = guard;
        while let Some(chunk) = data.next().await {
            if let Ok(bytes) = &chunk {
                rt_body.metrics.add_bytes_out(bytes.len() as u64);
            }
            yield chunk.map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) });
        }
    };
    out.body(Body::from_stream(guarded)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}


// ---------------- UDP proxy (one NAT-style session per client address) ----------------

struct UdpSession {
    tx: mpsc::Sender<Vec<u8>>,
    last_active: std::time::Instant,
}

async fn udp_accept_loop(sock: UdpSocket, rt: Arc<AppRuntime>, target_port: Arc<AtomicU16>, mut shutdown: oneshot::Receiver<()>) {
    let sock = Arc::new(sock);
    let mut sessions: HashMap<SocketAddr, UdpSession> = HashMap::new();
    let mut buf = vec![0u8; 65535];
    let idle_timeout = Duration::from_secs(60);
    const MAX_UDP_SESSIONS: usize = 256;
    let mut cleanup = tokio::time::interval(Duration::from_secs(10));
    cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            _ = cleanup.tick() => {
                let now = std::time::Instant::now();
                sessions.retain(|_, s| now.duration_since(s.last_active) < idle_timeout);
            }
            res = sock.recv_from(&mut buf) => {
                let (n, peer) = match res {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!("udp proxy recv error for {}: {e}", rt.app_id);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let mut packet = buf[..n].to_vec();
                if let Some(sess) = sessions.get_mut(&peer) {
                    sess.last_active = std::time::Instant::now();
                    match sess.tx.try_send(packet) {
                        Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => continue,
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            sessions.remove(&peer);
                            packet = buf[..n].to_vec();
                        }
                    }
                }
                if sessions.len() >= MAX_UDP_SESSIONS {
                    // Evict the least-recently-active session instead of growing without bound.
                    if let Some(oldest) = sessions.iter().min_by_key(|(_, s)| s.last_active).map(|(addr, _)| *addr) {
                        sessions.remove(&oldest);
                    }
                }
                let Ok(state) = rt.upgrade_state() else { continue };
                let rt2 = rt.clone();
                let sock2 = sock.clone();
                let target_port = target_port.clone();
                let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
                let _ = tx.try_send(packet);
                sessions.insert(peer, UdpSession { tx, last_active: std::time::Instant::now() });
                tokio::spawn(async move {
                    // Wait until the app is ready (wakes idle apps on first UDP packet).
                    let _guard = match ensure_ready_with_slot(&rt2, &state).await {
                        Ok(g) => g,
                        Err(e) => {
                            tracing::debug!("udp proxy {} dropped packet: {e}", rt2.app_id);
                            return;
                        }
                    };
                    let port = target_port.load(Ordering::Relaxed);
                    let Ok(upstream) = UdpSocket::bind("127.0.0.1:0").await else { return };
                    if upstream.connect(("127.0.0.1", port)).await.is_err() {
                        return;
                    }
                    let upstream = Arc::new(upstream);
                    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
                    let up2 = upstream.clone();
                    let mut sink = tokio::spawn(async move {
                        while let Some(pkt) = out_rx.recv().await {
                            if up2.send(&pkt).await.is_err() {
                                break;
                            }
                        }
                    });
                    let up3 = upstream.clone();
                    let rt3 = rt2.clone();
                    let sock3 = sock2.clone();
                    let mut reader = tokio::spawn(async move {
                        let mut rbuf = vec![0u8; 65535];
                        loop {
                            match up3.recv(&mut rbuf).await {
                                Ok(m) => {
                                    rt3.metrics.add_tcp_bytes(0, m as u64);
                                    let _ = sock3.send_to(&rbuf[..m], peer).await;
                                }
                                Err(_) => break,
                            }
                        }
                    });
                    let mut idle = tokio::time::interval(Duration::from_secs(15));
                    idle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    let mut idle_ticks = 0u32;
                    loop {
                        tokio::select! {
                            _ = &mut reader => break,
                            _ = &mut sink => break,
                            pkt = rx.recv() => {
                                idle_ticks = 0;
                                match pkt {
                                    Some(p) => {
                                        rt2.metrics.add_tcp_bytes(p.len() as u64, 0);
                                        if out_tx.send(p).await.is_err() { break; }
                                    }
                                    None => break,
                                }
                            }
                            _ = idle.tick() => {
                                idle_ticks += 1;
                                if idle_ticks >= 4 { break; } // 60s idle
                            }
                        }
                    }
                    drop(out_tx);
                    sink.abort();
                    reader.abort();
                });
            }
        }
    }
}
