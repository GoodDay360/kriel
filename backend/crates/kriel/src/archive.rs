//! Safe pure-Rust archive extraction and inspection (zip, tar.gz, tar.xz).
//! No external tools are used. Protects against path traversal, escaping symlinks/hardlinks,
//! zip bombs (total extracted bytes + entry count) and preserves Unix permission bits.
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

use crate::models::{ArchiveFile, ExecutableInfo};
use crate::{exec_check, platform};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
    TarXz,
}

pub fn format_from_filename(filename: &str) -> Option<ArchiveFormat> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        Some(ArchiveFormat::Zip)
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        Some(ArchiveFormat::TarGz)
    } else if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        Some(ArchiveFormat::TarXz)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub struct ExtractLimits {
    pub max_total_bytes: u64,
    pub max_files: usize,
}

#[derive(Clone, Debug)]
pub struct ExtractedEntry {
    pub path: String,
    pub size: u64,
    pub kind: String,
    pub executable: bool,
}

/// Normalize an archive member path. Rejects absolute paths, `..`, Windows drive/UNC prefixes,
/// NUL bytes and empty names. Backslashes are treated as separators on every OS so a zip made
/// on Windows cannot escape on Unix (and vice versa).
pub fn sanitize_entry_path(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() {
        return Err("archive contains an entry with an empty name".into());
    }
    if name.contains('\0') {
        return Err(format!("archive entry contains NUL byte: {:?}", name));
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("archive entry uses an absolute path: {name}"));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return Err(format!("archive entry uses a drive prefix: {name}"));
    }
    let mut out = PathBuf::new();
    for comp in normalized.split('/') {
        match comp {
            "" | "." => continue,
            ".." => return Err(format!("archive entry escapes the target folder (path traversal): {name}")),
            c => {
                if c.contains(':') {
                    return Err(format!("archive entry contains ':' (drive/stream prefix): {name}"));
                }
                out.push(c);
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(format!("archive entry has no usable path: {name}"));
    }
    Ok(out)
}

/// Validate a symlink/hardlink target: it must stay inside the extraction root.
/// `link_rel` is the member path of the link, `target` is the raw link target.
pub fn sanitize_link_target(link_rel: &Path, target: &str) -> Result<PathBuf, String> {
    if target.is_empty() || target.contains('\0') {
        return Err(format!("archive link {} has an invalid target", link_rel.display()));
    }
    let normalized = target.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("archive link {} points to an absolute path outside the release folder: {target}", link_rel.display()));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return Err(format!("archive link {} points to a drive path outside the release folder: {target}", link_rel.display()));
    }
    let mut stack: Vec<String> = Vec::new();
    if !target.starts_with('/') {
        // For relative links, resolve against the link's parent directory.
        // Hardlink targets are archive-root relative; both are inside if the stack never underflows
        // below the root. A hardlink with ".." is rejected outright to be conservative.
        if let Some(parent) = link_rel.parent() {
            for c in parent.components() {
                if let Component::Normal(s) = c {
                    stack.push(s.to_string_lossy().to_string());
                }
            }
        }
    }
    for comp in normalized.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return Err(format!("archive link {} points outside the release folder: {target}", link_rel.display()));
                }
            }
            c => {
                if c.contains(':') {
                    return Err(format!("archive link {} has an unsafe target: {target}", link_rel.display()));
                }
                stack.push(c.to_string());
            }
        }
    }
    if stack.is_empty() {
        return Err(format!("archive link {} points at the release folder root", link_rel.display()));
    }
    Ok(stack.iter().collect())
}

struct ExtractCtx {
    dest: PathBuf,
    limits: ExtractLimits,
    total: u64,
    count: usize,
    entries: Vec<ExtractedEntry>,
    deferred_dir_modes: Vec<(PathBuf, u32)>,
}

impl ExtractCtx {
    fn new(dest: &Path, limits: ExtractLimits) -> Self {
        ExtractCtx { dest: dest.to_path_buf(), limits, total: 0, count: 0, entries: Vec::new(), deferred_dir_modes: Vec::new() }
    }
    fn parent(path: &Path) -> Result<(), String> {
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).map_err(|e| format!("cannot create folder {}: {e}", p.display()))?;
        }
        Ok(())
    }
    fn count_entry(&mut self, name: &str) -> Result<(), String> {
        self.count += 1;
        if self.count > self.limits.max_files {
            return Err(format!(
                "archive has more than {} entries (file count limit to protect against zip bombs); entry: {name}",
                self.limits.max_files
            ));
        }
        Ok(())
    }
    fn check_declared_size(&self, rel: &Path, size: u64) -> Result<(), String> {
        if self.total.saturating_add(size) > self.limits.max_total_bytes {
            return Err(format!(
                "archive expands to more than {} bytes (extracted size limit to protect against zip bombs); entry: {}",
                self.limits.max_total_bytes,
                rel.display()
            ));
        }
        Ok(())
    }
    fn add_bytes(&mut self, rel: &Path, n: u64) -> Result<(), String> {
        self.total = self.total.saturating_add(n);
        if self.total > self.limits.max_total_bytes {
            return Err(format!(
                "archive expands to more than {} bytes (extracted size limit to protect against zip bombs); entry: {}",
                self.limits.max_total_bytes,
                rel.display()
            ));
        }
        Ok(())
    }
    fn copy_limited<R: Read>(&mut self, rel: &Path, reader: &mut R, out: &mut File) -> Result<u64, String> {
        let mut buf = [0u8; 64 * 1024];
        let mut written = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("cannot read archive entry {}: {e}", rel.display()))?;
            if n == 0 {
                break;
            }
            self.add_bytes(rel, n as u64)?;
            out.write_all(&buf[..n]).map_err(|e| format!("cannot write {}: {e}", rel.display()))?;
            written += n as u64;
        }
        Ok(written)
    }
    fn finish(mut self) -> Result<Vec<ExtractedEntry>, String> {
        // Apply directory permissions last so read-only directories do not block child extraction.
        #[cfg(unix)]
        for (dir, mode) in &self.deferred_dir_modes {
            let _ = platform::set_mode(dir, *mode);
        }
        let _ = &self.deferred_dir_modes;
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(self.entries)
    }
}

fn unix_mode_or_default(mode: Option<u32>, default: u32) -> u32 {
    match mode {
        Some(m) if m & 0o777 != 0 => m & 0o777,
        _ => default,
    }
}

#[cfg(unix)]
fn apply_file_mode(path: &Path, mode: u32) {
    let _ = platform::set_mode(path, mode);
}

#[cfg(not(unix))]
fn apply_file_mode(_path: &Path, _mode: u32) {
    // Unix permission bits in archives are ignored on Windows.
}

fn strip_dot_slash(name: &str) -> &str {
    let mut n = name;
    while let Some(rest) = n.strip_prefix("./") {
        n = rest;
    }
    n
}

/// Extract `archive_path` into `dest` (which must be empty or not exist yet).
pub fn extract_archive(archive_path: &Path, dest: &Path, format: ArchiveFormat, limits: ExtractLimits) -> Result<Vec<ExtractedEntry>, String> {
    let existed = dest.exists();
    fs::create_dir_all(dest).map_err(|e| format!("cannot create extraction folder: {e}"))?;
    let result = match format {
        ArchiveFormat::Zip => extract_zip(archive_path, dest, limits),
        ArchiveFormat::TarGz => extract_tar_gz(archive_path, dest, limits),
        ArchiveFormat::TarXz => extract_tar_xz(archive_path, dest, limits),
    };
    if result.is_err() && !existed {
        // Only remove a folder this call created; never wipe a pre-existing target on failure.
        let _ = fs::remove_dir_all(dest);
    }
    result
}

fn extract_zip(archive_path: &Path, dest: &Path, limits: ExtractLimits) -> Result<Vec<ExtractedEntry>, String> {
    let file = File::open(archive_path).map_err(|e| format!("cannot open archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| format!("invalid zip archive: {e}"))?;
    let mut ctx = ExtractCtx::new(dest, limits);
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("cannot read zip entry: {e}"))?;
        let raw_name = entry.name().to_string();
        let raw_name = strip_dot_slash(&raw_name).to_string();
        let rel = sanitize_entry_path(&raw_name)?;
        ctx.count_entry(&raw_name)?;
        let full = ctx.dest.join(&rel);
        let mode = entry.unix_mode();
        let is_dir = entry.is_dir() || raw_name.ends_with('/');
        let file_type = mode.unwrap_or(0) & 0o170000;
        let is_symlink = file_type == 0o120000;
        if is_dir {
            fs::create_dir_all(&full).map_err(|e| format!("cannot create folder {}: {e}", rel.display()))?;
            if let Some(m) = mode {
                ctx.deferred_dir_modes.push((full.clone(), (m & 0o777) | 0o700));
            }
            ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: 0, kind: "dir".into(), executable: false });
        } else if is_symlink {
            let mut target = String::new();
            entry.by_ref().take(4097).read_to_string(&mut target).map_err(|e| format!("cannot read symlink target: {e}"))?;
            if target.len() > 4096 {
                return Err(format!("symlink target too long for entry {}", rel.display()));
            }
            validate_link(&rel, &target)?;
            ExtractCtx::parent(&full)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &full).map_err(|e| format!("cannot create symlink {}: {e}", rel.display()))?;
            #[cfg(not(unix))]
            let _ = (&full, &target);
            ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: 0, kind: "symlink".into(), executable: false });
        } else {
            let size = entry.size();
            ctx.check_declared_size(&rel, size)?;
            ExtractCtx::parent(&full)?;
            let mut out = File::create(&full).map_err(|e| format!("cannot create {}: {e}", rel.display()))?;
            let written = ctx.copy_limited(&rel, &mut entry, &mut out)?;
            drop(out);
            apply_file_mode(&full, unix_mode_or_default(mode, 0o644));
            let executable = platform::is_executable(&full);
            ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: written, kind: "file".into(), executable });
        }
    }
    ctx.finish()
}

fn validate_link(rel: &Path, target: &str) -> Result<PathBuf, String> {
    // Hardlink/absolute/drive checks happen inside sanitize_link_target. For symlinks this also
    // verifies the number of ".." never goes above the extraction root.
    let resolved = sanitize_link_target(rel, target)?;
    let _ = resolved;
    Ok(PathBuf::new())
}

fn extract_tar_gz(archive_path: &Path, dest: &Path, limits: ExtractLimits) -> Result<Vec<ExtractedEntry>, String> {
    let file = File::open(archive_path).map_err(|e| format!("cannot open archive: {e}"))?;
    let gz = flate2::read::GzDecoder::new(BufReader::new(file));
    extract_tar_reader(gz, dest, limits)
}

fn extract_tar_xz(archive_path: &Path, dest: &Path, limits: ExtractLimits) -> Result<Vec<ExtractedEntry>, String> {
    let file = File::open(archive_path).map_err(|e| format!("cannot open archive: {e}"))?;
    // Decompress the xz stream into a sibling temp file while enforcing a decompressed tar ceiling
    // (tar headers + limits), then stream the tar entries with the same per-file limits.
    let tar_limit = limits.max_total_bytes.saturating_add((limits.max_files as u64).saturating_mul(4096)).saturating_add(16 * 1024 * 1024);
    let tmp_path = dest.with_extension(format!("tar-{}.tmp", crate::crypto::random_token(6)));
    let tmp = File::create(&tmp_path).map_err(|e| format!("cannot create temporary file for tar.xz: {e}"))?;
    let mut writer = LimitedWriter { inner: tmp, written: 0, limit: tar_limit };
    let mut reader = BufReader::new(file);
    let res = lzma_rs::xz_decompress(&mut reader, &mut writer);
    drop(writer);
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("invalid tar.xz archive (or decompressed stream exceeds limit): {e}"));
    }
    let tmp = File::open(&tmp_path).map_err(|e| format!("cannot reopen decompressed tar: {e}"))?;
    let result = extract_tar_reader(tmp, dest, limits);
    let _ = fs::remove_file(&tmp_path);
    result
}

struct LimitedWriter {
    inner: File,
    written: u64,
    limit: u64,
}
impl Write for LimitedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written.saturating_add(buf.len() as u64) > self.limit {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "decompressed archive exceeds size limit (zip bomb protection)"));
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
impl Seek for LimitedWriter {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn extract_tar_reader<R: Read>(reader: R, dest: &Path, limits: ExtractLimits) -> Result<Vec<ExtractedEntry>, String> {
    let mut tar = tar::Archive::new(reader);
    let mut ctx = ExtractCtx::new(dest, limits);
    let entries = tar.entries().map_err(|e| format!("invalid tar archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("invalid tar entry: {e}"))?;
        let raw_path = entry.path().map_err(|e| format!("invalid tar entry path: {e}"))?.to_string_lossy().replace('\\', "/");
        let raw_path = strip_dot_slash(&raw_path).to_string();
        let entry_type = entry.header().entry_type();
        if entry_type.is_pax_global_extensions() || entry_type.is_pax_local_extensions() || entry_type.is_gnu_longname() || entry_type.is_gnu_longlink() {
            continue;
        }
        let rel = sanitize_entry_path(&raw_path)?;
        ctx.count_entry(&raw_path)?;
        let full = ctx.dest.join(&rel);
        let mode = entry.header().mode().ok();
        match entry_type {
            tar::EntryType::Directory => {
                fs::create_dir_all(&full).map_err(|e| format!("cannot create folder {}: {e}", rel.display()))?;
                if let Some(m) = mode {
                    ctx.deferred_dir_modes.push((full.clone(), (m & 0o777) | 0o700));
                }
                ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: 0, kind: "dir".into(), executable: false });
            }
            tar::EntryType::Symlink => {
                let target = entry.link_name().map_err(|e| format!("invalid symlink target: {e}"))?.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                validate_link(&rel, &target)?;
                ExtractCtx::parent(&full)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &full).map_err(|e| format!("cannot create symlink {}: {e}", rel.display()))?;
                #[cfg(not(unix))]
                let _ = (&full, &target);
                ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: 0, kind: "symlink".into(), executable: false });
            }
            tar::EntryType::Link => {
                let target_raw = entry.link_name().map_err(|e| format!("invalid hardlink target: {e}"))?.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                // Hardlink targets are archive-root relative, not relative to the link's parent.
                let root_rel = Path::new(".");
                if target_raw.starts_with('/') || target_raw.contains("..") {
                    return Err(format!("archive hardlink {} points outside the release folder: {target_raw}", rel.display()));
                }
                let target_rel = sanitize_entry_path(&target_raw)?;
                let _ = root_rel;
                let target_full = ctx.dest.join(&target_rel);
                if !target_full.exists() {
                    return Err(format!("archive hardlink {} refers to missing entry {}", rel.display(), target_rel.display()));
                }
                ExtractCtx::parent(&full)?;
                fs::hard_link(&target_full, &full).map_err(|e| format!("cannot create hardlink {}: {e}", rel.display()))?;
                ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: 0, kind: "file".into(), executable: platform::is_executable(&full) });
            }
            tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse => {
                let size = entry.header().size().unwrap_or(0);
                ctx.check_declared_size(&rel, size)?;
                ExtractCtx::parent(&full)?;
                let mut out = File::create(&full).map_err(|e| format!("cannot create {}: {e}", rel.display()))?;
                let written = ctx.copy_limited(&rel, &mut entry, &mut out)?;
                drop(out);
                apply_file_mode(&full, unix_mode_or_default(mode, 0o644));
                let executable = platform::is_executable(&full);
                ctx.entries.push(ExtractedEntry { path: rel.to_string_lossy().replace('\\', "/"), size: written, kind: "file".into(), executable });
            }
            _ => {
                // FIFOs, devices and other special entries are skipped (never created).
            }
        }
    }
    ctx.finish()
}

fn looks_executable(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else { return false };
    let mut magic = [0u8; 4];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    magic == [0x7f, b'E', b'L', b'F']
        || magic == [0xfe, 0xed, 0xfa, 0xce]
        || magic == [0xfe, 0xed, 0xfa, 0xcf]
        || magic == [0xce, 0xfa, 0xed, 0xfe]
        || magic == [0xcf, 0xfa, 0xed, 0xfe]
        || (magic[0] == b'M' && magic[1] == b'Z')
        || magic == [0xca, 0xfe, 0xba, 0xbe]
}

pub struct InspectedArchive {
    pub files: Vec<ArchiveFile>,
    pub executables: Vec<ExecutableInfo>,
    pub suggested_entrypoint: Option<String>,
    pub entries: Vec<ExtractedEntry>,
}

/// Inspect an already-extracted archive directory: classify files and find executables.
pub fn inspect_extracted(entries: Vec<ExtractedEntry>, root: &Path) -> InspectedArchive {
    let mut files = Vec::new();
    let mut executables = Vec::new();
    for e in &entries {
        files.push(ArchiveFile { path: e.path.clone(), size: e.size, kind: e.kind.clone(), executable: e.executable });
        if e.kind == "file" {
            let full = root.join(&e.path);
            if looks_executable(&full) {
                if let Ok(chk) = exec_check::inspect_file(&full) {
                    executables.push(ExecutableInfo {
                        path: e.path.clone(),
                        format: chk.format,
                        arch: chk.arch,
                        compatible: chk.compatible,
                        recommended: chk.compatible,
                        warning: chk.warning,
                    });
                }
            }
        }
    }
    // Prefer compatible executables; among those prefer an executable bit and shallower paths.
    let suggested = executables
        .iter()
        .enumerate()
        .filter(|(_, e)| e.compatible)
        .min_by_key(|(_, e)| {
            let depth = e.path.matches('/').count();
            let has_bit = entries.iter().find(|x| x.path == e.path).map(|x| x.executable).unwrap_or(false);
            (if has_bit { 0 } else { 1 }, depth, e.path.clone())
        })
        .map(|(_, e)| e.path.clone())
        .or_else(|| executables.first().map(|e| e.path.clone()));
    InspectedArchive { files, executables, suggested_entrypoint: suggested, entries }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ExtractLimits {
        ExtractLimits { max_total_bytes: 1024 * 1024, max_files: 100 }
    }

    fn tempdir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("kriel-archive-{tag}-{}-{}", std::process::id(), crate::crypto::random_token(5)));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
        let f = File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        for (name, data, mode) in entries {
            let mut opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            if let Some(m) = mode {
                opts = opts.unix_permissions(*m).unix_permissions(*m);
            }
            if name.ends_with('/') {
                w.add_directory(*name, opts).unwrap();
            } else {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap();
    }

    #[test]
    fn sanitizes_paths() {
        assert!(sanitize_entry_path("../evil").is_err());
        assert!(sanitize_entry_path("a/../../evil").is_err());
        assert!(sanitize_entry_path("/etc/passwd").is_err());
        assert!(sanitize_entry_path("..\\evil").is_err());
        assert!(sanitize_entry_path("C:\\evil").is_err());
        assert!(sanitize_entry_path("a/./b").is_ok());
        assert_eq!(sanitize_entry_path("a/./b").unwrap(), PathBuf::from("a/b"));
    }

    #[test]
    fn rejects_link_escape() {
        assert!(sanitize_link_target(Path::new("bin/link"), "../../etc/passwd").is_err());
        assert!(sanitize_link_target(Path::new("link"), "/etc/passwd").is_err());
        assert!(sanitize_link_target(Path::new("link"), "C:\\Windows").is_err());
        assert!(sanitize_link_target(Path::new("a/link"), "../b/file").is_ok());
    }

    #[test]
    fn extracts_zip_and_preserves_exec_bit() {
        let dir = tempdir("zip");
        let arc = dir.join("app.zip");
        make_zip(&arc, &[("bin/app", b"#!/bin/sh\necho hi\n", Some(0o755)), ("README.md", b"hello", Some(0o644)), ("bin/", b"", Some(0o755))]);
        let out = dir.join("out");
        let entries = extract_archive(&arc, &out, ArchiveFormat::Zip, limits()).unwrap();
        assert_eq!(fs::read(out.join("README.md")).unwrap(), b"hello");
        assert!(out.join("bin/app").is_file());
        #[cfg(unix)]
        {
            assert!(platform::is_executable(&out.join("bin/app")));
            assert!(!platform::is_executable(&out.join("README.md")));
        }
        assert!(entries.iter().any(|e| e.path == "bin/app" && e.executable));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_zip_traversal_and_leaves_nothing() {
        let dir = tempdir("traversal");
        let arc = dir.join("evil.zip");
        make_zip(&arc, &[("ok.txt", b"ok", Some(0o644)), ("../../escape.txt", b"pwn", Some(0o644))]);
        let out = dir.join("out");
        let err = extract_archive(&arc, &out, ArchiveFormat::Zip, limits()).unwrap_err();
        assert!(err.contains("escapes") || err.contains("traversal"), "{err}");
        assert!(!out.exists());
        assert!(!dir.parent().unwrap().join("escape.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_zip_bomb_by_size_and_count() {
        let dir = tempdir("bomb");
        let arc = dir.join("bomb.zip");
        let big = vec![b'a'; 200 * 1024];
        make_zip(&arc, &[("a.bin", &big, Some(0o644)), ("b.bin", &big, Some(0o644))]);
        let out = dir.join("out");
        let lim = ExtractLimits { max_total_bytes: 250 * 1024, max_files: 100 };
        let err = extract_archive(&arc, &out, ArchiveFormat::Zip, lim).unwrap_err();
        assert!(err.contains("expands to more than"), "{err}");
        assert!(!out.exists());
        let lim2 = ExtractLimits { max_total_bytes: 10 * 1024 * 1024, max_files: 1 };
        let err2 = extract_archive(&arc, &out, ArchiveFormat::Zip, lim2).unwrap_err();
        assert!(err2.contains("more than 1 entries"), "{err2}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_escaping_symlink_in_tar_gz() {
        let dir = tempdir("symlink");
        let arc = dir.join("evil.tar.gz");
        {
            let f = File::create(&arc).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            builder.append_link(&mut header, "link", "../../etc/passwd").unwrap();
            let data = b"hello";
            let mut h2 = tar::Header::new_gnu();
            h2.set_size(data.len() as u64);
            h2.set_mode(0o644);
            h2.set_entry_type(tar::EntryType::Regular);
            h2.set_cksum();
            builder.append_data(&mut h2, "file.txt", &data[..]).unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let out = dir.join("out");
        let err = extract_archive(&arc, &out, ArchiveFormat::TarGz, limits()).unwrap_err();
        assert!(err.contains("outside the release folder"), "{err}");
        assert!(!out.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn extracts_tar_gz_and_tar_xz() {
        let dir = tempdir("tar");
        let tar_bytes = {
            let mut b = Vec::new();
            {
                let mut builder = tar::Builder::new(&mut b);
                let data = b"#!/bin/sh\necho ok\n";
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(0o755);
                h.set_entry_type(tar::EntryType::Regular);
                h.set_cksum();
                builder.append_data(&mut h, "run.sh", &data[..]).unwrap();
            }
            b
        };
        let gz_path = dir.join("a.tar.gz");
        {
            let mut enc = flate2::write::GzEncoder::new(File::create(&gz_path).unwrap(), flate2::Compression::fast());
            enc.write_all(&tar_bytes).unwrap();
            enc.finish().unwrap();
        }
        let out_gz = dir.join("out_gz");
        extract_archive(&gz_path, &out_gz, ArchiveFormat::TarGz, limits()).unwrap();
        assert_eq!(fs::read(out_gz.join("run.sh")).unwrap(), b"#!/bin/sh\necho ok\n");

        let xz_path = dir.join("a.tar.xz");
        {
            let mut input = io::Cursor::new(&tar_bytes);
            let mut out = File::create(&xz_path).unwrap();
            lzma_rs::xz_compress(&mut input, &mut out).unwrap();
        }
        let out_xz = dir.join("out_xz");
        let entries = extract_archive(&xz_path, &out_xz, ArchiveFormat::TarXz, limits()).unwrap();
        assert!(entries.iter().any(|e| e.path == "run.sh"));
        assert_eq!(fs::read(out_xz.join("run.sh")).unwrap(), b"#!/bin/sh\necho ok\n");
        fs::remove_dir_all(&dir).unwrap();
    }
}
