//! RootFS Management Center backend: inspection, integrity verification,
//! safe unused-cache cleanup, atomic replacement, and rollback.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::config::{
    find_bundled_squashfs, is_squashfs_image, resolve_default_share_dir, validate_rootfs_dir,
    RootfsAction, RuntimePaths, DEFAULT_ROOTFS, VERSION,
};
use crate::quarantine;
use crate::sys;
use crate::telemetry::extract_json_u32;

const CACHE_DIR_NAMES: &[&str] = &[
    "rootfs-extracted",
    ".rootfs-extracted.tmp",
    "overlay-session",
    "mock_proc",
    "mock_sys",
    "mock_etc",
];

const CORE_COMPONENTS: &[(&str, &str)] = &[
    ("bash", "bin/bash"),
    ("xfce4-session", "usr/bin/xfce4-session"),
    ("openbox", "usr/bin/openbox"),
    ("dbus-daemon", "usr/bin/dbus-daemon"),
    ("thunar", "usr/bin/thunar"),
    ("xfce4-terminal", "usr/bin/xfce4-terminal"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootfsInspection {
    pub kind: String,
    pub path: PathBuf,
    pub version: String,
    pub healthy: bool,
    pub issues: Vec<String>,
    pub rootfs_bytes: u64,
    pub cache_bytes: u64,
    pub components_present: Vec<String>,
    pub components_missing: Vec<String>,
    pub package_count: Option<usize>,
    pub backup_available: bool,
    pub backup_path: Option<PathBuf>,
    pub session_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheCleanResult {
    pub removed_items: usize,
    pub freed_bytes: u64,
}

fn json_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// Returns `true` if a SafeBox session appears active (held session lock or live state PID).
pub fn is_session_active(paths: &RuntimePaths) -> bool {
    use std::os::unix::fs::MetadataExt;

    if fs::symlink_metadata(&paths.lock_file)
        .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.uid() == sys::current_euid())
    {
        if let Ok(lock_probe) = sys::open_secure_lock_file(&paths.lock_file) {
            if matches!(sys::try_flock_exclusive(&lock_probe), Ok(false)) {
                return true;
            }
        }
    }
    if let Ok(Some(state_raw)) = sys::read_secure_to_string_if_exists(&paths.state_json) {
        for key in ["core_pid", "xephyr_pid"] {
            if let Some(pid) = extract_json_u32(&state_raw, key) {
                if pid > 0 && Path::new("/proc").join(pid.to_string()).is_dir() {
                    return true;
                }
            }
        }
    }
    if let Ok(Some(bwrap_raw)) = sys::read_secure_to_string_if_exists(&paths.bwrap_json) {
        if let Some(pid) = extract_json_u32(&bwrap_raw, "child-pid") {
            if pid > 0 && Path::new("/proc").join(pid.to_string()).is_dir() {
                return true;
            }
        }
    }
    false
}

/// Computes total regular-file bytes under `path` without following symlinks.
fn dir_size_no_follow(path: &Path, depth: usize) -> u64 {
    if depth > 24 {
        return 0;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        total = total.saturating_add(dir_size_no_follow(&entry.path(), depth + 1));
    }
    total
}

fn read_os_release_pretty_name(rootfs_dir: &Path) -> Option<String> {
    let os_rel = rootfs_dir.join("etc/os-release");
    let meta = fs::symlink_metadata(&os_rel).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 16 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(&os_rel).ok()?;
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
            let trimmed = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn count_dpkg_installed_packages(rootfs_dir: &Path) -> Option<usize> {
    let status_path = rootfs_dir.join("var/lib/dpkg/status");
    let meta = fs::symlink_metadata(&status_path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let raw = fs::read_to_string(&status_path).ok()?;
    let count = raw
        .lines()
        .filter(|line| line.starts_with("Package:"))
        .count();
    Some(count)
}

pub fn backup_path_for(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".prev");
    PathBuf::from(os)
}

fn resolve_effective_rootfs(requested: &Path, share_dir: &Path) -> PathBuf {
    if fs::symlink_metadata(requested).is_ok() {
        return requested.to_path_buf();
    }
    if requested == Path::new(DEFAULT_ROOTFS) {
        if let Some(bundled) = find_bundled_squashfs(share_dir) {
            return bundled;
        }
    }
    requested.to_path_buf()
}

pub fn inspect_rootfs_status(
    requested_rootfs: &Path,
    paths: &RuntimePaths,
    share_dir: &Path,
) -> RootfsInspection {
    let effective = resolve_effective_rootfs(requested_rootfs, share_dir);
    let session_active = is_session_active(paths);
    let cache_bytes = CACHE_DIR_NAMES
        .iter()
        .map(|name| dir_size_no_follow(&paths.log_dir.join(name), 0))
        .fold(0u64, |acc, b| acc.saturating_add(b));

    let extracted_backup = backup_path_for(&paths.log_dir.join("rootfs-extracted"));
    let direct_backup = backup_path_for(&effective);
    let backup_path = if validate_rootfs_dir(&direct_backup)
        && fs::symlink_metadata(&direct_backup).is_ok_and(|m| !m.file_type().is_symlink())
    {
        Some(direct_backup)
    } else if validate_rootfs_dir(&extracted_backup)
        && fs::symlink_metadata(&extracted_backup).is_ok_and(|m| !m.file_type().is_symlink())
    {
        Some(extracted_backup)
    } else {
        None
    };
    let backup_available = backup_path.is_some();

    let mut issues = Vec::new();
    let mut components_present = Vec::new();
    let mut components_missing = Vec::new();
    let mut package_count = None;

    match fs::symlink_metadata(&effective) {
        Err(_) => {
            issues.push("rootfs_missing".to_string());
            RootfsInspection {
                kind: "missing".to_string(),
                path: effective,
                version: "—".to_string(),
                healthy: false,
                issues,
                rootfs_bytes: 0,
                cache_bytes,
                components_present,
                components_missing,
                package_count,
                backup_available,
                backup_path,
                session_active,
            }
        }
        Ok(meta) if meta.file_type().is_symlink() => {
            issues.push("rootfs_symlink_rejected".to_string());
            RootfsInspection {
                kind: "invalid".to_string(),
                path: effective,
                version: "—".to_string(),
                healthy: false,
                issues,
                rootfs_bytes: 0,
                cache_bytes,
                components_present,
                components_missing,
                package_count,
                backup_available,
                backup_path,
                session_active,
            }
        }
        Ok(meta) if meta.is_file() => {
            let mut magic = [0u8; 4];
            let magic_ok = fs::File::open(&effective)
                .and_then(|mut f| f.read_exact(&mut magic))
                .is_ok()
                && &magic == b"hsqs";
            let valid_sq = is_squashfs_image(&effective) && magic_ok;
            if !valid_sq {
                issues.push("squashfs_corrupt".to_string());
            } else {
                components_present.push("squashfs-image".to_string());
                components_present.push("xfce".to_string());
            }
            RootfsInspection {
                kind: "squashfs".to_string(),
                path: effective,
                version: format!("SquashFS (SafeBox v{VERSION})"),
                healthy: valid_sq,
                issues,
                rootfs_bytes: meta.len(),
                cache_bytes,
                components_present,
                components_missing,
                package_count: None,
                backup_available,
                backup_path,
                session_active,
            }
        }
        Ok(meta) if meta.is_dir() => {
            if !effective.join(".safebox-rootfs-complete").is_file() {
                issues.push("missing_completion_marker".to_string());
            }
            for (label, rel) in CORE_COMPONENTS {
                let p = effective.join(rel);
                let ok = fs::symlink_metadata(&p)
                    .is_ok_and(|m| m.is_file() || m.file_type().is_symlink());
                if ok {
                    components_present.push((*label).to_string());
                } else {
                    components_missing.push((*label).to_string());
                }
            }
            if !validate_rootfs_dir(&effective) {
                issues.push("missing_required_binaries".to_string());
            }
            package_count = count_dpkg_installed_packages(&effective);
            let version = read_os_release_pretty_name(&effective)
                .unwrap_or_else(|| format!("RootFS (SafeBox v{VERSION})"));
            let rootfs_bytes = dir_size_no_follow(&effective, 0);
            let healthy = issues.is_empty();
            RootfsInspection {
                kind: "directory".to_string(),
                path: effective,
                version,
                healthy,
                issues,
                rootfs_bytes,
                cache_bytes,
                components_present,
                components_missing,
                package_count,
                backup_available,
                backup_path,
                session_active,
            }
        }
        Ok(_) => {
            issues.push("rootfs_special_file_rejected".to_string());
            RootfsInspection {
                kind: "invalid".to_string(),
                path: effective,
                version: "—".to_string(),
                healthy: false,
                issues,
                rootfs_bytes: 0,
                cache_bytes,
                components_present,
                components_missing,
                package_count,
                backup_available,
                backup_path,
                session_active,
            }
        }
    }
}

/// Safely removes unused RootFS cache directories when no session is active.
pub fn clean_unused_rootfs_cache(paths: &RuntimePaths) -> Result<CacheCleanResult, String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok();
    clean_unused_rootfs_cache_with_mountinfo(paths, mountinfo.as_deref())
}

fn clean_unused_rootfs_cache_with_mountinfo(
    paths: &RuntimePaths,
    mountinfo_override: Option<&str>,
) -> Result<CacheCleanResult, String> {
    if is_session_active(paths) {
        return Err(
            "Aktif SafeBox oturumu varken önbellek temizlenemez. Önce oturumu durdurun."
                .to_string(),
        );
    }
    let mut removed_items = 0usize;
    let mut freed_bytes = 0u64;

    for name in CACHE_DIR_NAMES {
        let target = paths.log_dir.join(name);
        let Ok(meta) = fs::symlink_metadata(&target) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            return Err(format!(
                "Güvensiz symlink önbellek girdisi reddedildi: {}",
                target.display()
            ));
        }
        if !meta.is_dir() {
            continue;
        }
        if *name == "overlay-session" {
            let persisted =
                crate::lifecycle::read_persisted_fuse_mounts(&paths.fuse_overlay_mounts_file);
            let stuck = crate::lifecycle::unmount_all_fuse_overlays(&persisted);
            if stuck.is_empty() {
                let _ = fs::remove_file(&paths.fuse_overlay_mounts_file);
            } else {
                let _ = crate::lifecycle::write_persisted_fuse_mounts(
                    &paths.fuse_overlay_mounts_file,
                    &stuck,
                );
                return Err(format!(
                    "Aktif FUSE bağlaması ayrılamadığı için geçici OverlayFS dizini silinmedi: {}",
                    stuck[0].display()
                ));
            }
            let effective_mountinfo = mountinfo_override
                .map(str::to_owned)
                .or_else(|| fs::read_to_string("/proc/self/mountinfo").ok());
            if let Some(raw) = effective_mountinfo.as_deref() {
                if crate::lifecycle::has_active_mount_under_in_mountinfo(raw, &target) {
                    return Err(format!(
                        "Aktif FUSE bağlaması bulunduğu için geçici OverlayFS dizini silinmedi: {}",
                        target.display()
                    ));
                }
            }
        }
        let size_before = dir_size_no_follow(&target, 0);
        let warnings = quarantine::cleanup_quarantine_staging_dir(&target);
        if warnings > 0 && target.exists() {
            return Err(format!(
                "Önbellek dizini tam temizlenemedi: {}",
                target.display()
            ));
        }
        removed_items += 1;
        freed_bytes = freed_bytes.saturating_add(size_before);
    }

    Ok(CacheCleanResult {
        removed_items,
        freed_bytes,
    })
}

/// Atomically replaces `target_dir` with `candidate_dir`, retaining the previous
/// version in `<target_dir>.prev`, and automatically rolls back if `post_validator` fails.
pub fn atomic_replace_rootfs<F>(
    target_dir: &Path,
    candidate_dir: &Path,
    post_validator: F,
) -> Result<(), String>
where
    F: Fn(&Path) -> bool,
{
    for (label, p) in [("target", target_dir), ("candidate", candidate_dir)] {
        if let Ok(meta) = fs::symlink_metadata(p) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Güvensiz symlink reddedildi ({label}): {}",
                    p.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "RootFS hedefi dizin değil ({label}): {}",
                    p.display()
                ));
            }
        }
    }
    if !validate_rootfs_dir(candidate_dir) {
        return Err(format!(
            "Yeni RootFS adayı bütünlük doğrulamasından geçemedi: {}",
            candidate_dir.display()
        ));
    }

    let backup_dir = backup_path_for(target_dir);
    if let Ok(meta) = fs::symlink_metadata(&backup_dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "Güvensiz symlink yedek dizini reddedildi: {}",
                backup_dir.display()
            ));
        }
    }
    let had_existing = fs::symlink_metadata(target_dir).is_ok();
    if had_existing {
        if backup_dir.exists() {
            let _ = quarantine::cleanup_quarantine_staging_dir(&backup_dir);
        }
        fs::rename(target_dir, &backup_dir)
            .map_err(|e| format!("Mevcut RootFS yedeğe taşınamadı: {e}"))?;
    }

    if let Err(err) = fs::rename(candidate_dir, target_dir) {
        if had_existing {
            let _ = fs::rename(&backup_dir, target_dir);
        }
        return Err(format!("Yeni RootFS atomik olarak yerleştirilemedi: {err}"));
    }

    if !post_validator(target_dir) {
        let broken_tmp = PathBuf::from(format!("{}.broken", target_dir.display()));
        let _ = quarantine::cleanup_quarantine_staging_dir(&broken_tmp);
        let _ = fs::rename(target_dir, &broken_tmp);
        if had_existing {
            let _ = fs::rename(&backup_dir, target_dir);
        }
        let _ = quarantine::cleanup_quarantine_staging_dir(&broken_tmp);
        return Err(
            "Yeni RootFS doğrulaması başarısız oldu; önceki sürüme otomatik geri dönüldü."
                .to_string(),
        );
    }

    Ok(())
}

/// Rolls back `target_dir` to `<target_dir>.prev` when no session is active.
pub fn rollback_rootfs(target_dir: &Path, paths: &RuntimePaths) -> Result<PathBuf, String> {
    if is_session_active(paths) {
        return Err(
            "Aktif SafeBox oturumu varken RootFS geri alınamaz. Önce oturumu durdurun.".to_string(),
        );
    }
    let effective_target = if validate_rootfs_dir(&backup_path_for(target_dir)) {
        target_dir.to_path_buf()
    } else {
        let extracted = paths.log_dir.join("rootfs-extracted");
        if validate_rootfs_dir(&backup_path_for(&extracted)) {
            extracted
        } else {
            return Err(
                "Geri dönülecek doğrulanmış bir önceki RootFS yedeği (.prev) bulunamadı.".into(),
            );
        }
    };
    let backup_dir = backup_path_for(&effective_target);
    if fs::symlink_metadata(&backup_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "Güvensiz symlink yedek dizini reddedildi: {}",
            backup_dir.display()
        ));
    }
    if fs::symlink_metadata(&effective_target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "Güvensiz symlink hedef dizini reddedildi: {}",
            effective_target.display()
        ));
    }
    if !validate_rootfs_dir(&backup_dir) {
        return Err(
            "Önceki RootFS yedeği (.prev) bozuk veya eksik; geri alma iptal edildi.".into(),
        );
    }

    let old_tmp = PathBuf::from(format!("{}.rollback-old", effective_target.display()));
    let _ = quarantine::cleanup_quarantine_staging_dir(&old_tmp);
    let had_current = fs::symlink_metadata(&effective_target).is_ok();
    if had_current {
        fs::rename(&effective_target, &old_tmp)
            .map_err(|e| format!("Mevcut RootFS geçici konuma taşınamadı: {e}"))?;
    }
    if let Err(err) = fs::rename(&backup_dir, &effective_target) {
        if had_current {
            let _ = fs::rename(&old_tmp, &effective_target);
        }
        return Err(format!("Önceki RootFS yedeği geri yüklenemedi: {err}"));
    }
    if !validate_rootfs_dir(&effective_target) {
        let _ = fs::rename(&effective_target, &backup_dir);
        if had_current {
            let _ = fs::rename(&old_tmp, &effective_target);
        }
        return Err("Geri yüklenen RootFS doğrulaması başarısız; işlem geri alındı.".into());
    }
    if had_current {
        let _ = quarantine::cleanup_quarantine_staging_dir(&old_tmp);
    }
    Ok(effective_target)
}

fn inspection_to_json(info: &RootfsInspection) -> String {
    let arr = |items: &[String]| {
        format!(
            "[{}]",
            items
                .iter()
                .map(|s| format!("\"{}\"", json_escape(s)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let pkg_json = info
        .package_count
        .map_or_else(|| "null".to_string(), |c| c.to_string());
    let backup_json = info.backup_path.as_ref().map_or_else(
        || "null".to_string(),
        |p| format!("\"{}\"", json_escape(&p.to_string_lossy())),
    );
    format!(
        "{{\n\
         \x20 \"kind\": \"{}\",\n\
         \x20 \"path\": \"{}\",\n\
         \x20 \"version\": \"{}\",\n\
         \x20 \"healthy\": {},\n\
         \x20 \"issues\": {},\n\
         \x20 \"rootfs_bytes\": {},\n\
         \x20 \"cache_bytes\": {},\n\
         \x20 \"components_present\": {},\n\
         \x20 \"components_missing\": {},\n\
         \x20 \"package_count\": {pkg_json},\n\
         \x20 \"backup_available\": {},\n\
         \x20 \"backup_path\": {backup_json},\n\
         \x20 \"session_active\": {}\n\
         }}",
        json_escape(&info.kind),
        json_escape(&info.path.to_string_lossy()),
        json_escape(&info.version),
        info.healthy,
        arr(&info.issues),
        info.rootfs_bytes,
        info.cache_bytes,
        arr(&info.components_present),
        arr(&info.components_missing),
        info.backup_available,
        info.session_active,
    )
}

pub(crate) fn run_rootfs_command(action: RootfsAction, json: bool, rootfs: &Path) -> i32 {
    let paths = RuntimePaths::from_env();
    let share_dir = resolve_default_share_dir();
    match action {
        RootfsAction::Info | RootfsAction::Verify => {
            let info = inspect_rootfs_status(rootfs, &paths, &share_dir);
            if json {
                crate::safe_println!("{}", inspection_to_json(&info));
            } else {
                crate::safe_println!(
                    "RootFS: {} ({})\nVersion: {}\nHealthy: {}\nSize: {} B | Cache: {} B | Backup: {}",
                    info.path.display(),
                    info.kind,
                    info.version,
                    info.healthy,
                    info.rootfs_bytes,
                    info.cache_bytes,
                    info.backup_available
                );
            }
            if matches!(action, RootfsAction::Verify) && !info.healthy {
                1
            } else {
                sys::EXIT_OK
            }
        }
        RootfsAction::CleanCache => match clean_unused_rootfs_cache(&paths) {
            Ok(res) => {
                if json {
                    crate::safe_println!(
                        "{{\"ok\": true, \"removed_items\": {}, \"freed_bytes\": {}}}",
                        res.removed_items,
                        res.freed_bytes
                    );
                } else {
                    crate::safe_println!(
                        "Cache cleaned: {} items, {} B freed.",
                        res.removed_items,
                        res.freed_bytes
                    );
                }
                sys::EXIT_OK
            }
            Err(err) => {
                if json {
                    crate::safe_println!("{{\"ok\": false, \"error\": \"{}\"}}", json_escape(&err));
                } else {
                    crate::safe_eprintln!("[HATA] {err}");
                }
                1
            }
        },
        RootfsAction::Rollback => match rollback_rootfs(rootfs, &paths) {
            Ok(restored) => {
                if json {
                    crate::safe_println!(
                        "{{\"ok\": true, \"restored_path\": \"{}\"}}",
                        json_escape(&restored.to_string_lossy())
                    );
                } else {
                    crate::safe_println!("RootFS rolled back successfully: {}", restored.display());
                }
                sys::EXIT_OK
            }
            Err(err) => {
                if json {
                    crate::safe_println!("{{\"ok\": false, \"error\": \"{}\"}}", json_escape(&err));
                } else {
                    crate::safe_eprintln!("[HATA] {err}");
                }
                1
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process;

    fn make_valid_rootfs(dir: &Path, pretty_name: &str) {
        use std::os::unix::fs::PermissionsExt;

        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::create_dir_all(dir.join("usr/bin")).unwrap();
        fs::create_dir_all(dir.join("etc")).unwrap();
        fs::write(dir.join(".safebox-rootfs-complete"), b"ok\n").unwrap();
        fs::write(dir.join("bin/bash"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(dir.join("bin/bash"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(dir.join("usr/bin/xfce4-session"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(
            dir.join("usr/bin/xfce4-session"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::write(
            dir.join("etc/os-release"),
            format!("PRETTY_NAME=\"{pretty_name}\"\n"),
        )
        .unwrap();
    }

    #[test]
    fn rootfs_inspection_detects_healthy_corrupt_and_symlinked_rootfs() {
        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_mgmt_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let share = tmp.join("share");
        fs::create_dir_all(&share).unwrap();

        let rf = tmp.join("rootfs");
        make_valid_rootfs(&rf, "Ubuntu 24.04 LTS");
        let ok = inspect_rootfs_status(&rf, &paths, &share);
        assert!(ok.healthy);
        assert_eq!(ok.kind, "directory");
        assert_eq!(ok.version, "Ubuntu 24.04 LTS");
        assert!(ok.components_present.contains(&"bash".to_string()));
        assert!(ok.components_present.contains(&"xfce4-session".to_string()));

        // Corrupt rootfs: remove completion marker
        fs::remove_file(rf.join(".safebox-rootfs-complete")).unwrap();
        let bad = inspect_rootfs_status(&rf, &paths, &share);
        assert!(!bad.healthy);
        assert!(bad
            .issues
            .contains(&"missing_completion_marker".to_string()));

        // Symlinked rootfs rejected fail-closed
        let sym = tmp.join("sym-rootfs");
        symlink(&rf, &sym).unwrap();
        let sym_res = inspect_rootfs_status(&sym, &paths, &share);
        assert!(!sym_res.healthy);
        assert!(sym_res
            .issues
            .contains(&"rootfs_symlink_rejected".to_string()));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn atomic_replace_keeps_prev_and_rolls_back_on_validation_failure() {
        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_atomic_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let target = tmp.join("rootfs");
        let cand_good = tmp.join("cand-good");
        let cand_bad = tmp.join("cand-bad");
        make_valid_rootfs(&target, "RootFS v1");
        make_valid_rootfs(&cand_good, "RootFS v2");
        make_valid_rootfs(&cand_bad, "RootFS v3-broken");

        // 1. Atomic replace succeeds and keeps v1 in .prev
        atomic_replace_rootfs(&target, &cand_good, validate_rootfs_dir).unwrap();
        assert_eq!(
            read_os_release_pretty_name(&target).as_deref(),
            Some("RootFS v2")
        );
        assert_eq!(
            read_os_release_pretty_name(&backup_path_for(&target)).as_deref(),
            Some("RootFS v1")
        );

        // 2. Post-validation failure automatically rolls back to v2!
        let err = atomic_replace_rootfs(&target, &cand_bad, |_p| false).unwrap_err();
        assert!(err.contains("geri dönüldü"), "err={err}");
        assert_eq!(
            read_os_release_pretty_name(&target).as_deref(),
            Some("RootFS v2")
        );

        // 3. Explicit rollback_rootfs restores v1 from .prev (after re-creating v2->v3 backup)
        let cand_v3 = tmp.join("cand-v3");
        make_valid_rootfs(&cand_v3, "RootFS v3");
        atomic_replace_rootfs(&target, &cand_v3, validate_rootfs_dir).unwrap();
        assert_eq!(
            read_os_release_pretty_name(&target).as_deref(),
            Some("RootFS v3")
        );
        rollback_rootfs(&target, &paths).unwrap();
        assert_eq!(
            read_os_release_pretty_name(&target).as_deref(),
            Some("RootFS v2")
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn active_session_blocks_cache_clean_and_rollback() {
        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_lock_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        sys::ensure_secure_dir(&paths.runtime_dir).unwrap();
        // Write state JSON pointing to current live test PID -> session is active!
        let state = format!("{{\"core_pid\": {}}}\n", process::id());
        sys::write_secure_file(&paths.state_json, state.as_bytes()).unwrap();

        assert!(is_session_active(&paths));
        let clean_err = clean_unused_rootfs_cache(&paths).unwrap_err();
        assert!(
            clean_err.contains("Aktif SafeBox oturumu"),
            "err={clean_err}"
        );

        let target = tmp.join("rootfs");
        make_valid_rootfs(&target, "RootFS v1");
        make_valid_rootfs(&backup_path_for(&target), "RootFS v0");
        let rb_err = rollback_rootfs(&target, &paths).unwrap_err();
        assert!(rb_err.contains("Aktif SafeBox oturumu"), "err={rb_err}");

        // Clear state -> inactive -> cache clean works safely
        fs::remove_file(&paths.state_json).unwrap();
        assert!(!is_session_active(&paths));
        let mock_proc = paths.log_dir.join("mock_proc");
        fs::create_dir_all(&mock_proc).unwrap();
        fs::write(mock_proc.join("meminfo"), b"MemTotal: 1024 kB\n").unwrap();
        let res = clean_unused_rootfs_cache(&paths).unwrap();
        assert!(res.removed_items >= 1);
        assert!(res.freed_bytes > 0);
        assert!(!mock_proc.exists());

        // Startup race window: held flock on paths.lock_file WITHOUT state.json must block clean-cache
        let held_lock = sys::open_secure_lock_file(&paths.lock_file).unwrap();
        assert!(sys::try_flock_exclusive(&held_lock).unwrap());
        assert!(!paths.state_json.exists());
        assert!(is_session_active(&paths));
        let ovl = paths.log_dir.join("overlay-session");
        fs::create_dir_all(ovl.join("etc/merged")).unwrap();
        let lock_err = clean_unused_rootfs_cache(&paths).unwrap_err();
        assert!(lock_err.contains("Aktif SafeBox oturumu"), "err={lock_err}");
        assert!(ovl.exists());
        drop(held_lock);
        assert!(!is_session_active(&paths));

        // Active FUSE mount under overlay-session must also refuse deletion
        let fake_mountinfo = format!(
            "205 25 0:88 / {}/etc/merged rw - fuse.fuse-overlayfs fuse-overlayfs rw\n",
            ovl.display()
        );
        let fuse_err =
            clean_unused_rootfs_cache_with_mountinfo(&paths, Some(&fake_mountinfo)).unwrap_err();
        assert!(fuse_err.contains("Aktif FUSE bağlaması"), "err={fuse_err}");
        assert!(ovl.exists());

        // Once unmounted, overlay-session cleans up cleanly
        let clean_ok = clean_unused_rootfs_cache_with_mountinfo(&paths, Some("")).unwrap();
        assert!(clean_ok.removed_items >= 1);
        assert!(!ovl.exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
