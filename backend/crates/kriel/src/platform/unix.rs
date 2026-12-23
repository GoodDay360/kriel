//! Shared Unix helpers (Linux and macOS): process groups, signals, run-as-user.
use std::ffi::CString;
use std::os::unix::process::CommandExt;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ResolvedUser {
    pub uid: libc::uid_t,
    pub gid: libc::gid_t,
    pub groups: Vec<libc::gid_t>,
}

/// Resolve a local user by parsing /etc/passwd and asking libc for supplementary groups.
/// Works for local accounts on Linux and macOS (directory-service-only macOS accounts are not resolved;
/// use the numeric local account or start Kriel as that user in that case).
pub fn resolve_user(username: &str) -> Result<ResolvedUser, String> {
    if username.is_empty() {
        return Err("empty run-as user".into());
    }
    let passwd = std::fs::read_to_string("/etc/passwd").map_err(|e| format!("cannot read /etc/passwd: {e}"))?;
    let mut found: Option<(u32, u32)> = None;
    for line in passwd.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 4 && parts[0] == username {
            let uid: u32 = parts[2].parse().map_err(|_| format!("invalid uid for user '{username}'"))?;
            let gid: u32 = parts[3].parse().map_err(|_| format!("invalid gid for user '{username}'"))?;
            found = Some((uid, gid));
            break;
        }
    }
    let Some((uid, gid)) = found else {
        return Err(format!("run-as user '{username}' was not found in /etc/passwd"));
    };
    let name = CString::new(username).map_err(|_| "run-as user contains NUL".to_string())?;
    let mut groups: Vec<libc::gid_t> = Vec::new();
    // getgrouplist: first call sizes the array, second fills it.
    unsafe {
        let mut ngroups: libc::c_int = 64;
        let mut buf = vec![0 as libc::gid_t; ngroups as usize];
        let rc = libc::getgrouplist(name.as_ptr(), gid as libc::gid_t, buf.as_mut_ptr(), &mut ngroups);
        if rc < 0 {
            if ngroups <= 0 || ngroups > 65_536 {
                groups.push(gid as libc::gid_t);
            } else {
                buf.resize(ngroups as usize, 0);
                let rc2 = libc::getgrouplist(name.as_ptr(), gid as libc::gid_t, buf.as_mut_ptr(), &mut ngroups);
                if rc2 >= 0 {
                    buf.truncate(ngroups.max(0) as usize);
                    groups = buf;
                } else {
                    groups.push(gid as libc::gid_t);
                }
            }
        } else {
            buf.truncate(ngroups.max(0) as usize);
            groups = buf;
        }
    }
    if !groups.contains(&(gid as libc::gid_t)) {
        groups.push(gid as libc::gid_t);
    }
    let _ = name;
    Ok(ResolvedUser { uid: uid as libc::uid_t, gid: gid as libc::gid_t, groups })
}

/// Configure a std Command for a new process group and optional run-as user.
/// Returns the resolved user so the caller can repeat the identity drop in another pre_exec hook if needed.
pub fn configure_command(cmd: &mut Command, run_as: Option<&str>) -> Result<Option<ResolvedUser>, String> {
    cmd.process_group(0);
    if let Some(user) = run_as {
        let resolved = resolve_user(user)?;
        let r = resolved.clone();
        // SAFETY: only async-signal-safe libc calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if !r.groups.is_empty() {
                    if libc::setgroups(r.groups.len(), r.groups.as_ptr()) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if libc::setgid(r.gid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::setuid(r.uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Some(resolved))
    } else {
        Ok(None)
    }
}

/// Send a graceful termination request to the whole process group.
pub fn signal_graceful(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    unsafe {
        libc::kill(-(pgid as i32), libc::SIGTERM);
    }
}

/// Force-kill the whole process group.
pub fn signal_force(pgid: u32) {
    if pgid == 0 || pgid > i32::MAX as u32 {
        return;
    }
    unsafe {
        libc::kill(-(pgid as i32), libc::SIGKILL);
    }
}

pub fn host_uptime_secs() -> u64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()))
        .map(|v| v as u64)
        .unwrap_or(0)
}

pub fn disk_usage(path: &std::path::Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return (0, 0) };
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return (0, 0);
        }
        let block = st.f_frsize as u64;
        let total = st.f_blocks as u64 * block;
        let free = st.f_bavail as u64 * block;
        (total.saturating_sub(free), total)
    }
}

/// Create a symlink honouring archive permissions is handled in archive.rs; this helper only sets mode bits.
pub fn set_mode(path: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

pub fn make_executable(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path)?;
    let mode = meta.permissions().mode();
    if mode & 0o111 != 0 {
        // Already executable (common on NTFS/FAT mounts that expose fixed permission bits and
        // ignore chmod). Executing still requires the mount itself not to be `noexec`.
        return Ok(());
    }
    let mut perm = meta.permissions();
    perm.set_mode(mode | 0o111);
    match std::fs::set_permissions(path, perm) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Some FUSE/NTFS drivers reject chmod but report executable bits after the attempt;
            // accept that instead of failing the deploy.
            if std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false) {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    e.kind(),
                    format!(
                        "cannot set executable bit on {}: {e}; if KRIEL_DATA_DIR is on an NTFS/FAT/external mount, mount it with executable permissions (not noexec, and with chmod/fmask allowing +x)",
                        path.display()
                    ),
                ))
            }
        }
    }
}

pub fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

/// When Kriel runs as root and an app runs as another user, give that user ownership of its
/// persistent data folder so it can write there. Symlinks are not followed.
pub fn chown_tree_for_user(root: &std::path::Path, username: &str) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let user = resolve_user(username)?;
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    fn rec(p: &std::path::Path, uid: u32, gid: u32) -> Result<(), String> {
        let c = CString::new(p.as_os_str().as_bytes()).map_err(|_| format!("path contains NUL: {}", p.display()))?;
        if unsafe { libc::lchown(c.as_ptr(), uid, gid) } != 0 {
            return Err(format!("cannot chown {}: {}", p.display(), std::io::Error::last_os_error()));
        }
        let meta = std::fs::symlink_metadata(p).map_err(|e| format!("cannot stat {}: {e}", p.display()))?;
        if meta.is_dir() {
            for ent in std::fs::read_dir(p).map_err(|e| format!("cannot read {}: {e}", p.display()))? {
                let ent = ent.map_err(|e| e.to_string())?;
                rec(&ent.path(), uid, gid)?;
            }
        }
        Ok(())
    }
    rec(root, user.uid, user.gid)
}
