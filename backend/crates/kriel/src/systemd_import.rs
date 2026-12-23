//! Import apps from the three-unit systemd pattern:
//!   <name>-proxy.socket  (public ListenStream)
//!   <name>-proxy.service (systemd-socket-proxyd ... 127.0.0.1:<internal>, --exit-idle-time=10min)
//!   <name>.service       (ExecStart=<binary> ..., Environment=PORT=..., WorkingDirectory=..., User=...)
//! Parsing is pure Rust and only reads files; nothing is executed or modified.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::models::{EnvItem, ProxyMode, SystemdProposed, SystemdScan};

#[derive(Default, Debug, Clone)]
pub struct UnitFile {
    pub sections: BTreeMap<String, Vec<(String, String)>>,
}

impl UnitFile {
    pub fn parse(text: &str) -> Self {
        let mut sections: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let mut current = String::new();
        let mut logical_lines: Vec<String> = Vec::new();
        let mut acc = String::new();
        for raw in text.lines() {
            let line = raw.trim_end();
            if let Some(stripped) = line.strip_suffix('\\') {
                acc.push_str(stripped);
                acc.push(' ');
                continue;
            }
            let mut full = std::mem::take(&mut acc);
            full.push_str(line);
            logical_lines.push(full);
        }
        if !acc.is_empty() {
            logical_lines.push(acc);
        }
        for line in logical_lines {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
                continue;
            }
            if t.starts_with('[') && t.ends_with(']') {
                current = t[1..t.len() - 1].trim().to_string();
                continue;
            }
            if let Some((k, v)) = t.split_once('=') {
                sections.entry(current.clone()).or_default().push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        UnitFile { sections }
    }

    pub fn values(&self, section: &str, key: &str) -> Vec<String> {
        self.sections
            .get(section)
            .map(|v| v.iter().filter(|(k, _)| k == key).map(|(_, val)| val.clone()).collect())
            .unwrap_or_default()
    }

    pub fn first(&self, section: &str, key: &str) -> Option<String> {
        self.values(section, key).into_iter().next()
    }
}

/// Split a systemd command/environment line respecting single and double quotes and backslash escapes.
pub fn split_systemd_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '\\' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                        has = true;
                    }
                } else if c == '"' || c == '\'' {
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

/// Parse a systemd duration such as `10min`, `600s`, `1h 30min`, `10m`, `500ms`. Returns seconds.
pub fn parse_systemd_duration(input: &str) -> Option<u32> {
    let mut total_ms: f64 = 0.0;
    let mut any = false;
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let mut num = String::new();
    let mut unit = String::new();
    let flush = |num: &mut String, unit: &mut String, total: &mut f64, any: &mut bool| -> bool {
        let Ok(n) = num.parse::<f64>() else { return false };
        let mult = match unit.as_str() {
            "us" | "usec" => 0.001,
            "ms" | "msec" => 1.0,
            "s" | "sec" | "second" | "seconds" | "" => 1000.0,
            "m" | "min" | "minute" | "minutes" => 60_000.0,
            "h" | "hr" | "hour" | "hours" => 3_600_000.0,
            "d" | "day" | "days" => 86_400_000.0,
            _ => return false,
        };
        *total += n * mult;
        *any = true;
        num.clear();
        unit.clear();
        true
    };
    for c in s.chars() {
        if c.is_ascii_digit() || c == '.' {
            if !unit.is_empty() {
                if !flush(&mut num, &mut unit, &mut total_ms, &mut any) {
                    return None;
                }
            }
            num.push(c);
        } else if c.is_whitespace() {
            if !num.is_empty() && !unit.is_empty() {
                if !flush(&mut num, &mut unit, &mut total_ms, &mut any) {
                    return None;
                }
            }
        } else {
            unit.push(c.to_ascii_lowercase());
        }
    }
    if !num.is_empty() || !unit.is_empty() {
        if !flush(&mut num, &mut unit, &mut total_ms, &mut any) {
            return None;
        }
    }
    if any {
        Some(((total_ms / 1000.0).round() as u32).max(0))
    } else {
        None
    }
}

fn parse_port_from_listen(value: &str) -> Option<u16> {
    let v = value.trim();
    // Forms: "4002", "0.0.0.0:4002", "[::]:4002", "127.0.0.1:4002"
    let port_part = if let Some(rest) = v.strip_prefix('[') {
        rest.split("]:").nth(1).unwrap_or("")
    } else if let Some((_, p)) = v.rsplit_once(':') {
        p
    } else {
        v
    };
    port_part.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

fn host_from_listen(value: &str) -> Option<String> {
    let v = value.trim();
    if let Some((h, _)) = v.rsplit_once(':') {
        let h = h.trim_matches(['[', ']']);
        if !h.is_empty() {
            return Some(h.to_string());
        }
    }
    None
}

fn parse_env_value(raw: &str) -> Vec<EnvItem> {
    let mut out = Vec::new();
    for word in split_systemd_words(raw) {
        if let Some((k, v)) = word.split_once('=') {
            let k = k.trim();
            if !k.is_empty() {
                out.push(EnvItem { key: k.to_string(), value: v.to_string(), is_secret: false });
            }
        }
    }
    out
}

fn strip_exec_prefixes(s: &str) -> &str {
    s.trim_start_matches(['-', '@', ':', '+', '!'])
}

pub fn base_app_record(proposed: &SystemdProposed) -> crate::models::AppCreate {
    crate::models::AppCreate {
        name: proposed.name.clone(),
        public_port: proposed.public_port,
        internal_port: proposed.internal_port,
        proxy_mode: Some(proposed.proxy_mode),
        idle_sleep: Some(proposed.idle_sleep),
        idle_timeout_secs: Some(proposed.idle_timeout_secs),
        health_type: None,
        health_path: None,
        health_interval_secs: None,
        health_timeout_secs: None,
        health_failure_threshold: None,
        restart_policy: None,
        start_timeout_secs: None,
        grace_secs: None,
        env_port_var: None,
        args_template: Some(proposed.args_template.clone()),
        command: None,
        working_dir: proposed.working_dir.clone(),
        data_dir: None,
        run_as_user: proposed.run_as_user.clone(),
        limits: None,
        website: None,
        env: proposed.env.clone(),
    }
}

/// Parse a directory containing systemd unit files and propose Kriel apps for complete triples.
pub fn scan_directory(dir: &Path) -> (Vec<SystemdProposed>, Vec<String>) {
    let mut unit_texts: BTreeMap<String, (PathBuf, UnitFile)> = BTreeMap::new();
    let mut warnings = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (Vec::new(), vec![format!("cannot read systemd unit directory {}", dir.display())]);
    };
    for ent in rd.flatten() {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        let is_unit = name.ends_with(".service") || name.ends_with(".socket");
        if !is_unit || !path.is_file() {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                unit_texts.insert(name, (path, UnitFile::parse(&text)));
            }
            Err(e) => warnings.push(format!("cannot read {}: {e}", path.display())),
        }
    }
    let mut units = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in unit_texts.keys() {
        let Some(base) = name.strip_suffix("-proxy.socket") else { continue };
        if base.is_empty() || !seen.insert(base.to_string()) {
            continue;
        }
        let socket_name = format!("{base}-proxy.socket");
        let proxy_name = format!("{base}-proxy.service");
        let app_name = format!("{base}.service");
        let mut missing = Vec::new();
        if !unit_texts.contains_key(&proxy_name) {
            missing.push(proxy_name.clone());
        }
        if !unit_texts.contains_key(&app_name) {
            missing.push(app_name.clone());
        }
        if !missing.is_empty() {
            warnings.push(format!("{socket_name}: incomplete unit set for '{base}', missing {}", missing.join(", ")));
            continue;
        }
        let socket = &unit_texts[&socket_name].1;
        let proxy = &unit_texts[&proxy_name].1;
        let service = &unit_texts[&app_name].1;
        let mut w = Vec::new();
        let unit_files = vec![socket_name.clone(), proxy_name.clone(), app_name.clone()];

        // Public port
        let mut public_port = None;
        for v in socket.values("Socket", "ListenStream") {
            if let Some(p) = parse_port_from_listen(&v) {
                if public_port.is_none() {
                    public_port = Some(p);
                } else if public_port != Some(p) {
                    w.push(format!("multiple ListenStream entries found; using port {}", public_port.unwrap()));
                }
                if let Some(h) = host_from_listen(&v) {
                    if h == "127.0.0.1" || h == "::1" || h == "localhost" {
                        w.push(format!("socket only listened on {h}; Kriel will bind all interfaces (0.0.0.0:{p}) unless changed"));
                    }
                }
            } else if !v.trim().is_empty() {
                w.push(format!("could not parse ListenStream='{v}' as a TCP port (Unix sockets are ignored)"));
            }
        }
        if public_port.is_none() {
            w.push("no TCP ListenStream port found in .socket unit".into());
        }

        // Proxy target + idle time
        let mut internal_port = None;
        let mut idle_timeout_secs = 600u32;
        let mut proxy_words: Vec<String> = Vec::new();
        for exec in proxy.values("Service", "ExecStart") {
            let exec = strip_exec_prefixes(&exec);
            let words = split_systemd_words(exec);
            if !words.is_empty() {
                proxy_words = words;
                break;
            }
        }
        let mut i = 0;
        while i < proxy_words.len() {
            let word = &proxy_words[i];
            if let Some(rest) = word.strip_prefix("--exit-idle-time=") {
                if rest == "infinity" {
                    idle_timeout_secs = 600;
                    w.push("--exit-idle-time=infinity: using idle timeout 600s".into());
                } else if let Some(secs) = parse_systemd_duration(rest) {
                    idle_timeout_secs = secs.max(1);
                } else {
                    w.push(format!("could not parse --exit-idle-time='{rest}'; using 600s"));
                }
            } else if word == "--exit-idle-time" && i + 1 < proxy_words.len() {
                i += 1;
                if let Some(secs) = parse_systemd_duration(&proxy_words[i]) {
                    idle_timeout_secs = secs.max(1);
                }
            } else if let Some((h, p)) = word.rsplit_once(':') {
                if (h == "127.0.0.1" || h == "localhost" || h == "[::1]") && internal_port.is_none() {
                    if let Ok(port) = p.trim().parse::<u16>() {
                        internal_port = Some(port);
                    }
                }
            }
            i += 1;
        }
        if internal_port.is_none() {
            w.push("could not find 127.0.0.1:<port> in the -proxy.service ExecStart; internal port will be auto-assigned".into());
        }

        // App service
        let mut args_template = String::new();
        let mut executable_path = String::new();
        if let Some(exec) = service.first("Service", "ExecStart") {
            let exec = strip_exec_prefixes(&exec);
            let words = split_systemd_words(exec);
            if let Some(prog) = words.first() {
                executable_path = prog.clone();
                if !prog.starts_with('/') {
                    w.push(format!("ExecStart binary '{prog}' is not an absolute path"));
                }
                let mut args: Vec<String> = words.iter().skip(1).map(|a| a.clone()).collect();
                if let Some(port) = internal_port {
                    let ps = port.to_string();
                    for a in args.iter_mut() {
                        if *a == ps {
                            *a = "{port}".into();
                        } else if let Some(prefix) = a.strip_suffix(&format!("={ps}")) {
                            *a = format!("{prefix}={{port}}");
                        } else if let Some(prefix) = a.strip_suffix(&format!("127.0.0.1:{ps}")) {
                            *a = format!("{prefix}127.0.0.1:{{port}}");
                        }
                    }
                }
                args_template = args
                    .iter()
                    .map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() })
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        } else {
            w.push("no ExecStart found in .service unit".into());
        }
        if !executable_path.starts_with('/') {
            // app service without an absolute ExecStart cannot be imported as a path source
            if executable_path.is_empty() {
                warnings.push(format!("{app_name}: missing ExecStart; skipping '{base}'"));
                continue;
            }
        }
        // Environment=
        let mut env_map: BTreeMap<String, String> = BTreeMap::new();
        for raw in service.values("Service", "Environment") {
            for item in parse_env_value(&raw) {
                if item.key == "PORT" || item.key == "KRIEL_APP_DATA_DIR" || item.key == "HOST" {
                    continue;
                }
                env_map.insert(item.key, item.value);
            }
        }
        if let Some(env_port) = parse_env_value(&service.values("Service", "Environment").join(" ")).iter().find(|e| e.key == "PORT") {
            if let Ok(p) = env_port.value.parse::<u16>() {
                if let Some(ip) = internal_port {
                    if ip != p {
                        w.push(format!("app Environment PORT={p} differs from proxy target 127.0.0.1:{ip}; Kriel injects PORT={ip}"));
                    }
                } else {
                    internal_port = Some(p);
                }
            }
        }
        let working_dir = service.first("Service", "WorkingDirectory").and_then(|v| {
            let v = v.trim_start_matches('-').trim().to_string();
            if v.is_empty() || v.starts_with('~') {
                None
            } else {
                Some(v)
            }
        });
        let run_as_user = service.first("Service", "User").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let env: Vec<EnvItem> = env_map.into_iter().map(|(k, v)| EnvItem { key: k, value: v, is_secret: false }).collect();

        let name = base.to_string();
        let proposed = SystemdProposed {
            name,
            unit_files,
            public_port,
            internal_port,
            executable_path,
            args_template,
            working_dir,
            run_as_user,
            idle_sleep: true,
            idle_timeout_secs,
            proxy_mode: ProxyMode::Tcp,
            env,
            warnings: w,
        };
        units.push(proposed);
    }
    units.sort_by(|a, b| a.name.cmp(&b.name));
    (units, warnings)
}

pub fn default_scan_dir() -> PathBuf {
    PathBuf::from("/etc/systemd/system")
}

pub fn scan_systemd(dir: Option<&Path>) -> SystemdScan {
    let scan_dir = dir.map(|p| p.to_path_buf()).unwrap_or_else(default_scan_dir);
    let available = cfg!(target_os = "linux");
    let note = if available {
        if cfg!(test) {
            "systemd import is available on Linux.".to_string()
        } else {
            "Reads unit files only; nothing is modified. Selected apps are created with the existing executable path as their source.".to_string()
        }
    } else {
        "systemd import is only available on Linux.".to_string()
    };
    if !available {
        return SystemdScan { available, note, scan_dir: scan_dir.display().to_string(), units: Vec::new(), warnings: Vec::new() };
    }
    if !scan_dir.is_dir() {
        return SystemdScan {
            available,
            note,
            scan_dir: scan_dir.display().to_string(),
            units: Vec::new(),
            warnings: vec![format!("systemd unit folder {} was not found", scan_dir.display())],
        };
    }
    let (units, warnings) = scan_directory(&scan_dir);
    SystemdScan { available, note, scan_dir: scan_dir.display().to_string(), units, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOCKET: &str = "[Unit]\nDescription=demo proxy socket\n[Socket]\nListenStream=0.0.0.0:4002\n";
    const PROXY: &str = "[Service]\nExecStart=/lib/systemd/systemd-socket-proxyd --exit-idle-time=10min 127.0.0.1:4003\n";
    const APP: &str = "[Unit]\nDescription=demo\n[Service]\nEnvironment=PORT=4003 FOO=\"hello world\"\nEnvironment=\"BAR=baz\"\nWorkingDirectory=/opt/demo\nUser=demo\nExecStart=/opt/demo/demo --port 4003 --name \"my app\"\n";

    #[test]
    fn parses_durations() {
        assert_eq!(parse_systemd_duration("10min"), Some(600));
        assert_eq!(parse_systemd_duration("10m"), Some(600));
        assert_eq!(parse_systemd_duration("600s"), Some(600));
        assert_eq!(parse_systemd_duration("1h 30min"), Some(5400));
        assert_eq!(parse_systemd_duration("1500ms"), Some(2));
        assert_eq!(parse_systemd_duration("nonsense"), None);
    }

    #[test]
    fn scans_the_three_unit_pattern() {
        let dir = std::env::temp_dir().join(format!("kriel-systemd-{}-{}", std::process::id(), crate::crypto::random_token(5)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("demo-proxy.socket"), SOCKET).unwrap();
        std::fs::write(dir.join("demo-proxy.service"), PROXY).unwrap();
        std::fs::write(dir.join("demo.service"), APP).unwrap();
        std::fs::write(dir.join("other.service"), "[Service]\nExecStart=/bin/true\n").unwrap();
        let (units, warnings) = scan_directory(&dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(units.len(), 1);
        let u = &units[0];
        assert_eq!(u.name, "demo");
        assert_eq!(u.public_port, Some(4002));
        assert_eq!(u.internal_port, Some(4003));
        assert_eq!(u.idle_timeout_secs, 600);
        assert!(u.idle_sleep);
        assert_eq!(u.executable_path, "/opt/demo/demo");
        assert_eq!(u.args_template, "--port {port} --name \"my app\"");
        assert_eq!(u.working_dir.as_deref(), Some("/opt/demo"));
        assert_eq!(u.run_as_user.as_deref(), Some("demo"));
        let env: BTreeMap<_, _> = u.env.iter().map(|e| (e.key.clone(), e.value.clone())).collect();
        assert_eq!(env.get("FOO").map(String::as_str), Some("hello world"));
        assert_eq!(env.get("BAR").map(String::as_str), Some("baz"));
        assert!(!env.contains_key("PORT"));
        let _ = crate::systemd_import::base_app_record(u);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_incomplete_sets() {
        let dir = std::env::temp_dir().join(format!("kriel-systemd-inc-{}-{}", std::process::id(), crate::crypto::random_token(5)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("broken-proxy.socket"), SOCKET).unwrap();
        let (units, warnings) = scan_directory(&dir);
        assert!(units.is_empty());
        assert!(warnings.iter().any(|w| w.contains("incomplete unit set")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
