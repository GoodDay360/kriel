use std::path::{Path, PathBuf};

use crate::models::{Features, Limits};

pub use super::sysinfo_common::{HostMetricsSource, ProcessSampler, ProcessSample, host_uptime_secs};

pub const PLATFORM: &str = "macos";
pub const RUN_AS_SUPPORTED: bool = true;
pub const LIMITS_SUPPORTED: bool = false;

pub fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join("Library").join("Application Support").join("Kriel")
}

pub fn features() -> Features {
    Features {
        platform: "macos".into(),
        arch: std::env::consts::ARCH.into(),
        run_as_user: true,
        run_as_user_note: None,
        resource_limits: false,
        limits_kind: "none".into(),
        resource_limits_note: Some("Resource limits are not supported on macOS (no cgroups or Job Objects); the option is hidden.".into()),
        systemd_import: false,
        cgroup_v2: false,
    }
}

pub fn configure_command(cmd: &mut std::process::Command, run_as: Option<&str>) -> Result<(), String> {
    super::unix::configure_command(cmd, run_as).map(|_| ())
}

pub fn signal_graceful(pid: u32, _handle: &PlatformHandle) {
    super::unix::signal_graceful(pid);
}
pub fn signal_force(pid: u32, _handle: &PlatformHandle) {
    super::unix::signal_force(pid);
}
/// Force-kill a process group without a stored platform handle (e.g. recovered from a pid file).
pub fn force_kill_pid(pid: u32) {
    super::unix::signal_force(pid);
}
pub fn cleanup_after_exit(_handle: &PlatformHandle) {}

pub fn validate_run_as_user(name: &str) -> Result<(), String> {
    super::unix::resolve_user(name).map(|_| ())
}

pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    super::unix::set_mode(path, mode)
}

pub fn make_executable(path: &Path) -> std::io::Result<()> {
    super::unix::make_executable(path)
}
pub fn is_executable(path: &Path) -> bool {
    super::unix::is_executable(path)
}

/// macOS has no resource limit or cgroup support in v1.
#[derive(Debug, Default)]
pub struct PlatformHandle;

pub fn after_spawn(_pid: u32, _app_id: &str, _generation: u64, limits: &Limits) -> (PlatformHandle, Option<String>) {
    let warning = if limits.memory_mb.is_some() || limits.cpu_quota_pct.is_some() {
        Some("resource limits are not supported on macOS; limits were ignored".to_string())
    } else {
        None
    };
    (PlatformHandle, warning)
}

pub fn prepare_run_as_data_dir(data_dir: &str, user: &str) -> Result<(), String> {
    super::unix::chown_tree_for_user(Path::new(data_dir), user)
}
