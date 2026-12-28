use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::error::ApiError;
use crate::models::{HostPoint, MetricPoint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricRange {
    M15,
    H1,
    H24,
    D7,
}

pub fn parse_range(range: &str) -> Result<(MetricRange, i64, i64), ApiError> {
    match range {
        "15m" | "" => Ok((MetricRange::M15, 15 * 60 * 1000, 10)),
        "1h" => Ok((MetricRange::H1, 60 * 60 * 1000, 10)),
        "24h" => Ok((MetricRange::H24, 24 * 60 * 60 * 1000, 60)),
        "7d" => Ok((MetricRange::D7, 7 * 24 * 60 * 60 * 1000, 3600)),
        other => Err(ApiError::validation(format!("invalid range '{other}': expected 15m, 1h, 24h or 7d"))),
    }
}

pub fn bucket_ms(now_ms: i64, resolution_secs: i64) -> i64 {
    let step = resolution_secs * 1000;
    (now_ms / step) * step
}

struct Acc {
    window_start: i64,
    last_active_touch: i64,
    req_count: i64,
    err_count: i64,
    bytes_in: i64,
    bytes_out: i64,
    status: BTreeMap<String, i64>,
    latencies: Vec<f32>,
    active: i64,
    active_area: f64,
    starts: i64,
    cold_start_ms: Option<u64>,
    sleep_events: i64,
    wake_events: i64,
    cpu_pct: f64,
    mem_bytes: u64,
    open_fds: i64,
    threads: i64,
}

impl Acc {
    fn touch(&mut self, now: i64) {
        if now > self.last_active_touch && self.active > 0 {
            self.active_area += self.active as f64 * (now - self.last_active_touch) as f64;
        }
        self.last_active_touch = now;
    }
}

pub struct MetricsAcc {
    inner: Mutex<Acc>,
}

impl MetricsAcc {
    pub fn new(now: i64) -> Self {
        let start = bucket_ms(now, 10);
        MetricsAcc {
            inner: Mutex::new(Acc {
                window_start: start,
                last_active_touch: now,
                req_count: 0,
                err_count: 0,
                bytes_in: 0,
                bytes_out: 0,
                status: BTreeMap::new(),
                latencies: Vec::new(),
                active: 0,
                active_area: 0.0,
                starts: 0,
                cold_start_ms: None,
                sleep_events: 0,
                wake_events: 0,
                cpu_pct: 0.0,
                mem_bytes: 0,
                open_fds: 0,
                threads: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Acc> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn record_request(&self, status: u16, latency_ms: f64, bytes_in: u64) {
        let mut a = self.lock();
        a.req_count += 1;
        if status >= 500 {
            a.err_count += 1;
        }
        a.bytes_in += bytes_in as i64;
        *a.status.entry(status.to_string()).or_insert(0) += 1;
        if a.latencies.len() < 100_000 {
            a.latencies.push(latency_ms.max(0.0) as f32);
        }
    }

    pub fn add_bytes_out(&self, n: u64) {
        self.lock().bytes_out += n as i64;
    }

    pub fn add_tcp_bytes(&self, bytes_in: u64, bytes_out: u64) {
        let mut a = self.lock();
        a.bytes_in += bytes_in as i64;
        a.bytes_out += bytes_out as i64;
    }

    pub fn active_inc(&self, now: i64) {
        let mut a = self.lock();
        a.touch(now);
        a.active += 1;
    }

    pub fn active_dec(&self, now: i64) {
        let mut a = self.lock();
        a.touch(now);
        a.active = (a.active - 1).max(0);
    }

    pub fn record_start(&self, cold_start_ms: u64) {
        let mut a = self.lock();
        a.starts += 1;
        a.cold_start_ms = Some(a.cold_start_ms.map(|v| v.max(cold_start_ms)).unwrap_or(cold_start_ms));
    }

    pub fn record_sleep(&self) {
        self.lock().sleep_events += 1;
    }
    pub fn record_wake(&self) {
        self.lock().wake_events += 1;
    }

    pub fn set_process(&self, cpu_pct: f64, mem_bytes: u64, open_fds: i64, threads: i64) {
        let mut a = self.lock();
        a.cpu_pct = cpu_pct;
        a.mem_bytes = mem_bytes;
        a.open_fds = open_fds;
        a.threads = threads;
    }

    pub fn clear_process(&self) {
        let mut a = self.lock();
        a.cpu_pct = 0.0;
        a.mem_bytes = 0;
        a.open_fds = 0;
        a.threads = 0;
    }

    /// Live summary for the app cards: (requests/sec, memory bytes, cpu %, active connections).
    pub fn summary(&self, now: i64) -> (f64, u64, f64, u64) {
        let mut a = self.lock();
        a.touch(now);
        let elapsed = ((now - a.window_start) as f64 / 1000.0).max(1.0);
        (a.req_count as f64 / elapsed, a.mem_bytes, a.cpu_pct, a.active.max(0) as u64)
    }

    /// Produce a point for the bucket ending at `boundary` and roll the window.
    pub fn flush(&self, boundary: i64, uptime_secs: i64) -> MetricPoint {
        let mut a = self.lock();
        let now = boundary;
        a.touch(now);
        let elapsed = ((now - a.window_start) as f64).max(1.0);
        let avg_active = a.active_area / elapsed;
        let mut lat: Vec<f32> = std::mem::take(&mut a.latencies);
        lat.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let pct = |p: f64| -> Option<f64> {
            if lat.is_empty() {
                None
            } else {
                let idx = (((lat.len() as f64 * p).ceil() as usize).max(1)).min(lat.len()) - 1;
                Some(lat[idx] as f64)
            }
        };
        let point = MetricPoint {
            ts: a.window_start,
            resolution: 10,
            req_count: a.req_count,
            err_count: a.err_count,
            bytes_in: a.bytes_in,
            bytes_out: a.bytes_out,
            active_conns: avg_active,
            status: std::mem::take(&mut a.status),
            lat_p50: pct(0.50),
            lat_p95: pct(0.95),
            lat_p99: pct(0.99),
            cpu_pct: a.cpu_pct,
            mem_bytes: a.mem_bytes,
            open_fds: a.open_fds,
            threads: a.threads,
            uptime_secs,
            starts: a.starts,
            cold_start_ms: a.cold_start_ms.take(),
            sleep_events: a.sleep_events,
            wake_events: a.wake_events,
        };
        a.req_count = 0;
        a.err_count = 0;
        a.bytes_in = 0;
        a.bytes_out = 0;
        a.active_area = 0.0;
        a.last_active_touch = now;
        a.window_start = now;
        a.starts = 0;
        a.sleep_events = 0;
        a.wake_events = 0;
        point
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cutoffs {
    pub raw_cutoff: i64,
    pub min_cutoff: i64,
    pub retention_cutoff: i64,
}

/// Rollups keep metrics simple and bounded:
///   * 10s raw buckets are kept for 1 hour, then aggregated into 1min buckets;
///   * 1min buckets are kept for 48 hours, then aggregated into 1h buckets;
///   * everything older than KRIEL_METRICS_RETENTION is deleted.
pub fn cutoffs(now_ms: i64, retention_ms: i64) -> Cutoffs {
    let raw = ((now_ms - 3_600_000) / 60_000) * 60_000;
    let min = ((now_ms - 48 * 3_600_000) / 3_600_000) * 3_600_000;
    Cutoffs { raw_cutoff: raw, min_cutoff: min, retention_cutoff: now_ms - retention_ms }
}

pub fn host_point_to_live(h: &HostPoint, disks: &[crate::models::DiskUsage], app_count: usize, running_count: usize, uptime_secs: u64) -> crate::models::HostLive {
    crate::models::HostLive {
        ts: h.ts,
        cpu_pct: h.cpu_pct,
        mem_used_bytes: h.mem_used_bytes,
        mem_total_bytes: h.mem_total_bytes,
        disk_used_bytes: h.disk_used_bytes,
        disk_total_bytes: h.disk_total_bytes,
        load1: h.load1,
        temp_c: h.temp_c,
        uptime_secs,
        app_count,
        running_count,
        disks: disks.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_and_flush_reset() {
        let acc = MetricsAcc::new(0);
        for i in 0..100 {
            acc.record_request(if i == 99 { 500 } else { 200 }, (i + 1) as f64, 10);
        }
        acc.add_bytes_out(50);
        acc.active_inc(0);
        let p = acc.flush(10_000, 5);
        assert_eq!(p.req_count, 100);
        assert_eq!(p.err_count, 1);
        assert_eq!(p.bytes_in, 1000);
        assert_eq!(p.bytes_out, 50);
        assert_eq!(p.status.get("200"), Some(&99));
        assert!((p.lat_p50.unwrap() - 50.0).abs() < 0.01);
        assert!((p.lat_p99.unwrap() - 99.0).abs() < 0.01);
        assert!(p.active_conns > 0.0);
        let p2 = acc.flush(20_000, 15);
        assert_eq!(p2.req_count, 0);
        assert!(p2.lat_p50.is_none());
    }

    #[test]
    fn ranges_and_cutoffs() {
        assert_eq!(parse_range("15m").unwrap().2, 10);
        assert_eq!(parse_range("24h").unwrap().2, 60);
        assert_eq!(parse_range("7d").unwrap().2, 3600);
        assert!(parse_range("bogus").is_err());
        let c = cutoffs(1_000_000_000_000, 7 * 86_400_000);
        assert!(c.raw_cutoff % 60_000 == 0);
        assert!(c.min_cutoff % 3_600_000 == 0);
    }
}
