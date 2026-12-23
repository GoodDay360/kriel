//! Host and process metrics for macOS and Windows using the `sysinfo` crate's native APIs.
use std::path::Path;
use std::sync::Mutex;

use sysinfo::{Components, Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::models::{HostPoint, now_ms};

pub struct HostMetricsSource {
    inner: Mutex<HostInner>,
}

struct HostInner {
    sys: System,
    disks: Disks,
    comps: Components,
}

impl HostMetricsSource {
    pub fn new() -> Self {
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
        let mut best: Option<(usize, u64, u64)> = None;
        for d in inner.disks.list() {
            let mp = d.mount_point();
            let total = d.total_space();
            let used = total.saturating_sub(d.available_space());
            let prefix_len = if data_dir.starts_with(mp) { mp.as_os_str().len() } else { 0 };
            let better = match best {
                None => true,
                Some((bl, _, _)) => prefix_len > bl || (prefix_len == bl && total > 0),
            };
            if better {
                best = Some((prefix_len, used, total));
            }
        }
        let (disk_used, disk_total) = best.map(|(_, u, t)| (u, t)).unwrap_or((0, 0));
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
