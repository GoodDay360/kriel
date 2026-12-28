use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, OpenProcess, PROCESS_TERMINATE, TerminateProcess,
};

use crate::models::{Features, Limits};

pub use super::sysinfo_common::{HostMetricsSource, ProcessSampler, ProcessSample, host_uptime_secs};

pub const PLATFORM: &str = "windows";
pub const RUN_AS_SUPPORTED: bool = false;
pub const LIMITS_SUPPORTED: bool = true;

pub fn default_data_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("Kriel")
}

pub fn features() -> Features {
    Features {
        platform: "windows".into(),
        arch: std::env::consts::ARCH.into(),
        run_as_user: false,
        run_as_user_note: Some("Run-as user is not supported on Windows in v1; the option is hidden.".into()),
        resource_limits: true,
        limits_kind: "job_object".into(),
        resource_limits_note: Some("Memory and CPU limits use a Job Object; CPU quota is % of one core (capped by total CPU).".into()),
        systemd_import: false,
        cgroup_v2: false,
    }
}

pub fn configure_command(cmd: &mut std::process::Command, run_as: Option<&str>) -> Result<(), String> {
    if run_as.is_some() {
        return Err("run-as user is not supported on Windows in v1".into());
    }
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    Ok(())
}

pub fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

pub fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(()) // no executable bit on Windows
}
pub fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub fn validate_run_as_user(_name: &str) -> Result<(), String> {
    Err("run-as user is not supported on Windows in v1".into())
}

/// Owns a Job Object handle. Closing it terminates every process still in the job.
#[derive(Debug)]
pub struct JobHandle {
    job: HANDLE,
}

// HANDLE is a kernel object handle; using it from multiple threads is valid.
unsafe impl Send for JobHandle {}
unsafe impl Sync for JobHandle {}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.job.is_null() {
            unsafe { CloseHandle(self.job) };
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlatformHandle {
    pub job: Option<Arc<JobHandle>>,
}

pub fn after_spawn(pid: u32, _app_id: &str, _generation: u64, limits: &Limits) -> (PlatformHandle, Option<String>) {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return (PlatformHandle { job: None }, Some("could not create Windows Job Object; process tree kill falls back to TerminateProcess".into()));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(mb) = limits.memory_mb {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = mb.saturating_mul(1024 * 1024) as usize;
        }
        let mut warning: Option<String> = None;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            warning = Some("could not set Job Object memory limit; app started without it".into());
        }
        if let Some(pct) = limits.cpu_quota_pct {
            let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1).max(1);
            let rate = ((pct as u64 * 100) / cores).clamp(1, 10_000) as u32;
            let mut cpu: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = std::mem::zeroed();
            cpu.ControlFlags = JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
            cpu.Anonymous.CpuRate = rate;
            if SetInformationJobObject(
                job,
                JobObjectCpuRateControlInformation,
                &cpu as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            ) == 0
            {
                warning = Some("could not set Job Object CPU limit; app started without it".into());
            }
        }
        // PROCESS_SET_QUOTA | PROCESS_TERMINATE
        let process = OpenProcess(0x0100 | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            CloseHandle(job);
            return (PlatformHandle { job: None }, Some("could not open app process to assign Job Object; tree kill falls back to TerminateProcess".into()));
        }
        let assigned = AssignProcessToJobObject(job, process);
        CloseHandle(process);
        if assigned == 0 {
            CloseHandle(job);
            return (PlatformHandle { job: None }, Some("could not assign app process to Job Object; tree kill falls back to TerminateProcess".into()));
        }
        let handle = Arc::new(JobHandle { job });
        (PlatformHandle { job: Some(handle) }, warning)
    }
}

/// Ask a console app to stop with CTRL_BREAK (works when Kriel shares a console with it).
pub fn signal_graceful(pid: u32, handle: &PlatformHandle) {
    let _ = handle;
    unsafe {
        GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid);
    }
}

/// Terminate the whole job (or just the process if the Job Object is unavailable).
pub fn signal_force(pid: u32, handle: &PlatformHandle) {
    unsafe {
        if let Some(job) = &handle.job {
            TerminateJobObject(job.job, 1);
        } else {
            let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !process.is_null() {
                TerminateProcess(process, 1);
                CloseHandle(process);
            }
        }
    }
}

/// Force-kill a process without a stored Job Object handle (e.g. recovered from a pid file).
pub fn force_kill_pid(pid: u32) {
    let handle = PlatformHandle { job: None };
    signal_force(pid, &handle);
}

/// After the root process exits, terminate any descendants still left in the job.
pub fn cleanup_after_exit(handle: &PlatformHandle) {
    if let Some(job) = &handle.job {
        unsafe {
            TerminateJobObject(job.job, 0);
        }
    }
}

pub fn prepare_run_as_data_dir(_data_dir: &str, user: &str) -> Result<(), String> {
    Err(format!("run-as user '{user}' is not supported on Windows in v1"))
}
