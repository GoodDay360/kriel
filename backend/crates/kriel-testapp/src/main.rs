//! Tiny test application used by Kriel's integration tests. It is a plain
//! process: it reads PORT from the environment and serves a handful of HTTP
//! endpoints using only std. `MODE=echo` makes it a raw TCP echo server.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn main() {
    let port: u16 = match std::env::var("PORT").ok().and_then(|v| v.parse().ok()) {
        Some(p) => p,
        None => {
            eprintln!("kriel-testapp: PORT is required");
            std::process::exit(2);
        }
    };
    let delay: u64 = std::env::var("START_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if delay > 0 {
        std::thread::sleep(Duration::from_millis(delay));
    }
    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    // Optional fixed-port test mode: simulate apps that ignore the injected PORT.
    let bind_port: u16 = std::env::var("BIND_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(port);
    let listener = match TcpListener::bind((host.as_str(), bind_port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("kriel-testapp: bind failed: {e}");
            std::process::exit(3);
        }
    };
    let echo = std::env::var("MODE").map(|m| m == "echo").unwrap_or(false);
    let args: Vec<String> = std::env::args().skip(1).collect();
    eprintln!("kriel-testapp: listening on {host}:{bind_port} (PORT={port}) echo={echo} args={args:?}");
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let args = args.clone();
                std::thread::spawn(move || {
                    if echo {
                        handle_echo(s);
                    } else {
                        handle_http(s, &args);
                    }
                });
            }
            Err(_) => continue,
        }
    }
}

fn handle_echo(mut s: TcpStream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    let mut buf = [0u8; 4096];
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if s.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, Vec<(String, String)>, Vec<u8>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim().to_string();
            if k == "content-length" {
                content_length = v.parse().unwrap_or(0);
            }
            headers.push((k, v));
        }
    }
    let mut body = vec![0u8; content_length.min(8 * 1024 * 1024)];
    if !body.is_empty() {
        reader.read_exact(&mut body).ok()?;
    }
    Some((method, path, headers, body))
}

fn respond(stream: &mut TcpStream, status: &str, body: &str, extra: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn handle_http(mut stream: TcpStream, args: &[String]) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let Some((method, path, headers, _body)) = read_request(&mut stream) else { return };
    let path_only = path.split('?').next().unwrap_or("/").to_string();
    match path_only.as_str() {
        "/health" => respond(&mut stream, "200 OK", r#"{"ok":true}"#, ""),
        "/crash" => {
            respond(&mut stream, "200 OK", r#"{"crashing":true}"#, "");
            std::thread::sleep(Duration::from_millis(50));
            std::process::exit(1);
        }
        "/headers" => {
            let mut items: Vec<String> = headers
                .iter()
                .map(|(k, v)| format!("\"{}\":\"{}\"", json_escape(k), json_escape(v)))
                .collect();
            items.push(format!("\"method\":\"{}\"", json_escape(&method)));
            items.push(format!("\"path\":\"{}\"", json_escape(&path_only)));
            respond(&mut stream, "200 OK", &format!("{{{}}}", items.join(",")), "");
        }
        "/args" => {
            let items: Vec<String> = args.iter().map(|a| format!("\"{}\"", json_escape(a))).collect();
            respond(&mut stream, "200 OK", &format!("[{}]", items.join(",")), "");
        }
        "/env" => {
            let body = format!(
                "{{\"PORT\":\"{}\",\"KRIEL_APP_DATA_DIR\":\"{}\",\"KRIEL_TEST_MARKER\":\"{}\",\"HOST\":\"{}\"}}",
                json_escape(&std::env::var("PORT").unwrap_or_default()),
                json_escape(&std::env::var("KRIEL_APP_DATA_DIR").unwrap_or_default()),
                json_escape(&std::env::var("KRIEL_TEST_MARKER").unwrap_or_default()),
                json_escape(&std::env::var("HOST").unwrap_or_default()),
            );
            respond(&mut stream, "200 OK", &body, "");
        }
        "/version" => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let v = std::fs::read_to_string(cwd.join("VERSION")).unwrap_or_else(|_| "unknown".into());
            respond(&mut stream, "200 OK", &format!("{{\"version\":\"{}\"}}", json_escape(v.trim())), "");
        }
        "/data-version" => {
            let dir = std::env::var("KRIEL_APP_DATA_DIR").unwrap_or_default();
            let v = std::fs::read_to_string(std::path::Path::new(&dir).join("VERSION")).unwrap_or_else(|_| "missing".into());
            respond(&mut stream, "200 OK", &format!("{{\"version\":\"{}\"}}", json_escape(v.trim())), "");
        }
        "/slow" => {
            std::thread::sleep(Duration::from_millis(300));
            respond(&mut stream, "200 OK", r#"{"slow":true}"#, "");
        }
        _ => respond(&mut stream, "200 OK", r#"{"app":"kriel-testapp"}"#, ""),
    }
}
