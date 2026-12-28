//! Cross-platform mounted filesystem list backed by sysinfo (Linux, macOS, Windows).
use std::collections::HashSet;
use std::path::Path;

use crate::models::DiskUsage;

fn is_real_filesystem(fs: &str, mount: &str) -> bool {
    let fs = fs.to_ascii_lowercase();
    match fs.as_str() {
        "ext2" | "ext3" | "ext4" | "xfs" | "btrfs" | "zfs" | "ntfs" | "ntfs3" | "fuseblk"
        | "vfat" | "exfat" | "f2fs" | "hfs" | "hfsplus" | "apfs" | "ufs" | "jfs" | "reiserfs"
        | "squashfs" | "iso9660" | "udf" | "vboxsf" | "9p" | "cifs" | "smb3" | "nfs" | "nfs4"
        | "fat" | "fat16" | "fat32" | "msdos" | "refs" => true,
        "overlay" => mount == "/",
        _ => false,
    }
}

fn skip_mount(mount: &str) -> bool {
    if mount == "/" {
        return false;
    }
    let norm = mount.replace('\\', "/");
    ["/dev/", "/proc/", "/sys/", "/run/", "/snap/", "/var/lib/docker/"]
        .iter()
        .any(|p| norm.starts_with(p))
        || norm == "/dev"
        || norm == "/proc"
        || norm == "/sys"
        || norm == "/run"
}

/// List real mounted filesystems. If `prioritize` is given, the filesystem containing that path
/// is listed first (used for the app data / game server disk).
pub fn list_disks(prioritize: Option<&Path>) -> Vec<DiskUsage> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut out: Vec<DiskUsage> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for d in disks.list() {
        let mount = d.mount_point().display().to_string();
        let fs = d.file_system().to_string_lossy().to_string();
        if !is_real_filesystem(&fs, &mount) || skip_mount(&mount) {
            continue;
        }
        if !seen.insert(mount.clone()) {
            continue;
        }
        let total = d.total_space();
        if total == 0 {
            continue;
        }
        out.push(DiskUsage {
            mount,
            used_bytes: total.saturating_sub(d.available_space()),
            total_bytes: total,
        });
    }
    let target_norm = prioritize
        .and_then(|p| std::fs::canonicalize(p).ok().or_else(|| Some(p.to_path_buf())))
        .map(|p| p.to_string_lossy().replace('\\', "/"));
    out.sort_by(|a, b| {
        let hit = |mount: &str| {
            target_norm.as_ref().map(|t| {
                let m = mount.trim_end_matches('/');
                t == mount || t.starts_with(&format!("{m}/"))
            }).unwrap_or(false)
        };
        let a_hit = hit(&a.mount);
        let b_hit = hit(&b.mount);
        let root_first = |m: &str| m == "/" || (m.len() == 3 && m.ends_with(":/"));
        b_hit
            .cmp(&a_hit)
            .then_with(|| root_first(&b.mount).cmp(&root_first(&a.mount)))
            .then_with(|| a.mount.cmp(&b.mount))
    });
    out
}
