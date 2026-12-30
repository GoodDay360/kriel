use std::process::ExitCode;

use kriel::config::Config;
use kriel::state::AppState;
use kriel::systemd_import;

fn usage() -> &'static str {
    "Kriel - lightweight self-hosted PaaS for plain processes\n\n\
     USAGE:\n  kriel [--env-file <path>] [run]\n  kriel [--env-file <path>] import-systemd [--dir <unit-dir>] [--apply] [--json] [--name <name>]...\n  kriel [--env-file <path>] service <install|uninstall|run>   (Windows only)\n  kriel version | help\n\n\
     Backend settings come from environment variables or backend/.env (see backend/.env.template).\n\
     Real environment variables override the .env file. --env-file / KRIEL_ENV_FILE select the file."
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut env_file: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--env-file" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --env-file requires a path");
                    return ExitCode::from(2);
                }
                env_file = Some(args[i + 1].clone());
                i += 2;
            }
            a if a.starts_with("--env-file=") => {
                env_file = Some(a["--env-file=".len()..].to_string());
                i += 1;
            }
            a => {
                rest.push(a.to_string());
                i += 1;
            }
        }
    }
    let env_path = env_file.as_ref().map(std::path::PathBuf::from);

    match rest.first().map(|s| s.as_str()) {
        None | Some("run") => run_direct(env_path),
        Some("version") | Some("--version") | Some("-V") => {
            println!("kriel {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Some("service") => {
            let action = rest.get(1).map(|s| s.as_str()).unwrap_or("");
            match kriel::service::handle(action) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("import-systemd") => import_cli(env_path, &rest[1..]),
        Some(other) => {
            eprintln!("error: unknown command '{other}'\n\n{}", usage());
            ExitCode::from(2)
        }
    }
}

fn run_direct(env_path: Option<std::path::PathBuf>) -> ExitCode {
    let config = match Config::load(env_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            return ExitCode::from(2);
        }
    };
    kriel::server::init_tracing_stderr(&config.log_level);
    tracing::debug!("configuration: {}", config.sanitized_for_log());
    if let Err(e) = config.scan_cors_hint() {
        tracing::warn!("{e}");
    }
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: cannot start async runtime: {e}");
            return ExitCode::from(1);
        }
    };
    let restart_config = config.clone();
    let res = rt.block_on(async move {
        kriel::server::run_server(config, async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                let mut term = match signal(SignalKind::terminate()) {
                    Ok(t) => t,
                    Err(_) => {
                        let _ = tokio::signal::ctrl_c().await;
                        return;
                    }
                };
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = term.recv() => {},
                }
            }
            #[cfg(not(unix))]
            {
                let _ = tokio::signal::ctrl_c().await;
            }
        })
        .await
    });
    match res {
        Ok(kriel::server::RunOutcome::Stopped) => ExitCode::SUCCESS,
        Ok(kriel::server::RunOutcome::Restart) => kriel::update::exit_for_restart(&restart_config),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn import_cli(env_path: Option<std::path::PathBuf>, args: &[String]) -> ExitCode {
    let mut dir: Option<std::path::PathBuf> = None;
    let mut apply = false;
    let mut json = false;
    let mut names: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--apply" => {
                apply = true;
                i += 1;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            "--dir" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --dir requires a path");
                    return ExitCode::from(2);
                }
                dir = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--name" => {
                if i + 1 >= args.len() {
                    eprintln!("error: --name requires a unit name");
                    return ExitCode::from(2);
                }
                names.push(args[i + 1].clone());
                i += 2;
            }
            other => {
                eprintln!("error: unknown import-systemd option '{other}'");
                return ExitCode::from(2);
            }
        }
    }
    let config = match Config::load(env_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            return ExitCode::from(2);
        }
    };
    kriel::server::init_tracing_stderr(&config.log_level);
    let scan = systemd_import::scan_systemd(dir.as_deref());
    if !scan.available {
        eprintln!("systemd import is only available on Linux.");
        return ExitCode::from(1);
    }
    if names.is_empty() {
        names = scan.units.iter().map(|u| u.name.clone()).collect();
    }
    if !apply {
        if json {
            println!("{}", serde_json::to_string_pretty(&scan).unwrap_or_else(|_| "{}".into()));
            return ExitCode::SUCCESS;
        }
        println!("Scanned {} ({} complete app unit set(s))", scan.scan_dir, scan.units.len());
        for w in &scan.warnings {
            println!("warning: {w}");
        }
        for u in &scan.units {
            let selected = names.contains(&u.name);
            println!("\n{} {}", if selected { "*" } else { " " }, u.name);
            println!("    units:        {}", u.unit_files.join(", "));
            println!("    executable:   {}", u.executable_path);
            if !u.args_template.is_empty() {
                println!("    args:         {}", u.args_template);
            }
            println!("    public port:  {}", u.public_port.map(|p| p.to_string()).unwrap_or_else(|| "(none found)".into()));
            println!("    internal port: {}", u.internal_port.map(|p| p.to_string()).unwrap_or_else(|| "(auto)".into()));
            println!("    idle sleep:   {} ({}s)", u.idle_sleep, u.idle_timeout_secs);
            if let Some(wd) = &u.working_dir {
                println!("    working dir:  {wd}");
            }
            if !u.env.is_empty() {
                println!("    env vars:     {}", u.env.iter().map(|e| e.key.as_str()).collect::<Vec<_>>().join(", "));
            }
            for w in &u.warnings {
                println!("    warning: {w}");
            }
        }
        println!("\nDry run only. Re-run with --apply (and optional --name <unit> filters) to import into Kriel.");
        return ExitCode::SUCCESS;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: cannot start async runtime: {e}");
            return ExitCode::from(1);
        }
    };
    let result = rt.block_on(async move {
        let state = match AppState::new(config) {
            Ok(s) => s,
            Err(e) => return Err(e),
        };
        let resp = kriel::api::import_systemd_units(state.clone(), names, "cli", dir.as_deref()).await;
        state.manager.shutdown().await;
        Ok::<_, String>(resp)
    });
    match result {
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
        Ok(resp) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".into()));
            } else {
                for a in &resp.created {
                    println!("imported '{}' (id {}, public port {}, internal port {}, idle sleep: asleep until first request)", a.name, a.id, a.public_port, a.internal_port);
                }
                for e in &resp.errors {
                    eprintln!("failed '{}': {}", e.name, e.message);
                }
            }
            if resp.errors.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
    }
}
