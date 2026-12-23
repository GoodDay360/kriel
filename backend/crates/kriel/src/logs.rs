use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use tokio::sync::broadcast;

use crate::models::{LogLine, now_ms};

pub const RING_CAPACITY: usize = 5000;
pub const LOG_FILE_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const LOG_ROTATIONS: u32 = 3; // base + .1 + .2

struct LogInner {
    seq: u64,
    lines: VecDeque<LogLine>,
    file: Option<File>,
    file_size: u64,
}

pub struct LogStore {
    pub app_id: String,
    log_dir: PathBuf,
    inner: Mutex<LogInner>,
    tx: broadcast::Sender<LogLine>,
}

impl LogStore {
    pub fn new(app_id: &str, log_dir: &Path) -> Self {
        let _ = fs::create_dir_all(log_dir);
        let (tx, _) = broadcast::channel(2048);
        LogStore {
            app_id: app_id.to_string(),
            log_dir: log_dir.to_path_buf(),
            inner: Mutex::new(LogInner { seq: 0, lines: VecDeque::with_capacity(256), file: None, file_size: 0 }),
            tx,
        }
    }

    fn base_path(&self) -> PathBuf {
        self.log_dir.join(format!("{}.log", self.app_id))
    }

    fn rotated_path(&self, n: u32) -> PathBuf {
        self.log_dir.join(format!("{}.log.{}", self.app_id, n))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LogLine> {
        self.tx.subscribe()
    }

    pub fn push(&self, stream: &str, raw_line: &str) {
        let ts = now_ms();
        let line: String = raw_line.chars().take(16 * 1024).collect();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.seq += 1;
        let ll = LogLine { seq: inner.seq, ts, app_id: self.app_id.clone(), stream: stream.to_string(), line };
        inner.lines.push_back(ll.clone());
        while inner.lines.len() > RING_CAPACITY {
            inner.lines.pop_front();
        }
        self.write_disk(&mut inner, &ll);
        let _ = self.tx.send(ll);
    }

    fn write_disk(&self, inner: &mut LogInner, ll: &LogLine) {
        if inner.file.is_none() {
            match OpenOptions::new().create(true).append(true).open(self.base_path()) {
                Ok(f) => {
                    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
                    inner.file = Some(f);
                    inner.file_size = size;
                }
                Err(_) => return,
            }
        }
        let entry = format!("{} [{}] {}\n", format_ts(ll.ts), ll.stream, ll.line);
        let bytes = entry.len() as u64;
        if inner.file_size > 0 && inner.file_size + bytes > LOG_FILE_MAX_BYTES {
            self.rotate(inner);
        }
        if let Some(f) = inner.file.as_mut() {
            if f.write_all(entry.as_bytes()).is_ok() {
                inner.file_size += bytes;
            }
        }
    }

    fn rotate(&self, inner: &mut LogInner) {
        inner.file = None;
        // base.log -> .1, .1 -> .2, drop the oldest
        let _ = fs::remove_file(self.rotated_path(LOG_ROTATIONS - 1));
        for n in (1..LOG_ROTATIONS - 1).rev() {
            let from = self.rotated_path(n);
            let to = self.rotated_path(n + 1);
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        let base = self.base_path();
        if base.exists() {
            let _ = fs::rename(&base, self.rotated_path(1));
        }
        inner.file_size = 0;
        match OpenOptions::new().create(true).write(true).truncate(true).open(self.base_path()) {
            Ok(f) => inner.file = Some(f),
            Err(_) => inner.file = None,
        }
    }

    pub fn tail(&self, stream: Option<&str>, search: Option<&str>, limit: usize, since_seq: Option<u64>) -> Vec<LogLine> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let needle = search.map(|s| s.to_ascii_lowercase()).filter(|s| !s.is_empty());
        let limit = limit.clamp(1, RING_CAPACITY);
        let mut out: Vec<LogLine> = inner
            .lines
            .iter()
            .filter(|l| since_seq.map(|s| l.seq > s).unwrap_or(true))
            .filter(|l| stream.map(|s| s.is_empty() || s == "all" || l.stream == s).unwrap_or(true))
            .filter(|l| needle.as_ref().map(|n| l.line.to_ascii_lowercase().contains(n)).unwrap_or(true))
            .cloned()
            .collect();
        if out.len() > limit {
            out = out.split_off(out.len() - limit);
        }
        out
    }

    pub fn line_count(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).lines.len()
    }

    pub fn clear_disk_current(&self) {
        // Used only on app deletion; runtime keeps the store in memory.
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        drop(inner);
        let _ = fs::remove_file(self.base_path());
        for n in 1..=LOG_ROTATIONS {
            let _ = fs::remove_file(self.rotated_path(n));
        }
    }

    /// Remove rotated log files whose mtime is older than the retention window.
    pub fn prune_old_files(&self, retention: Duration) {
        let cutoff = SystemTime::now().checked_sub(retention);
        let Ok(rd) = fs::read_dir(&self.log_dir) else { return };
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if !name.starts_with(&format!("{}.log.", self.app_id)) {
                continue;
            }
            if let Ok(meta) = ent.metadata() {
                if let (Some(m), Some(c)) = (meta.modified().ok(), cutoff) {
                    if m < c {
                        let _ = fs::remove_file(ent.path());
                    }
                }
            }
        }
    }
}

pub fn log_download_text(store: &LogStore, stream: Option<&str>, search: Option<&str>) -> String {
    let lines = store.tail(stream, search, RING_CAPACITY, None);
    let mut out = String::new();
    for l in lines {
        out.push_str(&format!("{} [{}] {}\n", format_ts(l.ts), l.stream, l.line));
    }
    out
}

/// Format epoch milliseconds as `YYYY-MM-DDTHH:MM:SS.mmmZ` without external crates.
pub fn format_ts(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02}T{h:02}:{m:02}:{s:02}.{millis:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_timestamps() {
        assert_eq!(format_ts(0), "1970-01-01T00:00:00.000Z");
        // 2023-11-14T22:13:20.000Z
        assert_eq!(format_ts(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
    }

    #[test]
    fn ring_tail_filters_and_seq() {
        let dir = std::env::temp_dir().join(format!("kriel-logs-{}-{}", std::process::id(), crate::crypto::random_token(5)));
        let store = LogStore::new("app1", &dir);
        for i in 0..10 {
            store.push(if i % 2 == 0 { "stdout" } else { "stderr" }, &format!("line {i} hello"));
        }
        let all = store.tail(None, None, 100, None);
        assert_eq!(all.len(), 10);
        assert_eq!(all[0].seq, 1);
        let err = store.tail(Some("stderr"), None, 100, None);
        assert!(err.iter().all(|l| l.stream == "stderr") && err.len() == 5);
        let searched = store.tail(None, Some("LINE 7"), 100, None);
        assert_eq!(searched.len(), 1);
        let limited = store.tail(None, None, 3, None);
        assert_eq!(limited.len(), 3);
        assert_eq!(limited.last().unwrap().seq, 10);
        let since = store.tail(None, None, 100, Some(8));
        assert_eq!(since.len(), 2);
        assert!(dir.join("app1.log").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
