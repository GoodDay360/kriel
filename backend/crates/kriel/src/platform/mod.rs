//! Small platform layer. Everything OS-specific lives behind these modules; the rest of Kriel
//! is shared code compiled identically for Linux, macOS and Windows.
//!
//! Linux:   process groups + signals + prctl(PR_SET_PDEATHSIG), cgroup v2 limits, /proc+/sys metrics.
//! macOS:   process groups + signals, native metrics via sysinfo, no resource limits.
//! Windows: Job Objects (kill tree, limits), CTRL_BREAK graceful stop, sysinfo metrics.

#[cfg(unix)]
mod unix;

mod disks;
pub use disks::list_disks;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(target_os = "linux"))]
mod sysinfo_common;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;


/// Terminate leftover processes belonging to one app, including children that moved into their
/// own process group (Easy Horizon's supervisor starts its engine that way). On Linux processes
/// are matched by the `KRIEL_APP_ID` marker, with `KRIEL_APP_DATA_DIR` as a fallback for
/// processes started by older Kriel builds.
#[cfg(target_os = "linux")]
pub fn terminate_tagged_processes(app_id: &str, data_dir: &str, grace: std::time::Duration) {
    let my_pid = std::process::id();
    let id_marker = format!("KRIEL_APP_ID={app_id}");
    let data_marker = format!("KRIEL_APP_DATA_DIR={data_dir}");
    let mut pids: Vec<u32> = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return };
    for ent in rd.flatten() {
        let Some(pid) = ent.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        if pid <= 1 || pid == my_pid {
            continue;
        }
        let Ok(env) = std::fs::read(ent.path().join("environ")) else { continue };
        let mut has_id_key = false;
        let mut matches_id = false;
        let mut matches_data = false;
        for item in env.split(|b| *b == 0) {
            if item.starts_with(b"KRIEL_APP_ID=") {
                has_id_key = true;
                if item == id_marker.as_bytes() {
                    matches_id = true;
                }
            } else if item == data_marker.as_bytes() {
                matches_data = true;
            }
        }
        if matches_id || (matches_data && !has_id_key) {
            pids.push(pid);
        }
    }
    if pids.is_empty() {
        return;
    }
    for pid in &pids {
        // SAFETY: plain signal syscall to a PID discovered from /proc.
        unsafe {
            libc::kill(*pid as i32, libc::SIGTERM);
        }
    }
    if !grace.is_zero() {
        std::thread::sleep(grace);
    }
    for pid in &pids {
        // SAFETY: plain signal syscall; still-alive processes are force killed.
        unsafe {
            if libc::kill(*pid as i32, 0) == 0 {
                libc::kill(*pid as i32, libc::SIGKILL);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn terminate_tagged_processes(_app_id: &str, _data_dir: &str, _grace: std::time::Duration) {}

/// Cross-platform check whether a process with the given PID still exists.
pub fn process_alive(pid: u32) -> bool {
    let p = sysinfo::Pid::from_u32(pid);
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[p]),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    sys.process(p).is_some()
}
