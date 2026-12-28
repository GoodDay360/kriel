//! Host and process metrics for macOS and Windows using the `sysinfo` crate's native APIs.
use std::path::Path;
use std::sync::Mutex;

use sysinfo::{Components, Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::models::{DiskUsage, HostPoint, now_ms};

pub struct HostMetricsSource {
    inner: Mutex<HostInner>,
}

struct HostInner {
    sys: System,
    disks: Disks,
    comps: Components,
}

impl HostMetricsSource {
    pub fn new(_data_dir: &Path) -> Self {
        let mut sys = System::new();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        HostMetricsSource {
            inner: Mutex::new(HostInner { sys, disks: Disks::new_with_refreshed_list(), comps: Components::new_with_refreshed_list() }),
        }
    }

    pub fn sample(&self, data_dir: &Path) -> HostPoint {
        let now = now_ms();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.sys.refresh_cpu_usage();
        inner.sys.refresh_memory();
        inner.disks.refresh(true);
        inner.comps.refresh(true);
        let total_mem = inner.sys.total_memory();
        let avail_mem = inner.sys.available_memory();
        let mem_used = total_mem.saturating_sub(avail_mem);
        // Disk usage must describe the filesystem that actually contains KRIEL_DATA_DIR, not
        // simply the first/largest disk. Canonicalize the (existing) data dir, then pick the
        // disk whose mount point is the longest path prefix of it (case-insensitive on Windows).
        let target = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let target_norm = normalize_mount_path(&target);
        let mut best: Option<(usize, u64, u64)> = None;
        for d in inner.disks.list() {
            let mp = d.mount_point();
            let total = d.total_space();
            let used = total.saturating_sub(d.available_space());
            if let Some(prefix_len) = mount_prefix_len(&target_norm, &normalize_mount_path(mp)) {
                if best.map(|(bl, _, _)| prefix_len > bl).unwrap_or(true) {
                    best = Some((prefix_len, used, total));
                }
            }
        }
        // Fallback only when no mount point matches (e.g. unusual virtual filesystems): use the
        // largest reported disk. When KRIEL_DATA_DIR exists on a mounted volume this is not used.
        let (disk_used, disk_total) = best.map(|(_, u, t)| (u, t)).unwrap_or_else(|| {
            inner
                .disks
                .list()
                .iter()
                .map(|d| {
                    let total = d.total_space();
                    (total.saturating_sub(d.available_space()), total)
                })
                .max_by_key(|(_, total)| *total)
                .unwrap_or((0, 0))
        });
        let temp = inner.comps.list().iter().find_map(|c| c.temperature().map(|t| t as f64));
        HostPoint {
            ts: (now / 10_000) * 10_000,
            resolution: 10,
            cpu_pct: inner.sys.global_cpu_usage() as f64,
            mem_used_bytes: mem_used,
            mem_total_bytes: total_mem,
            disk_used_bytes: disk_used,
            disk_total_bytes: disk_total,
            load1: System::load_average().one,
            temp_c: temp,
        }
    }

    pub fn disks(&self) -> Vec<DiskUsage> {
        super::list_disks(None)
    }
}

pub struct ProcessSampler {
    sys: System,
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
        ProcessSampler { sys: System::new() }
    }
    pub fn reset(&mut self) {
        self.sys = System::new();
    }
    pub fn sample(&mut self, pid: u32) -> ProcessSample {
        let p = Pid::from_u32(pid);
        let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
        self.sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[p]), true, kind);
        match self.sys.process(p) {
            Some(proc) => ProcessSample {
                cpu_pct: (proc.cpu_usage() as f64).max(0.0),
                mem_bytes: proc.memory(),
                open_fds: 0,
                threads: 0,
            },
            None => ProcessSample::default(),
        }
    }
}

pub fn host_uptime_secs() -> u64 {
    System::uptime()
}

/// Normalize a path for mount-prefix comparison: forward slashes, no Windows verbatim prefix,
/// no trailing slash (except for a bare root), lowercase on Windows (case-insensitive paths).
fn normalize_mount_path(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_string();
    }
    if s.len() > 1 {
        while s.ends_with('/') && s.len() > 1 {
            s.pop();
        }
    }
    #[cfg(windows)]
    {
        s = s.to_ascii_lowercase();
        // \\?\C:\... style prefixes become "c:/..." after stripping "//?/"
        if s.starts_with("unc/") {
            s = format!("//{}", &s[4..]);
        }
    }
    if s.is_empty() {
        "/".to_string()
    } else {
        s
    }
}

/// Returns the mount prefix length when `mount` contains `target` (or equals it).
fn mount_prefix_len(target: &str, mount: &str) -> Option<usize> {
    if mount == "/" {
        return Some(1);
    }
    if target == mount {
        return Some(mount.len());
    }
    if target.starts_with(mount) && target.as_bytes().get(mount.len()) == Some(&b'/') {
        return Some(mount.len());
    }
    None
}
