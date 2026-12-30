//! OS service integration. Kriel itself may run under one OS service:
//! Linux: kriel.service (systemd), macOS: com.kriel.kriel.plist (launchd), Windows: built-in
//! `kriel service install|uninstall|run` implemented with the `windows-service` crate.

#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::time::Duration;

    use windows_service::service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_service::{define_windows_service, service_dispatcher};

    const SERVICE_NAME: &str = "Kriel";
    const SERVICE_DISPLAY_NAME: &str = "Kriel PaaS";

    define_windows_service!(ffi_service_main, kriel_service_main);

    fn status(state: ServiceState) -> ServiceStatus {
        ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running { ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN } else { ServiceControlAccept::empty() },
            exit_code: ServiceExitCode::NO_ERROR,
            checkpoint: 0,
            wait_hint: Duration::from_secs(30),
            process_id: None,
        }
    }

    pub fn handle(action: &str) -> Result<(), String> {
        match action {
            "install" => {
                let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CREATE_SERVICE).map_err(|e| format!("open Service Control Manager: {e}"))?;
                let exe = std::env::current_exe().map_err(|e| format!("cannot locate kriel.exe: {e}"))?;
                let info = ServiceInfo {
                    name: OsString::from(SERVICE_NAME),
                    display_name: OsString::from(SERVICE_DISPLAY_NAME),
                    service_type: ServiceType::OWN_PROCESS,
                    start_type: ServiceStartType::AutoStart,
                    error_control: ServiceErrorControl::Normal,
                    executable_path: exe,
                    launch_arguments: vec![OsString::from("service"), OsString::from("run")],
                    dependencies: Vec::new(),
                    account_name: None,
                    account_password: None,
                };
                let service = manager.create_service(&info, ServiceAccess::QUERY_STATUS | ServiceAccess::START).map_err(|e| format!("create service '{SERVICE_NAME}': {e}"))?;
                let _ = service.start(&[] as &[&str]);
                println!("Installed Windows service '{SERVICE_NAME}' (auto start) and requested start. Kriel reads its .env next to kriel.exe and stores data in %ProgramData%\\Kriel.");
                Ok(())
            }
            "uninstall" => {
                let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).map_err(|e| format!("open Service Control Manager: {e}"))?;
                let service = manager
                    .open_service(SERVICE_NAME, ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS)
                    .map_err(|e| format!("open service '{SERVICE_NAME}' (is it installed? run as Administrator): {e}"))?;
                let _ = service.stop();
                service.delete().map_err(|e| format!("delete service '{SERVICE_NAME}': {e}"))?;
                println!("Uninstalled Windows service '{SERVICE_NAME}'.");
                Ok(())
            }
            "run" => {
                service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|e| format!("start service dispatcher: {e}"))?;
                Ok(())
            }
            other => Err(format!("unknown service action '{other}': use install, uninstall or run")),
        }
    }

    fn kriel_service_main(_arguments: Vec<OsString>) {
        if let Err(e) = run_service() {
            eprintln!("kriel service error: {e}");
        }
    }

    fn run_service() -> Result<(), String> {
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let event_handler = move |control_event| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    let _ = stop_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };
        let status_handle = service_control_handler::register(SERVICE_NAME, event_handler).map_err(|e| format!("register service control handler: {e}"))?;
        status_handle.set_service_status(status(ServiceState::StartPending)).map_err(|e| e.to_string())?;
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| format!("tokio runtime: {e}"))?;
        let result = runtime.block_on(async move {
            let config = crate::config::Config::load(None).map_err(|e| e.to_string())?;
            crate::server::init_tracing_file(&config)?;
            status_handle.set_service_status(status(ServiceState::Running)).map_err(|e| e.to_string())?;
            tracing::info!("Kriel Windows service started");
            let res = crate::server::run_server(config, async move {
                let _ = stop_rx.recv().await;
                tracing::info!("Windows service stop requested");
            })
            .await
            .map(|_| ());
            res
        });
        let _ = status_handle.set_service_status(status(ServiceState::Stopped));
        result
    }
}

/// Handle `kriel service <action>`. On non-Windows builds only explains which OS service file to use.
pub fn handle(action: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        imp::handle(action)
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err("The built-in `kriel service` commands are only available on Windows. On Linux use kriel.service with systemd; on macOS use com.kriel.kriel.plist with launchd (see README). Kriel itself runs directly with `kriel` on every OS.".into())
    }
}
