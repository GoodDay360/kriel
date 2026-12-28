use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::models::{DiskUsage, Features, HostPoint, Limits, now_ms};

use super::unix;

pub const PLATFORM: &str = "linux";
pub const RUN_AS_SUPPORTED: bool = true;
pub const LIMITS_SUPPORTED: bool = true;

pub fn default_data_dir() -> PathBuf {
    // /var/lib/kriel when running as root (or when that directory already exists and is writable),
    // otherwise a folder next to the binary so unprivileged installs work out of the box.
    let var = Path::new("/var/lib/kriel");
    let is_root = unsafe { libc::geteuid() } == 0;
    if is_root || var.is_dir() {
        return var.to_path_buf();
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join("kriel-data")))
        .unwrap_or_else(|| PathBuf::from("kriel-data"))
}

pub fn cgroup_v2_available() -> bool {
    Path::new("/sys/fs/cgroup/cgroup.controllers").exists()
}

pub fn features() -> Features {
    let cg = cgroup_v2_available();
    Features {
        platform: "linux".into(),
        arch: std::env::consts::ARCH.into(),
        run_as_user: true,
        run_as_user_note: None,
        resource_limits: true,
        limits_kind: "cgroup_v2".into(),
        resource_limits_note: if cg {
            Some("cgroup v2 limits are written under /sys/fs/cgroup/kriel; without root or a writable cgroup delegation, limits degrade gracefully and the app still runs.".into())
        } else {
            Some("cgroup v2 was not detected at /sys/fs/cgroup; resource limits will be skipped and the app still runs.".into())
        },
        systemd_import: true,
        cgroup_v2: cg,
    }
}

pub fn configure_command(cmd: &mut std::process::Command, run_as: Option<&str>) -> Result<(), String> {
    unix::configure_command(cmd, run_as)?;
    // Kill the app if Kriel dies unexpectedly (Linux-specific parent-death signal).
    // SAFETY: prctl is async-signal-safe.
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
            Ok(())
        });
    }
    Ok(())
}

pub fn signal_graceful(pid: u32, _handle: &PlatformHandle) {
    unix::signal_graceful(pid);
}
pub fn signal_force(pid: u32, _handle: &PlatformHandle) {
    unix::signal_force(pid);
}
/// Force-kill a process group without a stored platform handle (e.g. recovered from a pid file).
pub fn force_kill_pid(pid: u32) {
    unix::signal_force(pid);
}
pub fn cleanup_after_exit(_handle: &PlatformHandle) {}

pub fn validate_run_as_user(name: &str) -> Result<(), String> {
    super::unix::resolve_user(name).map(|_| ())
}

pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    unix::set_mode(path, mode)
}

pub fn make_executable(path: &Path) -> std::io::Result<()> {
    unix::make_executable(path)
}
pub fn is_executable(path: &Path) -> bool {
    unix::is_executable(path)
}

pub fn host_uptime_secs() -> u64 {
    unix::host_uptime_secs()
}

/// Linux cgroup v2 handle. Dropping removes the app's cgroup directory if it is empty.
#[derive(Debug)]
pub struct PlatformHandle {
    pub cgroup_dir: Option<PathBuf>,
}

impl Drop for PlatformHandle {
    fn drop(&mut self) {
        if let Some(dir) = &self.cgroup_dir {
            let _ = std::fs::remove_dir(dir);
            if let Some(parent) = dir.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
}

fn sanitize_cg(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

/// Apply cgroup v2 limits after the process was spawned and join it to the cgroup.
/// Limit failures are logged and reported in the returned warning; the app still runs.
pub fn after_spawn(pid: u32, app_id: &str, generation: u64, limits: &Limits) -> (PlatformHandle, Option<String>) {
    let wants = limits.memory_mb.is_some() || limits.cpu_quota_pct.is_some();
    if !wants {
        return (PlatformHandle { cgroup_dir: None }, None);
    }
    if !cgroup_v2_available() {
        return (PlatformHandle { cgroup_dir: None }, Some("cgroup v2 not available; resource limits were not applied".into()));
    }
    let dir = Path::new("/sys/fs/cgroup/kriel").join(sanitize_cg(app_id)).join(sanitize_cg(&format!("gen{generation}")));
    let apply = || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        if let Some(mb) = limits.memory_mb {
            std::fs::write(dir.join("memory.max"), format!("{}", mb.saturating_mul(1024 * 1024)))?;
            let _ = std::fs::write(dir.join("memory.swap.max"), "0");
        }
        if let Some(pct) = limits.cpu_quota_pct {
            let quota = (pct.max(1) as u64) * 1000; // period 100000us: 100% == 1 core
            std::fs::write(dir.join("cpu.max"), format!("{quota} 100000"))?;
        }
        std::fs::write(dir.join("cgroup.procs"), format!("{pid}"))?;
        Ok(())
    };
    match apply() {
        Ok(()) => (PlatformHandle { cgroup_dir: Some(dir) }, None),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            let msg = format!("could not apply cgroup v2 limits ({e}); app started without them");
            tracing::warn!("{msg}");
            (PlatformHandle { cgroup_dir: None }, Some(msg))
        }
    }
}

#[derive(Default)]
struct HostSampler {
    prev: Option<(u64, u64, i64)>,
}

#[derive(Default)]
pub struct HostMetricsSource {
    inner: Mutex<HostSampler>,
    /// Disk usage for the filesystem containing KRIEL_DATA_DIR, refreshed by a dedicated
    /// background thread. Keeping statvfs() off Tokio worker threads means a hung/unplugged
    /// external or network mount can never freeze API/SSE requests; the last known values
    /// (or the startup values) are reported until the mount responds again.
    disk: Arc<Mutex<(u64, u64)>>,
    /// All real mounted filesystems, sampled on the same background thread.
    disks: Arc<Mutex<Vec<DiskUsage>>>,
}

fn read_cpu_times() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let vals: Vec<u64> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().take(8).sum();
    Some((total, idle))
}

fn read_meminfo() -> (u64, u64) {
    let Ok(s) = std::fs::read_to_string("/proc/meminfo") else { return (0, 0) };
    let mut total = 0u64;
    let mut avail = 0u64;
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) * 1024;
        }
    }
    (total.saturating_sub(avail), total)
}

fn read_load1() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
        .unwrap_or(0.0)
}

fn read_temperature() -> Option<f64> {
    let read_milli = |p: &Path| -> Option<f64> {
        let s = std::fs::read_to_string(p).ok()?;
        let v: f64 = s.trim().parse().ok()?;
        Some(if v > 1000.0 { v / 1000.0 } else { v })
    };
    if let Ok(entries) = std::fs::read_dir("/sys/class/thermal") {
        for e in entries.flatten() {
            let name = e.file_name();
            if name.to_string_lossy().starts_with("thermal_zone") {
                if let Some(v) = read_milli(&e.path().join("temp")) {
                    if (0.0..=150.0).contains(&v) {
                        return Some(v);
                    }
                }
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") {
        for e in entries.flatten() {
            for f in ["temp1_input", "temp2_input"] {
                if let Some(v) = read_milli(&e.path().join(f)) {
                    if (0.0..=150.0).contains(&v) {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

impl HostMetricsSource {
    pub fn new(data_dir: &Path) -> Self {
        let initial = unix::disk_usage(data_dir);
        let disk = Arc::new(Mutex::new(initial));
        let disks_initial = super::list_disks(Some(data_dir));
        let disks = Arc::new(Mutex::new(disks_initial));
        let disk_thread = disk.clone();
        let disks_thread = disks.clone();
        let dir = data_dir.to_path_buf();
        let _ = std::thread::Builder::new().name("kriel-disk-stats".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            let usage = unix::disk_usage(&dir);
            if let Ok(mut slot) = disk_thread.lock() {
                *slot = usage;
            }
            let all = super::list_disks(Some(&dir));
            if let Ok(mut slot) = disks_thread.lock() {
                *slot = all;
            }
        });
        HostMetricsSource { inner: Mutex::new(HostSampler::default()), disk, disks }
    }

    pub fn disks(&self) -> Vec<DiskUsage> {
        self.disks.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn sample(&self, _data_dir: &Path) -> HostPoint {
        let now = now_ms();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cpu = match (read_cpu_times(), inner.prev) {
            (Some((total, idle)), Some((pt, pi, pat))) => {
                let dt = total.saturating_sub(pt);
                let di = idle.saturating_sub(pi);
                let _ = pat;
                if dt > 0 { ((dt.saturating_sub(di)) as f64 / dt as f64 * 100.0).clamp(0.0, 100.0) } else { 0.0 }
            }
            _ => 0.0,
        };
        if let Some((total, idle)) = read_cpu_times() {
            inner.prev = Some((total, idle, now));
        }
        let (mem_used, mem_total) = read_meminfo();
        let (disk_used, disk_total) = *self.disk.lock().unwrap_or_else(|e| e.into_inner());
        HostPoint {
            ts: (now / 10_000) * 10_000,
            resolution: 10,
            cpu_pct: cpu,
            mem_used_bytes: mem_used,
            mem_total_bytes: mem_total,
            disk_used_bytes: disk_used,
            disk_total_bytes: disk_total,
            load1: read_load1(),
            temp_c: read_temperature(),
        }
    }
}

#[derive(Default)]
pub struct ProcessSampler {
    prev: Option<(u32, u64, i64)>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessSample {
    pub cpu_pct: f64,
    pub mem_bytes: u64,
    pub open_fds: i64,
    pub threads: i64,
}

impl ProcessSampler {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&mut self) {
        self.prev = None;
    }
    pub fn sample(&mut self, pid: u32) -> ProcessSample {
        let now = now_ms();
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            self.prev = None;
            return ProcessSample::default();
        };
        let Some(after_comm) = stat.rfind(')').map(|i| &stat[i + 1..]) else { return ProcessSample::default() };
        let f: Vec<&str> = after_comm.split_whitespace().collect();
        // f[0]=state (field 3), so field N => f[N-3].
        let get = |field: usize| -> u64 { f.get(field.saturating_sub(3)).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) };
        let ticks = get(14) + get(15);
        let threads = get(20) as i64;
        let rss_pages = get(24);
        let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let mut mem = rss_pages * page_size;
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()) {
                        mem = kb * 1024;
                    }
                    break;
                }
            }
        }
        let open_fds = std::fs::read_dir(format!("/proc/{pid}/fd")).map(|rd| rd.count() as i64).unwrap_or(0);
        let cpu = match self.prev {
            Some((prev_pid, prev_ticks, prev_at)) if prev_pid == pid && now > prev_at => {
                let dt = (now - prev_at) as f64 / 1000.0;
                let dticks = ticks.saturating_sub(prev_ticks) as f64;
                if dt > 0.0 && ticks_per_sec > 0.0 { (dticks / ticks_per_sec / dt * 100.0).max(0.0) } else { 0.0 }
            }
            _ => 0.0,
        };
        self.prev = Some((pid, ticks, now));
        ProcessSample { cpu_pct: cpu, mem_bytes: mem, open_fds, threads }
    }
}

pub fn prepare_run_as_data_dir(data_dir: &str, user: &str) -> Result<(), String> {
    unix::chown_tree_for_user(Path::new(data_dir), user)
}
