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
