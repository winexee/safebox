//! Controlled quarantine export (sandbox -> host) using fd-relative `openat`/`unlinkat`
//! with strict `O_NOFOLLOW`, `fstat` validation, hardlink/special-file rejection, quotas,
//! and guaranteed non-exec (`0600`) output files.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};

use crate::sys;

pub const MAX_QUARANTINE_FILE_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
pub const MAX_QUARANTINE_TOTAL_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
pub const MAX_QUARANTINE_FILES: usize = 200;
pub const MAX_QUARANTINE_DEPTH: usize = 8;

const COPY_BUF_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuarantineQuotas {
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
    pub max_depth: usize,
}

impl Default for QuarantineQuotas {
    fn default() -> Self {
        Self {
            max_file_bytes: MAX_QUARANTINE_FILE_BYTES,
            max_total_bytes: MAX_QUARANTINE_TOTAL_BYTES,
            max_files: MAX_QUARANTINE_FILES,
            max_depth: MAX_QUARANTINE_DEPTH,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct QuarantineRejections {
    pub symlink: usize,
    pub hardlink: usize,
    pub special_file: usize,
    pub eacces: usize,
    pub size_limit: usize,
    pub file_limit: usize,
    pub depth_limit: usize,
    pub invalid_name: usize,
    pub other_error: usize,
}

impl QuarantineRejections {
    pub fn total(&self) -> usize {
        self.symlink
            + self.hardlink
            + self.special_file
            + self.eacces
            + self.size_limit
            + self.file_limit
            + self.depth_limit
            + self.invalid_name
            + self.other_error
    }

    pub fn summary_str(&self) -> String {
        let mut parts = Vec::new();
        if self.symlink > 0 {
            parts.push(format!("symlink={}", self.symlink));
        }
        if self.hardlink > 0 {
            parts.push(format!("hardlink={}", self.hardlink));
        }
        if self.special_file > 0 {
            parts.push(format!("özel={}", self.special_file));
        }
        if self.eacces > 0 {
            parts.push(format!("eacces={}", self.eacces));
        }
        if self.size_limit > 0 {
            parts.push(format!("boyut={}", self.size_limit));
        }
        if self.file_limit > 0 {
            parts.push(format!("adet={}", self.file_limit));
        }
        if self.depth_limit > 0 {
            parts.push(format!("derinlik={}", self.depth_limit));
        }
        if self.invalid_name > 0 {
            parts.push(format!("geçersiz_ad={}", self.invalid_name));
        }
        if self.other_error > 0 {
            parts.push(format!("hata={}", self.other_error));
        }
        parts.join(", ")
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct QuarantineSummary {
    pub exported_files: usize,
    pub exported_bytes: u64,
    pub destination_dir: Option<PathBuf>,
    pub rejections: QuarantineRejections,
    pub cleanup_warnings: usize,
}

/// Validates a single path component (no empty, `.`, `..`, `/`, NUL, or ASCII control chars).
pub fn is_safe_entry_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.len() > 255 {
        return false;
    }
    !bytes
        .iter()
        .any(|&b| b == b'/' || b == 0 || b < 0x20 || b == 0x7f)
}

fn generate_short_hex_id() -> String {
    let mut buf = [0u8; 3];
    if let Ok(mut f) = File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            return format!("{:02x}{:02x}{:02x}", buf[0], buf[1], buf[2]);
        }
    }
    format!("{:06x}", std::process::id() & 0xff_ffff)
}

/// Prepares a clean, `0700` host-owned staging directory for a new sandbox session.
pub fn prepare_quarantine_staging_dir(staging_dir: &Path) -> Result<(), String> {
    cleanup_quarantine_staging_dir(staging_dir);
    sys::ensure_secure_dir(staging_dir)
        .map_err(|e| format!("Karantina geçici dizini hazırlanamadı: {e}"))
}

/// Safely removes all contents of `staging_dir` and the directory itself using
/// `openat` + `O_DIRECTORY | O_NOFOLLOW` + `unlinkat` (never follows symlinks).
/// Returns the number of entries that could not be removed (e.g. subuid-owned leftovers).
pub fn cleanup_quarantine_staging_dir(staging_dir: &Path) -> usize {
    let mut warnings = 0usize;
    let flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    let dir_file = match sys::openat_file(sys::AT_FDCWD, staging_dir.as_os_str(), flags, 0) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return 0,
        Err(_) => return 1,
    };
    let Ok(meta) = dir_file.metadata() else {
        return 1;
    };
    if !meta.is_dir() || meta.uid() != sys::current_euid() {
        return 1;
    }
    warnings += clear_dir_fd_recursive(dir_file.as_raw_fd(), 0, MAX_QUARANTINE_DEPTH + 4);
    drop(dir_file);
    if let Some(parent) = staging_dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Some(name) = staging_dir.file_name() {
            if let Ok(parent_fd) = sys::openat_file(sys::AT_FDCWD, parent.as_os_str(), flags, 0) {
                if sys::unlinkat_entry(parent_fd.as_raw_fd(), name, sys::AT_REMOVEDIR).is_err() {
                    warnings += 1;
                }
            }
        }
    }
    warnings
}

fn clear_dir_fd_recursive(dir_fd: RawFd, depth: usize, max_depth: usize) -> usize {
    let mut warnings = 0usize;
    let _ = sys::fchmod_fd(dir_fd, 0o700);
    let entries = match sys::list_dir_entries_fd(dir_fd) {
        Ok(e) => e,
        Err(_) => return 1,
    };
    let dir_flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    for name in entries {
        if sys::unlinkat_entry(dir_fd, &name, 0).is_ok() {
            continue;
        }
        if depth < max_depth {
            if let Ok(child_dir) = sys::openat_file(dir_fd, &name, dir_flags, 0) {
                warnings += clear_dir_fd_recursive(child_dir.as_raw_fd(), depth + 1, max_depth);
                drop(child_dir);
                if sys::unlinkat_entry(dir_fd, &name, sys::AT_REMOVEDIR).is_err() {
                    warnings += 1;
                }
                continue;
            }
        }
        if sys::unlinkat_entry(dir_fd, &name, sys::AT_REMOVEDIR).is_err() {
            warnings += 1;
        }
    }
    warnings
}

fn open_verified_dest_root(dest_root: &Path) -> Result<File, String> {
    sys::ensure_secure_dir(dest_root).map_err(|e| {
        format!(
            "Hedef karantina dizini güvenli değil ({}): {e}",
            dest_root.display()
        )
    })?;
    let flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    let dir = sys::openat_file(sys::AT_FDCWD, dest_root.as_os_str(), flags, 0).map_err(|e| {
        format!(
            "Hedef karantina dizini açılamadı ({}): {e}",
            dest_root.display()
        )
    })?;
    let meta = dir
        .metadata()
        .map_err(|e| format!("Hedef karantina dizini incelenemedi: {e}"))?;
    if !meta.is_dir() || meta.uid() != sys::current_euid() {
        return Err(format!(
            "Hedef karantina dizini sahiplik/tür doğrulaması başarısız: {}",
            dest_root.display()
        ));
    }
    Ok(dir)
}

struct ExportContext<'a> {
    quotas: QuarantineQuotas,
    dest_root_path: &'a Path,
    dest_root_fd: Option<File>,
    session_dir_fd: Option<File>,
    session_dir_path: Option<PathBuf>,
    summary: QuarantineSummary,
    euid: u32,
}

impl<'a> ExportContext<'a> {
    fn ensure_session_dir(&mut self) -> Result<RawFd, String> {
        if let Some(ref f) = self.session_dir_fd {
            return Ok(f.as_raw_fd());
        }
        let root_fd = match self.dest_root_fd {
            Some(ref f) => f.as_raw_fd(),
            None => {
                let opened = open_verified_dest_root(self.dest_root_path)?;
                let raw = opened.as_raw_fd();
                self.dest_root_fd = Some(opened);
                raw
            }
        };
        let ts = sys::formatted_utc_timestamp_compact();
        let dir_flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
        for _ in 0..8 {
            let folder_name = format!("{ts}-{}", generate_short_hex_id());
            match sys::mkdirat_dir(root_fd, OsStr::new(&folder_name), 0o700) {
                Ok(()) => {
                    let opened = sys::openat_file(root_fd, OsStr::new(&folder_name), dir_flags, 0)
                        .map_err(|e| format!("Karantina oturum dizini açılamadı: {e}"))?;
                    let meta = opened
                        .metadata()
                        .map_err(|e| format!("Karantina oturum dizini doğrulanamadı: {e}"))?;
                    if !meta.is_dir() || meta.uid() != self.euid {
                        return Err("Karantina oturum dizini sahiplik doğrulaması başarısız".into());
                    }
                    let raw = opened.as_raw_fd();
                    let full_path = self.dest_root_path.join(&folder_name);
                    self.summary.destination_dir = Some(full_path.clone());
                    self.session_dir_path = Some(full_path);
                    self.session_dir_fd = Some(opened);
                    return Ok(raw);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!("Karantina oturum dizini oluşturulamadı: {err}"));
                }
            }
        }
        Err("Karantina oturum dizini için benzersiz ad oluşturulamadı".into())
    }
}

fn export_dir_recursive(
    ctx: &mut ExportContext<'_>,
    src_dir_fd: RawFd,
    dst_parent_fd: Option<RawFd>,
    rel_dirs: &[std::ffi::OsString],
    depth: usize,
) -> Result<(), String> {
    let entries = match sys::list_dir_entries_fd(src_dir_fd) {
        Ok(mut list) => {
            list.sort();
            list
        }
        Err(err) => {
            if err.raw_os_error() == Some(13) {
                ctx.summary.rejections.eacces += 1;
            } else {
                ctx.summary.rejections.other_error += 1;
            }
            return Ok(());
        }
    };

    let dir_flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    let file_flags = sys::O_RDONLY | sys::O_NOFOLLOW | sys::O_NONBLOCK | sys::O_CLOEXEC;
    let mut current_dst_fd = dst_parent_fd;

    for name in entries {
        if !is_safe_entry_name(&name) {
            ctx.summary.rejections.invalid_name += 1;
            continue;
        }

        // First attempt fd-relative directory open with O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC.
        match sys::openat_file(src_dir_fd, &name, dir_flags, 0) {
            Ok(child_dir) => {
                let Ok(meta) = child_dir.metadata() else {
                    ctx.summary.rejections.other_error += 1;
                    continue;
                };
                if !meta.is_dir() {
                    ctx.summary.rejections.special_file += 1;
                    continue;
                }
                if depth >= ctx.quotas.max_depth {
                    ctx.summary.rejections.depth_limit += 1;
                    continue;
                }
                let mut next_rel = rel_dirs.to_vec();
                next_rel.push(name);
                export_dir_recursive(ctx, child_dir.as_raw_fd(), None, &next_rel, depth + 1)?;
                continue;
            }
            Err(err) => match err.raw_os_error() {
                Some(20) => {
                    // ENOTDIR: proceed to open as regular file below.
                }
                Some(40) => {
                    // ELOOP: symlink!
                    ctx.summary.rejections.symlink += 1;
                    continue;
                }
                Some(13) | Some(1) => {
                    // EACCES / EPERM (e.g. subuid-owned directory under Multi-UID)
                    ctx.summary.rejections.eacces += 1;
                    continue;
                }
                Some(2) => {
                    // ENOENT: vanished
                    continue;
                }
                _ => {
                    // Fall through to file open to classify special files cleanly.
                }
            },
        }

        let mut src_file = match sys::openat_file(src_dir_fd, &name, file_flags, 0) {
            Ok(f) => f,
            Err(err) => {
                match err.raw_os_error() {
                    Some(40) => ctx.summary.rejections.symlink += 1,
                    Some(13) | Some(1) => ctx.summary.rejections.eacces += 1,
                    Some(6) | Some(19) | Some(22) => ctx.summary.rejections.special_file += 1,
                    Some(2) => {}
                    _ => ctx.summary.rejections.other_error += 1,
                }
                continue;
            }
        };

        let meta = match src_file.metadata() {
            Ok(m) => m,
            Err(_) => {
                ctx.summary.rejections.other_error += 1;
                continue;
            }
        };
        if !meta.is_file() {
            ctx.summary.rejections.special_file += 1;
            continue;
        }
        if meta.nlink() > 1 {
            ctx.summary.rejections.hardlink += 1;
            continue;
        }
        if ctx.summary.exported_files >= ctx.quotas.max_files {
            ctx.summary.rejections.file_limit += 1;
            continue;
        }
        let declared_len = meta.len();
        if declared_len > ctx.quotas.max_file_bytes
            || ctx.summary.exported_bytes.saturating_add(declared_len) > ctx.quotas.max_total_bytes
        {
            ctx.summary.rejections.size_limit += 1;
            continue;
        }

        // Lazily materialize destination session dir & intermediate subdirectories only when a valid file is ready.
        let target_dir_fd = if let Some(fd) = current_dst_fd {
            fd
        } else {
            let root_session_fd = ctx.ensure_session_dir()?;
            let mut held_dirs: Vec<File> = Vec::new();
            let mut cur_fd = root_session_fd;
            for component in rel_dirs {
                match sys::mkdirat_dir(cur_fd, component, 0o700) {
                    Ok(()) => {}
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(err) => {
                        return Err(format!("Karantina alt dizini oluşturulamadı: {err}"));
                    }
                }
                let next_dir = sys::openat_file(cur_fd, component, dir_flags, 0)
                    .map_err(|e| format!("Karantina alt dizini açılamadı: {e}"))?;
                let dmeta = next_dir
                    .metadata()
                    .map_err(|e| format!("Karantina alt dizini doğrulanamadı: {e}"))?;
                if !dmeta.is_dir() || dmeta.uid() != ctx.euid {
                    return Err("Karantina alt dizini sahiplik doğrulaması başarısız".into());
                }
                cur_fd = next_dir.as_raw_fd();
                held_dirs.push(next_dir);
            }
            // Copy file while `held_dirs` keeps `cur_fd` alive.
            copy_verified_file(ctx, &mut src_file, cur_fd, &name)?;
            drop(held_dirs);
            continue;
        };
        current_dst_fd = Some(target_dir_fd);
        copy_verified_file(ctx, &mut src_file, target_dir_fd, &name)?;
    }

    Ok(())
}

fn copy_verified_file(
    ctx: &mut ExportContext<'_>,
    src_file: &mut File,
    dst_dir_fd: RawFd,
    name: &OsStr,
) -> Result<(), String> {
    let dst_flags = sys::O_WRONLY | sys::O_CREAT | sys::O_EXCL | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    let mut dst_file = match sys::openat_file(dst_dir_fd, name, dst_flags, 0o600) {
        Ok(f) => f,
        Err(err) => {
            if err.raw_os_error() == Some(40) {
                ctx.summary.rejections.symlink += 1;
            } else {
                ctx.summary.rejections.other_error += 1;
            }
            return Ok(());
        }
    };

    let dst_meta = match dst_file.metadata() {
        Ok(m) => m,
        Err(_) => {
            drop(dst_file);
            let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
            ctx.summary.rejections.other_error += 1;
            return Ok(());
        }
    };
    if !dst_meta.is_file() || dst_meta.uid() != ctx.euid {
        drop(dst_file);
        let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
        return Err("Hedef karantina dosyası sahiplik/tür doğrulaması başarısız".into());
    }
    if sys::fchmod_fd(dst_file.as_raw_fd(), 0o600).is_err() {
        drop(dst_file);
        let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
        ctx.summary.rejections.other_error += 1;
        return Ok(());
    }

    let mut buf = [0u8; COPY_BUF_SIZE];
    let mut file_written: u64 = 0;
    loop {
        let n = match src_file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                drop(dst_file);
                let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
                if err.raw_os_error() == Some(13) {
                    ctx.summary.rejections.eacces += 1;
                } else {
                    ctx.summary.rejections.other_error += 1;
                }
                return Ok(());
            }
        };
        let chunk_len = n as u64;
        if file_written.saturating_add(chunk_len) > ctx.quotas.max_file_bytes
            || ctx
                .summary
                .exported_bytes
                .saturating_add(file_written)
                .saturating_add(chunk_len)
                > ctx.quotas.max_total_bytes
        {
            drop(dst_file);
            let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
            ctx.summary.rejections.size_limit += 1;
            return Ok(());
        }
        if dst_file.write_all(&buf[..n]).is_err() {
            drop(dst_file);
            let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
            ctx.summary.rejections.other_error += 1;
            return Ok(());
        }
        file_written = file_written.saturating_add(chunk_len);
    }

    if dst_file.sync_all().is_err() {
        drop(dst_file);
        let _ = sys::unlinkat_entry(dst_dir_fd, name, 0);
        ctx.summary.rejections.other_error += 1;
        return Ok(());
    }

    ctx.summary.exported_files += 1;
    ctx.summary.exported_bytes = ctx.summary.exported_bytes.saturating_add(file_written);
    Ok(())
}

/// Exports verified regular files from `staging_dir` into `dest_root/<UTC-id>/`
/// with `0600` (non-exec) permissions and always cleans up `staging_dir` afterwards.
pub fn export_quarantine_with_quotas(
    staging_dir: &Path,
    dest_root: &Path,
    quotas: QuarantineQuotas,
) -> Result<QuarantineSummary, String> {
    let dir_flags = sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC;
    let staging_fd = match sys::openat_file(sys::AT_FDCWD, staging_dir.as_os_str(), dir_flags, 0) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(QuarantineSummary::default());
        }
        Err(err) => {
            let _ = cleanup_quarantine_staging_dir(staging_dir);
            return Err(format!(
                "Karantina geçici dizini açılamadı ({}): {err}",
                staging_dir.display()
            ));
        }
    };

    let euid = sys::current_euid();
    let st_meta = match staging_fd.metadata() {
        Ok(m) => m,
        Err(err) => {
            drop(staging_fd);
            let _ = cleanup_quarantine_staging_dir(staging_dir);
            return Err(format!("Karantina geçici dizini incelenemedi: {err}"));
        }
    };
    if !st_meta.is_dir() || st_meta.uid() != euid {
        drop(staging_fd);
        let _ = cleanup_quarantine_staging_dir(staging_dir);
        return Err("Karantina geçici dizini sahiplik/tür doğrulaması başarısız".into());
    }

    let mut ctx = ExportContext {
        quotas,
        dest_root_path: dest_root,
        dest_root_fd: None,
        session_dir_fd: None,
        session_dir_path: None,
        summary: QuarantineSummary::default(),
        euid,
    };

    let export_result = export_dir_recursive(&mut ctx, staging_fd.as_raw_fd(), None, &[], 0);
    drop(staging_fd);
    drop(ctx.session_dir_fd);
    drop(ctx.dest_root_fd);

    let cleanup_warnings = cleanup_quarantine_staging_dir(staging_dir);
    ctx.summary.cleanup_warnings = cleanup_warnings;

    export_result?;
    Ok(ctx.summary)
}

pub fn export_quarantine(
    staging_dir: &Path,
    dest_root: &Path,
) -> Result<QuarantineSummary, String> {
    export_quarantine_with_quotas(staging_dir, dest_root, QuarantineQuotas::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process;

    #[test]
    fn quarantine_exports_regular_files_as_0600_and_cleans_staging() {
        let tmp = std::env::temp_dir().join(format!("safebox_quar_ok_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let staging = tmp.join("staging");
        let dest = tmp.join("SafeBox-Karantina");
        prepare_quarantine_staging_dir(&staging).unwrap();

        // Create an executable script inside staging — must become 0600 (no exec bit) in quarantine.
        let script = staging.join("run.sh");
        fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        fs::create_dir_all(staging.join("sub")).unwrap();
        fs::write(staging.join("sub/report.txt"), b"hello safebox").unwrap();

        let summary = export_quarantine(&staging, &dest).unwrap();
        assert_eq!(summary.exported_files, 2);
        assert_eq!(summary.rejections.total(), 0);
        assert!(!staging.exists(), "staging dir must be cleaned up");

        let out_dir = summary.destination_dir.expect("destination_dir set");
        assert!(out_dir.starts_with(&dest));
        let exported_script = out_dir.join("run.sh");
        assert_eq!(
            fs::symlink_metadata(&exported_script)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );
        assert_eq!(
            fs::read(out_dir.join("sub/report.txt")).unwrap(),
            b"hello safebox"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn quarantine_rejects_symlinks_hardlinks_fifos_and_bad_names() {
        let tmp = std::env::temp_dir().join(format!("safebox_quar_rej_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let staging = tmp.join("staging");
        let dest = tmp.join("SafeBox-Karantina");
        prepare_quarantine_staging_dir(&staging).unwrap();

        // 1. Valid file
        fs::write(staging.join("good.txt"), b"ok").unwrap();

        // 2. Symlink to host file
        let victim = tmp.join("host_secret.txt");
        fs::write(&victim, b"secret").unwrap();
        symlink(&victim, staging.join("link.txt")).unwrap();

        // 3. Hardlink (st_nlink > 1)
        let hl_a = staging.join("hl_a.txt");
        let hl_b = staging.join("hl_b.txt");
        fs::write(&hl_a, b"hardlinked").unwrap();
        fs::hard_link(&hl_a, &hl_b).unwrap();

        // 4. FIFO
        let fifo = staging.join("pipe.fifo");
        let st = process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());

        // 5. Name validation unit checks (including .., /, NUL, control chars)
        assert!(!is_safe_entry_name(OsStr::new("..")));
        assert!(!is_safe_entry_name(OsStr::new(".")));
        assert!(!is_safe_entry_name(OsStr::new("a/b")));
        assert!(!is_safe_entry_name(OsStr::new("bad\nname")));
        assert!(is_safe_entry_name(OsStr::new("valid-file_1.txt")));

        let summary = export_quarantine(&staging, &dest).unwrap();
        assert_eq!(summary.exported_files, 1);
        assert_eq!(summary.rejections.symlink, 1);
        assert_eq!(summary.rejections.hardlink, 2);
        assert_eq!(summary.rejections.special_file, 1);
        assert!(!staging.exists());

        let out_dir = summary.destination_dir.unwrap();
        assert!(out_dir.join("good.txt").is_file());
        assert!(!out_dir.join("link.txt").exists());
        assert!(!out_dir.join("hl_a.txt").exists());
        assert!(!out_dir.join("pipe.fifo").exists());
        assert_eq!(fs::read(&victim).unwrap(), b"secret");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn quarantine_enforces_size_total_count_and_depth_quotas() {
        let tmp = std::env::temp_dir().join(format!("safebox_quar_quota_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let staging = tmp.join("staging");
        let dest = tmp.join("SafeBox-Karantina");
        prepare_quarantine_staging_dir(&staging).unwrap();

        // File exceeding single-file quota (10 bytes)
        fs::write(staging.join("01_too_big.bin"), b"0123456789ABCDEF").unwrap();
        // Two valid 6-byte files (total 12 <= 15)
        fs::write(staging.join("02_ok1.txt"), b"123456").unwrap();
        fs::write(staging.join("03_ok2.txt"), b"abcdef").unwrap();
        // Third 6-byte file exceeds total quota (12 + 6 > 15) while file_count (2 < 3) still has room
        fs::write(staging.join("04_over_total.txt"), b"ghijkl").unwrap();
        // Fourth 1-byte file fits total (13 <= 15) and hits max_files=3
        fs::write(staging.join("05_ok3.txt"), b"x").unwrap();
        // Fifth 1-byte file exceeds max_files (3)
        fs::write(staging.join("06_over_count.txt"), b"y").unwrap();
        // Nested dir exceeding max_depth (1)
        fs::create_dir_all(staging.join("d1/d2")).unwrap();
        fs::write(staging.join("d1/d2/deep.txt"), b"z").unwrap();

        let quotas = QuarantineQuotas {
            max_file_bytes: 10,
            max_total_bytes: 15,
            max_files: 3,
            max_depth: 1,
        };
        let summary = export_quarantine_with_quotas(&staging, &dest, quotas).unwrap();
        assert_eq!(summary.exported_files, 3);
        assert_eq!(summary.exported_bytes, 13);
        assert_eq!(summary.rejections.size_limit, 2);
        assert_eq!(summary.rejections.file_limit, 1);
        assert_eq!(summary.rejections.depth_limit, 1);
        assert!(!staging.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn quarantine_rejects_symlinked_destination_root_and_handles_eacces() {
        let tmp = std::env::temp_dir().join(format!("safebox_quar_symdest_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let staging = tmp.join("staging");
        let victim_dir = tmp.join("victim_dir");
        fs::create_dir_all(&victim_dir).unwrap();
        let sym_dest = tmp.join("SafeBox-Karantina");
        symlink(&victim_dir, &sym_dest).unwrap();

        prepare_quarantine_staging_dir(&staging).unwrap();
        fs::write(staging.join("payload.txt"), b"data").unwrap();
        let err = export_quarantine(&staging, &sym_dest).unwrap_err();
        assert!(err.contains("güvenli değil"), "err={err}");
        assert!(!staging.exists(), "staging must still be cleaned on error");
        assert!(fs::read_dir(&victim_dir).unwrap().next().is_none());

        // Test EACCES (unreadable 0000 file when running as non-root)
        if sys::current_euid() != 0 {
            let real_dest = tmp.join("Real-Karantina");
            prepare_quarantine_staging_dir(&staging).unwrap();
            let locked = staging.join("unreadable.txt");
            fs::write(&locked, b"locked").unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            fs::write(staging.join("readable.txt"), b"ok").unwrap();

            let summary = export_quarantine(&staging, &real_dest).unwrap();
            assert_eq!(summary.exported_files, 1);
            assert_eq!(summary.rejections.eacces, 1);
            assert!(!staging.exists());

            // Test chmod 0000 subdirectory inside staging: must not panic/crash,
            // records EACCES rejection and cleanup warning cleanly.
            let real_dest2 = tmp.join("Real-Karantina-2");
            prepare_quarantine_staging_dir(&staging).unwrap();
            let locked_dir = staging.join("locked_sub");
            fs::create_dir_all(&locked_dir).unwrap();
            fs::write(locked_dir.join("inside.txt"), b"secret").unwrap();
            fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
            fs::write(staging.join("ok.txt"), b"ok2").unwrap();

            let summary2 = export_quarantine(&staging, &real_dest2).unwrap();
            assert_eq!(summary2.exported_files, 1);
            assert_eq!(summary2.rejections.eacces, 1);
            assert!(
                summary2.cleanup_warnings >= 1,
                "expected cleanup warning for 0000 subdir"
            );
            // Restore permissions so temp test dir can be removed cleanly
            let _ = fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o700));
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
