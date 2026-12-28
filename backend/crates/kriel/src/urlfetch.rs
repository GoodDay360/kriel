//! Server-side URL download for the "upload from URL" deploy source.
//!
//! Pure Rust end to end: HTTP/1.1 is spoken directly over `tokio` streams and HTTPS uses
//! `rustls` with the pure-Rust RustCrypto provider (`rustls-rustcrypto`) and `webpki-roots`
//! trust anchors. No OpenSSL, no C crypto libraries and no external `curl`/`wget` process.
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::http::StatusCode;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;

use crate::config::Config;
use crate::error::ApiError;

const MAX_REDIRECTS: usize = 5;
const MAX_URL_LEN: usize = 2048;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
const HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct FetchResult {
    pub bytes: u64,
    pub final_url: String,
    pub filename: Option<String>,
}

fn upstream(msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_GATEWAY, "fetch_failed", msg)
}

fn too_large(max_bytes: u64) -> ApiError {
    ApiError::payload_too_large(format!(
        "file at URL exceeds KRIEL_MAX_UPLOAD_SIZE ({})",
        Config::size_label(max_bytes)
    ))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Best-effort filename from a URL path (last non-empty segment, percent-decoded).
pub fn filename_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let seg = parsed.path_segments()?.filter(|s| !s.is_empty()).last()?;
    let decoded = percent_decode(seg);
    let decoded = decoded.trim();
    if decoded.is_empty() {
        None
    } else {
        Some(decoded.to_string())
    }
}

fn filename_from_disposition(value: &str) -> Option<String> {
    let mut plain: Option<String> = None;
    let mut extended: Option<String> = None;
    for part in value.split(';').skip(1) {
        let p = part.trim();
        let lower = p.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            let raw = p["filename*=".len()..].trim().trim_matches('"');
            let encoded = raw.rsplit("''").next().unwrap_or(raw);
            let decoded = percent_decode(encoded);
            if !decoded.trim().is_empty() {
                extended = Some(decoded);
            }
        } else if lower.starts_with("filename=") {
            let raw = p["filename=".len()..].trim().trim_matches('"');
            if !raw.is_empty() {
                plain = Some(percent_decode(raw));
            }
        }
    }
    extended.or(plain)
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, ApiError> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            if roots.is_empty() {
                return Err("no trusted TLS root certificates available".to_string());
            }
            let provider = Arc::new(rustls_rustcrypto::provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| format!("TLS configuration error: {e}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
        .map_err(|e| upstream(format!("cannot initialize TLS: {e}")))
}

fn parse_target(raw: &str) -> Result<Url, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(ApiError::validation("url is required"));
    }
    if raw.len() > MAX_URL_LEN {
        return Err(ApiError::validation(format!("url is too long (max {MAX_URL_LEN} characters)")));
    }
    let url = Url::parse(raw).map_err(|e| ApiError::validation(format!("invalid URL: {e}")))?;
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(ApiError::validation(format!("unsupported URL scheme '{other}': only http:// and https:// are allowed"))),
    }
    if url.host_str().is_none() {
        return Err(ApiError::validation("URL has no host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ApiError::validation("URLs with embedded credentials (user:pass@host) are not supported"));
    }
    Ok(url)
}

fn host_header(url: &Url) -> String {
    let host = url.host_str().unwrap_or("");
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    }
}

fn request_target(url: &Url) -> String {
    let mut s = url.path().to_string();
    if s.is_empty() {
        s.push('/');
    }
    if let Some(q) = url.query() {
        s.push('?');
        s.push_str(q);
    }
    s
}

async fn read_header_line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<String, ApiError> {
    let mut line = Vec::new();
    let n = tokio::time::timeout(HEADER_TIMEOUT, reader.read_until(b'\n', &mut line))
        .await
        .map_err(|_| upstream("timed out waiting for the server response headers"))?
        .map_err(|e| upstream(format!("read error while fetching URL: {e}")))?;
    if n == 0 {
        return Err(upstream("connection closed before the response headers were complete"));
    }
    Ok(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string())
}

async fn read_chunk_line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<String, ApiError> {
    let mut line = Vec::new();
    let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read_until(b'\n', &mut line))
        .await
        .map_err(|_| upstream("timed out while downloading the file"))?
        .map_err(|e| upstream(format!("read error while downloading: {e}")))?;
    if n == 0 {
        return Err(upstream("unexpected end of download"));
    }
    Ok(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string())
}

enum OnceOutcome {
    Redirect(String),
    Done { bytes: u64, filename: Option<String> },
}

async fn read_body_into_file<S: AsyncRead + Unpin>(
    reader: &mut BufReader<S>,
    dest: &Path,
    max_bytes: u64,
    headers: &[(String, String)],
) -> Result<u64, ApiError> {
    let mut file = tokio::fs::File::create(dest).await.map_err(|e| ApiError::internal(format!("cannot create temporary download file: {e}")))?;
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().split(',').any(|t| t.trim() == "chunked"));
    let content_length: Option<u64> = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.trim().parse::<u64>().ok());
    if !chunked {
        if let Some(len) = content_length {
            if len > max_bytes {
                return Err(too_large(max_bytes));
            }
        }
    }
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];

    let write_piece = |data: &[u8], total: &mut u64| -> Result<(), ApiError> {
        *total = total.saturating_add(data.len() as u64);
        if *total > max_bytes {
            return Err(too_large(max_bytes));
        }
        Ok(())
    };

    if chunked {
        loop {
            let line = read_chunk_line(reader).await?;
            let size_part = line.split(';').next().unwrap_or("").trim();
            if size_part.is_empty() {
                continue;
            }
            let size = usize::from_str_radix(size_part, 16).map_err(|_| upstream("invalid chunked encoding in response"))?;
            if size == 0 {
                // Drain optional trailers up to the terminating empty line.
                loop {
                    let l = read_chunk_line(reader).await?;
                    if l.is_empty() {
                        break;
                    }
                }
                break;
            }
            let mut remaining = size;
            while remaining > 0 {
                let want = remaining.min(buf.len());
                let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf[..want]))
                    .await
                    .map_err(|_| upstream("timed out while downloading the file"))?
                    .map_err(|e| upstream(format!("read error while downloading: {e}")))?;
                if n == 0 {
                    return Err(upstream("connection closed before the download completed"));
                }
                write_piece(&buf[..n], &mut total)?;
                file.write_all(&buf[..n]).await.map_err(|e| ApiError::internal(format!("cannot write downloaded file: {e}")))?;
                remaining -= n;
            }
            // Consume the CRLF that terminates the chunk.
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).await.map_err(|_| upstream("invalid chunk terminator in response"))?;
            if crlf[1] != b'\n' {
                return Err(upstream("invalid chunk terminator in response"));
            }
        }
    } else if let Some(mut remaining) = content_length {
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf[..want]))
                .await
                .map_err(|_| upstream("timed out while downloading the file"))?
                .map_err(|e| upstream(format!("read error while downloading: {e}")))?;
            if n == 0 {
                return Err(upstream("connection closed before the download completed"));
            }
            write_piece(&buf[..n], &mut total)?;
            file.write_all(&buf[..n]).await.map_err(|e| ApiError::internal(format!("cannot write downloaded file: {e}")))?;
            remaining -= n as u64;
        }
    } else {
        loop {
            let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf))
                .await
                .map_err(|_| upstream("timed out while downloading the file"))?
                .map_err(|e| upstream(format!("read error while downloading: {e}")))?;
            if n == 0 {
                break;
            }
            write_piece(&buf[..n], &mut total)?;
            file.write_all(&buf[..n]).await.map_err(|e| ApiError::internal(format!("cannot write downloaded file: {e}")))?;
        }
    }
    file.flush().await.map_err(|e| ApiError::internal(format!("cannot flush downloaded file: {e}")))?;
    Ok(total)
}

async fn request_once<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    url: &Url,
    dest: &Path,
    max_bytes: u64,
) -> Result<OnceOutcome, ApiError> {
    let mut reader = BufReader::new(stream);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: kriel/{}\r\nAccept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        request_target(url),
        host_header(url),
        env!("CARGO_PKG_VERSION")
    );
    tokio::time::timeout(HEADER_TIMEOUT, reader.get_mut().write_all(req.as_bytes()))
        .await
        .map_err(|_| upstream("timed out sending the request"))?
        .map_err(|e| upstream(format!("cannot send request: {e}")))?;
    tokio::time::timeout(HEADER_TIMEOUT, reader.get_mut().flush())
        .await
        .map_err(|_| upstream("timed out sending the request"))?
        .map_err(|e| upstream(format!("cannot send request: {e}")))?;

    // Status line + headers.
    let mut header_total = 0usize;
    let status_line = loop {
        let line = read_header_line(&mut reader).await?;
        if !line.is_empty() {
            break line;
        }
    };
    header_total += status_line.len();
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(upstream(format!("server returned an invalid HTTP response: {status_line}")));
    }
    let status: u16 = parts.next().and_then(|c| c.parse().ok()).ok_or_else(|| upstream("server returned an invalid HTTP status line"))?;
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let line = read_header_line(&mut reader).await?;
        header_total += line.len();
        if header_total > MAX_HEADER_BYTES {
            return Err(upstream("response headers are too large"));
        }
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let header = |name: &str| -> Option<&str> { headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()) };

    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let Some(loc) = header("location") else {
            return Err(upstream(format!("HTTP {status} redirect without a Location header")));
        };
        let next = url.join(loc).map_err(|e| upstream(format!("invalid redirect URL '{loc}': {e}")))?;
        return Ok(OnceOutcome::Redirect(next.to_string()));
    }
    if !(200..300).contains(&status) {
        return Err(upstream(format!("remote server returned HTTP {status} for {}", url.host_str().unwrap_or("URL"))));
    }
    let filename = header("content-disposition").and_then(filename_from_disposition);
    let bytes = read_body_into_file(&mut reader, dest, max_bytes, &headers).await?;
    Ok(OnceOutcome::Done { bytes, filename })
}

async fn tls_server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>, ApiError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(rustls::pki_types::ServerName::IpAddress(rustls::pki_types::IpAddr::from(ip)));
    }
    let host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    rustls::pki_types::ServerName::try_from(host).map_err(|_| ApiError::validation("URL host is not a valid DNS name or IP address"))
}

fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_broadcast() || v.is_unspecified() || v.is_multicast() || v.octets()[0] == 0),
        IpAddr::V6(v) => {
            let seg = v.segments();
            if v.is_loopback() || v.is_unspecified() || v.is_multicast() {
                return false;
            }
            if (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80 || (seg[0] & 0xffc0) == 0xfec0 {
                return false;
            }
            if seg[0..5] == [0, 0, 0, 0, 0] && seg[5] == 0xffff {
                let v4 = std::net::Ipv4Addr::new((seg[6] >> 8) as u8, seg[6] as u8, (seg[7] >> 8) as u8, seg[7] as u8);
                return ip_is_public(IpAddr::V4(v4));
            }
            true
        }
    }
}

fn check_strict_target(url: &Url, strict: bool) -> Result<(), ApiError> {
    if strict && url.scheme() != "https" {
        return Err(ApiError::validation("game service downloads require https:// URLs"));
    }
    Ok(())
}

/// Download `url` (http or https, following up to 5 redirects) into `dest`.
/// Fails with 413 when the body exceeds `max_bytes`; no external tools are used.
pub async fn fetch_url_to_file(url: &str, dest: &Path, max_bytes: u64) -> Result<FetchResult, ApiError> {
    fetch_url_to_file_impl(url, dest, max_bytes, false).await
}

/// Same as `fetch_url_to_file` but only allows https URLs and public IP addresses on every
/// redirect (used for game-service metadata, Java runtimes, Fabric and Modrinth downloads).
pub async fn fetch_url_to_file_public_https(url: &str, dest: &Path, max_bytes: u64) -> Result<FetchResult, ApiError> {
    fetch_url_to_file_impl(url, dest, max_bytes, true).await
}

async fn fetch_url_to_file_impl(url: &str, dest: &Path, max_bytes: u64, strict: bool) -> Result<FetchResult, ApiError> {
    let mut current = parse_target(url)?;
    check_strict_target(&current, strict)?;
    let mut redirects = 0usize;
    loop {
        let host = current.host_str().unwrap_or("").to_string();
        let port = current.port_or_known_default().ok_or_else(|| ApiError::validation("URL has no usable port"))?;
        let addrs = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host.trim_matches(['[', ']']), port)))
            .await
            .map_err(|_| upstream(format!("timed out resolving host '{host}'")))?
            .map_err(|e| upstream(format!("cannot resolve host '{host}': {e}")))?;
        let mut last_err: Option<std::io::Error> = None;
        let mut tcp: Option<TcpStream> = None;
        let mut blocked = false;
        for addr in addrs {
            if strict && !ip_is_public(addr.ip()) {
                blocked = true;
                continue;
            }
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
                Ok(Ok(s)) => {
                    tcp = Some(s);
                    break;
                }
                Ok(Err(e)) => last_err = Some(e),
                Err(_) => last_err = Some(std::io::Error::new(std::io::ErrorKind::TimedOut, "connection timed out")),
            }
        }
        let Some(tcp) = tcp else {
            let detail = last_err.map(|e| e.to_string()).unwrap_or_else(|| if blocked { "only non-public addresses were returned (blocked)".into() } else { "no addresses returned".into() });
            return Err(upstream(format!("cannot connect to {host}:{port}: {detail}")));
        };
        let _ = tcp.set_nodelay(true);

        let outcome = if current.scheme() == "https" {
            let config = tls_config()?;
            let connector = TlsConnector::from(config);
            let server_name = tls_server_name(&host).await?;
            let tls = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| upstream(format!("TLS handshake with {host} timed out")))?
                .map_err(|e| upstream(format!("TLS handshake with {host} failed: {e}")))?;
            request_once(tls, &current, dest, max_bytes).await?
        } else {
            request_once(tcp, &current, dest, max_bytes).await?
        };

        match outcome {
            OnceOutcome::Redirect(next) => {
                redirects += 1;
                if redirects > MAX_REDIRECTS {
                    return Err(upstream(format!("too many redirects (more than {MAX_REDIRECTS})")));
                }
                current = parse_target(&next)?;
                check_strict_target(&current, strict)?;
            }
            OnceOutcome::Done { bytes, filename } => {
                return Ok(FetchResult { bytes, final_url: current.to_string(), filename });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filenames_from_urls_and_headers() {
        assert_eq!(filename_from_url("https://example.com/releases/my%20app-v1.bin?x=1").as_deref(), Some("my app-v1.bin"));
        assert_eq!(filename_from_url("https://example.com/").as_deref(), None);
        assert_eq!(
            filename_from_disposition("attachment; filename=\"fallback.bin\"; filename*=UTF-8''na%C3%AFve%20app.bin").as_deref(),
            Some("naïve app.bin")
        );
        assert_eq!(filename_from_disposition("attachment; filename=app.bin").as_deref(), Some("app.bin"));
    }

    #[test]
    fn validates_urls() {
        assert!(parse_target("https://example.com/app").is_ok());
        assert!(parse_target("http://127.0.0.1:8080/app").is_ok());
        assert!(parse_target("ftp://example.com/app").is_err());
        assert!(parse_target("file:///etc/passwd").is_err());
        assert!(parse_target("https://user:pass@example.com/app").is_err());
        assert!(parse_target("not a url").is_err());
        assert_eq!(host_header(&Url::parse("https://example.com:8443/x").unwrap()), "example.com:8443");
        assert_eq!(request_target(&Url::parse("https://example.com/a/b?x=1").unwrap()), "/a/b?x=1");
    }
}

// ---------------- JSON API helpers (used by the Minecraft installer, Modrinth and BellSoft) ----------------

async fn read_body_into_vec<S: AsyncRead + Unpin>(
    reader: &mut BufReader<S>,
    max_bytes: u64,
    headers: &[(String, String)],
) -> Result<Vec<u8>, ApiError> {
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().split(',').any(|t| t.trim() == "chunked"));
    let content_length: Option<u64> = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.trim().parse::<u64>().ok());
    if !chunked {
        if let Some(len) = content_length {
            if len > max_bytes {
                return Err(too_large(max_bytes));
            }
        }
    }
    let mut out: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 32 * 1024];
    let push = |data: &[u8], out: &mut Vec<u8>| -> Result<(), ApiError> {
        if out.len() as u64 + data.len() as u64 > max_bytes {
            return Err(too_large(max_bytes));
        }
        out.extend_from_slice(data);
        Ok(())
    };
    if chunked {
        loop {
            let line = read_chunk_line(reader).await?;
            let size_part = line.split(';').next().unwrap_or("").trim();
            if size_part.is_empty() {
                continue;
            }
            let size = usize::from_str_radix(size_part, 16).map_err(|_| upstream("invalid chunked encoding in response"))?;
            if size == 0 {
                loop {
                    let l = read_chunk_line(reader).await?;
                    if l.is_empty() {
                        break;
                    }
                }
                break;
            }
            let mut remaining = size;
            while remaining > 0 {
                let want = remaining.min(buf.len());
                let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf[..want]))
                    .await
                    .map_err(|_| upstream("timed out reading the response"))?
                    .map_err(|e| upstream(format!("read error while fetching URL: {e}")))?;
                if n == 0 {
                    return Err(upstream("connection closed before the response completed"));
                }
                push(&buf[..n], &mut out)?;
                remaining -= n;
            }
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).await.map_err(|_| upstream("invalid chunk terminator in response"))?;
        }
    } else if let Some(mut remaining) = content_length {
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf[..want]))
                .await
                .map_err(|_| upstream("timed out reading the response"))?
                .map_err(|e| upstream(format!("read error while fetching URL: {e}")))?;
            if n == 0 {
                return Err(upstream("connection closed before the response completed"));
            }
            push(&buf[..n], &mut out)?;
            remaining -= n as u64;
        }
    } else {
        loop {
            let n = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.read(&mut buf))
                .await
                .map_err(|_| upstream("timed out reading the response"))?
                .map_err(|e| upstream(format!("read error while fetching URL: {e}")))?;
            if n == 0 {
                break;
            }
            push(&buf[..n], &mut out)?;
        }
    }
    Ok(out)
}

async fn request_once_bytes<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    url: &Url,
    max_bytes: u64,
    accept: &str,
) -> Result<(Vec<u8>, u16), ApiError> {
    let mut reader = BufReader::new(stream);
    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: kriel/{} (self-hosted; Minecraft mod manager)\r\nAccept: {}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
        request_target(url),
        host_header(url),
        env!("CARGO_PKG_VERSION"),
        accept
    );
    tokio::time::timeout(HEADER_TIMEOUT, reader.get_mut().write_all(req.as_bytes()))
        .await
        .map_err(|_| upstream("timed out sending the request"))?
        .map_err(|e| upstream(format!("cannot send request: {e}")))?;
    tokio::time::timeout(HEADER_TIMEOUT, reader.get_mut().flush())
        .await
        .map_err(|_| upstream("timed out sending the request"))?
        .map_err(|e| upstream(format!("cannot send request: {e}")))?;
    let status_line = loop {
        let line = read_header_line(&mut reader).await?;
        if !line.is_empty() {
            break line;
        }
    };
    let mut parts = status_line.split_whitespace();
    if !parts.next().unwrap_or("").starts_with("HTTP/") {
        return Err(upstream(format!("server returned an invalid HTTP response: {status_line}")));
    }
    let status: u16 = parts.next().and_then(|c| c.parse().ok()).ok_or_else(|| upstream("server returned an invalid HTTP status line"))?;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut header_total = status_line.len();
    loop {
        let line = read_header_line(&mut reader).await?;
        header_total += line.len();
        if header_total > MAX_HEADER_BYTES {
            return Err(upstream("response headers are too large"));
        }
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    if matches!(status, 301 | 302 | 303 | 307 | 308) {
        let loc = headers.iter().find(|(k, _)| k == "location").map(|(_, v)| v.as_str()).ok_or_else(|| upstream(format!("HTTP {status} redirect without a Location header")))?;
        return Ok((loc.as_bytes().to_vec(), status));
    }
    if !(200..300).contains(&status) {
        let body = read_body_into_vec(&mut reader, 4096, &headers).await.unwrap_or_default();
        let preview = String::from_utf8_lossy(&body);
        return Err(upstream(format!("remote server returned HTTP {status} for {}: {}", url.host_str().unwrap_or("URL"), preview.trim().chars().take(240).collect::<String>())));
    }
    let body = read_body_into_vec(&mut reader, max_bytes, &headers).await?;
    Ok((body, status))
}

/// GET a URL and return its raw body plus the final URL (following redirects). Used for JSON APIs.
pub async fn fetch_url_bytes(url: &str, max_bytes: u64, accept: &str) -> Result<(Vec<u8>, String), ApiError> {
    fetch_url_bytes_impl(url, max_bytes, accept, false).await
}

pub async fn fetch_url_bytes_public_https(url: &str, max_bytes: u64, accept: &str) -> Result<(Vec<u8>, String), ApiError> {
    fetch_url_bytes_impl(url, max_bytes, accept, true).await
}

async fn fetch_url_bytes_impl(url: &str, max_bytes: u64, accept: &str, strict: bool) -> Result<(Vec<u8>, String), ApiError> {
    let mut current = parse_target(url)?;
    check_strict_target(&current, strict)?;
    let mut redirects = 0usize;
    loop {
        let host = current.host_str().unwrap_or("").to_string();
        let port = current.port_or_known_default().ok_or_else(|| ApiError::validation("URL has no usable port"))?;
        let addrs = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host.trim_matches(['[', ']']), port)))
            .await
            .map_err(|_| upstream(format!("timed out resolving host '{host}'")))?
            .map_err(|e| upstream(format!("cannot resolve host '{host}': {e}")))?;
        let mut last_err: Option<std::io::Error> = None;
        let mut tcp: Option<TcpStream> = None;
        let mut blocked = false;
        for addr in addrs {
            if strict && !ip_is_public(addr.ip()) {
                blocked = true;
                continue;
            }
            match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
                Ok(Ok(s)) => {
                    tcp = Some(s);
                    break;
                }
                Ok(Err(e)) => last_err = Some(e),
                Err(_) => last_err = Some(std::io::Error::new(std::io::ErrorKind::TimedOut, "connection timed out")),
            }
        }
        let Some(tcp) = tcp else {
            let detail = last_err.map(|e| e.to_string()).unwrap_or_else(|| if blocked { "only non-public addresses were returned (blocked)".into() } else { "no addresses returned".into() });
            return Err(upstream(format!("cannot connect to {host}:{port}: {detail}")));
        };
        let _ = tcp.set_nodelay(true);
        let (body, status) = if current.scheme() == "https" {
            let config = tls_config()?;
            let connector = TlsConnector::from(config);
            let server_name = tls_server_name(&host).await?;
            let tls = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| upstream(format!("TLS handshake with {host} timed out")))?
                .map_err(|e| upstream(format!("TLS handshake with {host} failed: {e}")))?;
            request_once_bytes(tls, &current, max_bytes, accept).await?
        } else {
            request_once_bytes(tcp, &current, max_bytes, accept).await?
        };
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = String::from_utf8_lossy(&body).to_string();
            redirects += 1;
            if redirects > MAX_REDIRECTS {
                return Err(upstream(format!("too many redirects (more than {MAX_REDIRECTS})")));
            }
            let next = current.join(loc.trim()).map_err(|e| upstream(format!("invalid redirect URL '{}': {e}", loc.trim())))?;
            current = parse_target(next.as_str())?;
            check_strict_target(&current, strict)?;
            continue;
        }
        return Ok((body, current.to_string()));
    }
}

/// GET a URL and parse the response body as JSON.
pub async fn fetch_json(url: &str, max_bytes: u64) -> Result<serde_json::Value, ApiError> {
    let (body, _) = fetch_url_bytes(url, max_bytes, "application/json").await?;
    serde_json::from_slice(&body).map_err(|e| upstream(format!("remote server returned invalid JSON: {e}")))
}

pub async fn fetch_json_public_https(url: &str, max_bytes: u64) -> Result<serde_json::Value, ApiError> {
    let (body, _) = fetch_url_bytes_public_https(url, max_bytes, "application/json").await?;
    serde_json::from_slice(&body).map_err(|e| upstream(format!("remote server returned invalid JSON: {e}")))
}
