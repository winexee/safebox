//! Multi-file import validation and private read-only staging.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::config::{
    RuntimePaths, IMPORT_FREE_SPACE_HEADROOM_BYTES, MAX_IMPORT_FILES, MAX_IMPORT_FILE_BYTES,
};
use crate::quarantine;
use crate::sys;

pub(crate) fn validate_import_filename(path: &Path) -> Result<String, String> {
    let name = path
        .file_name()
        .ok_or_else(|| "[HATA] --import-file geçerli bir dosya adı içermelidir.".to_string())?
        .to_string_lossy()
        .into_owned();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(format!(
            "[HATA] Geçersiz içe aktarma dosya adı: {}",
            path.display()
        ));
    }
    Ok(name)
}

pub(crate) fn clear_import_files(paths: &RuntimePaths) -> std::io::Result<()> {
    for path in [&paths.imported_file, &paths.imported_file_tmp] {
        sys::remove_file_if_exists(path)?;
    }
    quarantine::cleanup_quarantine_staging_dir(&paths.imported_files_dir);
    Ok(())
}

fn deduplicate_guest_filename(raw_name: &str, used: &mut HashSet<String>) -> String {
    if used.insert(raw_name.to_string()) {
        return raw_name.to_string();
    }
    let (stem, ext) = match raw_name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < raw_name.len() => (&raw_name[..idx], &raw_name[idx..]),
        _ => (raw_name, ""),
    };
    let mut counter = 2usize;
    loop {
        let candidate = format!("{stem} ({counter}){ext}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        counter += 1;
    }
}

pub(crate) fn stage_import_files(
    sources: &[PathBuf],
    paths: &RuntimePaths,
) -> Result<Vec<(PathBuf, String)>, String> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    if sources.len() > MAX_IMPORT_FILES {
        return Err(format!(
            "Too many import files ({} > {MAX_IMPORT_FILES})",
            sources.len()
        ));
    }
    clear_import_files(paths)
        .map_err(|error| format!("Could not prepare import staging: {error}"))?;
    sys::ensure_secure_dir(&paths.runtime_dir)
        .map_err(|error| format!("Could not prepare secure import runtime dir: {error}"))?;
    sys::ensure_secure_dir(&paths.imported_files_dir)
        .map_err(|error| format!("Could not prepare secure import files dir: {error}"))?;

    let mut used_names = HashSet::new();
    let mut staged_entries = Vec::with_capacity(sources.len());
    let result = (|| {
        for (idx, source) in sources.iter().enumerate() {
            let base_name = validate_import_filename(source)?;
            let guest_name = deduplicate_guest_filename(&base_name, &mut used_names);
            let temporary = paths.imported_files_dir.join(format!(".item-{idx}.tmp"));
            let staged = paths.imported_files_dir.join(format!("item-{idx}"));
            stage_single_file_to_targets(
                source,
                &paths.imported_files_dir,
                &temporary,
                &staged,
                MAX_IMPORT_FILE_BYTES,
                IMPORT_FREE_SPACE_HEADROOM_BYTES,
                None,
                #[cfg(test)]
                None,
            )?;
            staged_entries.push((staged, guest_name));
        }
        Ok(staged_entries)
    })();
    if result.is_err() {
        let _ = clear_import_files(paths);
    }
    result
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportHookPoint {
    BeforeOpen,
    BeforeCopy,
    AfterCopy,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn stage_import_file(source: &Path, paths: &RuntimePaths) -> Result<PathBuf, String> {
    stage_import_file_with_limits(
        source,
        paths,
        MAX_IMPORT_FILE_BYTES,
        IMPORT_FREE_SPACE_HEADROOM_BYTES,
        None,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn stage_import_file_with_limits(
    source: &Path,
    paths: &RuntimePaths,
    max_bytes: u64,
    headroom_bytes: u64,
    available_space_override: Option<u64>,
) -> Result<PathBuf, String> {
    stage_import_file_inner(
        source,
        paths,
        max_bytes,
        headroom_bytes,
        available_space_override,
        #[cfg(test)]
        None,
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn stage_import_file_inner(
    source: &Path,
    paths: &RuntimePaths,
    max_bytes: u64,
    headroom_bytes: u64,
    available_space_override: Option<u64>,
    #[cfg(test)] hook: Option<&mut dyn FnMut(ImportHookPoint)>,
) -> Result<PathBuf, String> {
    stage_single_file_to_targets(
        source,
        &paths.runtime_dir,
        &paths.imported_file_tmp,
        &paths.imported_file,
        max_bytes,
        headroom_bytes,
        available_space_override,
        #[cfg(test)]
        hook,
    )
}

#[allow(clippy::too_many_arguments)]
fn stage_single_file_to_targets(
    source: &Path,
    staging_dir: &Path,
    temporary: &Path,
    staged: &Path,
    max_bytes: u64,
    headroom_bytes: u64,
    available_space_override: Option<u64>,
    #[cfg(test)] mut hook: Option<&mut dyn FnMut(ImportHookPoint)>,
) -> Result<PathBuf, String> {
    let _ = validate_import_filename(source)?;
    let pre_meta = fs::symlink_metadata(source).map_err(|error| {
        format!(
            "Could not inspect import file {}: {error}",
            source.display()
        )
    })?;
    if pre_meta.file_type().is_symlink() {
        return Err(format!(
            "Import source cannot be a symlink: {}",
            source.display()
        ));
    }
    if !pre_meta.is_file() {
        return Err(format!(
            "Import source is not a regular file: {}",
            source.display()
        ));
    }
    if pre_meta.nlink() > 1 {
        return Err(format!(
            "Import source cannot be a hardlink: {}",
            source.display()
        ));
    }
    let pre_dev = pre_meta.dev();
    let pre_ino = pre_meta.ino();
    let declared_size = pre_meta.len();
    if declared_size > max_bytes {
        return Err(format!(
            "Import file exceeds maximum allowed size ({declared_size} bytes > {max_bytes} bytes): {}",
            source.display()
        ));
    }

    sys::ensure_secure_dir(staging_dir)
        .map_err(|error| format!("Could not prepare secure import staging dir: {error}"))?;

    let free_bytes = match available_space_override {
        Some(bytes) => bytes,
        None => sys::available_disk_space_bytes(staging_dir)
            .map_err(|error| format!("Could not check staging free disk space: {error}"))?,
    };
    let required_bytes = declared_size.saturating_add(headroom_bytes);
    if free_bytes < required_bytes {
        return Err(format!(
            "Insufficient free disk space in staging directory (available: {free_bytes} bytes, required: {required_bytes} bytes)."
        ));
    }

    let result = (|| {
        #[cfg(test)]
        if let Some(cb) = hook.as_deref_mut() {
            cb(ImportHookPoint::BeforeOpen);
        }

        let input = OpenOptions::new()
            .read(true)
            .custom_flags(sys::O_NONBLOCK | sys::O_NOFOLLOW)
            .open(source)
            .map_err(|error| format!("Could not open import file {}: {error}", source.display()))?;
        let open_meta = input.metadata().map_err(|error| {
            format!(
                "Could not inspect import file {}: {error}",
                source.display()
            )
        })?;
        if !open_meta.is_file() {
            return Err(format!(
                "Import source is not a regular file: {}",
                source.display()
            ));
        }
        if open_meta.nlink() > 1 {
            return Err(format!(
                "Import source cannot be a hardlink: {}",
                source.display()
            ));
        }
        if open_meta.dev() != pre_dev || open_meta.ino() != pre_ino {
            return Err(format!(
                "Import source identity changed before open (TOCTOU): {}",
                source.display()
            ));
        }
        let open_size = open_meta.len();
        if open_size > max_bytes {
            return Err(format!(
                "Import file exceeds maximum allowed size ({open_size} bytes > {max_bytes} bytes): {}",
                source.display()
            ));
        }
        if open_size != declared_size {
            return Err(format!(
                "Import source size drifted before open (TOCTOU: expected {declared_size} bytes, observed {open_size} bytes): {}",
                source.display()
            ));
        }

        let _ = sys::remove_file_if_exists(temporary);
        let _ = sys::remove_file_if_exists(staged);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(sys::O_NOFOLLOW | sys::O_NONBLOCK)
            .mode(0o600)
            .open(temporary)
            .map_err(|error| format!("Could not create import staging file: {error}"))?;
        let out_meta = output
            .metadata()
            .map_err(|error| format!("Could not inspect import staging file: {error}"))?;
        if !out_meta.is_file() || out_meta.uid() != sys::current_euid() {
            return Err("Import staging file failed ownership/type verification".into());
        }
        if (out_meta.permissions().mode() & 0o7777) != 0o600 {
            output
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("Could not secure temporary import copy: {error}"))?;
            let checked = output
                .metadata()
                .map_err(|error| format!("Could not verify temporary import copy: {error}"))?;
            if (checked.permissions().mode() & 0o7777) != 0o600 {
                return Err("Temporary import staging permissions are not 0600".into());
            }
        }

        #[cfg(test)]
        if let Some(cb) = hook.as_deref_mut() {
            cb(ImportHookPoint::BeforeCopy);
        }

        let mut bounded = (&input).take(max_bytes.saturating_add(1));
        let copied = std::io::copy(&mut bounded, &mut output)
            .map_err(|error| format!("Could not copy import file: {error}"))?;

        #[cfg(test)]
        if let Some(cb) = hook.as_deref_mut() {
            cb(ImportHookPoint::AfterCopy);
        }

        if copied > max_bytes {
            return Err(format!(
                "Import file grew beyond maximum allowed size ({max_bytes} bytes) while copying: {}",
                source.display()
            ));
        }
        let post_meta = input.metadata().map_err(|error| {
            format!(
                "Could not verify import file after copying {}: {error}",
                source.display()
            )
        })?;
        if !post_meta.is_file() || post_meta.dev() != pre_dev || post_meta.ino() != pre_ino {
            return Err(format!(
                "Import source identity changed during copy (TOCTOU): {}",
                source.display()
            ));
        }
        let post_size = post_meta.len();
        if post_size != declared_size || copied != declared_size {
            return Err(format!(
                "Import source size drifted during copy (TOCTOU: expected {declared_size} bytes, copied {copied} bytes, current {post_size} bytes): {}",
                source.display()
            ));
        }

        output
            .sync_all()
            .map_err(|error| format!("Could not sync import file: {error}"))?;
        output
            .set_permissions(fs::Permissions::from_mode(0o400))
            .map_err(|error| format!("Could not protect import copy: {error}"))?;
        let protected_meta = output
            .metadata()
            .map_err(|error| format!("Could not verify protected import copy: {error}"))?;
        if (protected_meta.permissions().mode() & 0o7777) != 0o400 {
            return Err("Failed to enforce 0400 permissions on import staging copy".into());
        }
        drop(output);
        fs::rename(temporary, staged)
            .map_err(|error| format!("Could not finalize import copy: {error}"))?;

        let staged_meta = fs::symlink_metadata(staged)
            .map_err(|error| format!("Could not verify finalized import copy: {error}"))?;
        if staged_meta.file_type().is_symlink()
            || !staged_meta.is_file()
            || staged_meta.uid() != sys::current_euid()
            || (staged_meta.permissions().mode() & 0o7777) != 0o400
        {
            return Err("Finalized import staging failed security verification".into());
        }
        Ok(staged.to_path_buf())
    })();
    if result.is_err() {
        let _ = sys::remove_file_if_exists(temporary);
        let _ = sys::remove_file_if_exists(staged);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DesktopEnvironment, SandboxConfig, SandboxMode};
    use crate::mounts::build_bwrap_args;
    use std::fs::File;
    use std::process;

    #[test]
    fn import_file_is_staged_private_and_bound_read_only() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("run")).unwrap();
        let source = tmp.join("suspicious sample.txt");
        fs::write(&source, b"sample contents").unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let staged = stage_import_file(&source, &paths).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"sample contents");
        assert!(stage_import_file(&tmp, &paths).is_err());
        assert_eq!(
            fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
            0o400
        );

        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Auto,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir,
            import_files: vec![source.clone()],
            experimental_writable: false,
            experimental_sudo: false,
            pids_max: crate::config::DEFAULT_PIDS_MAX,
            disable_swap: true,
            strict_seccomp: false,
            identity_mask: false,
            quarantine_export: false,
            landlock: false,
            non_dumpable: false,
        };
        let mut log = None;
        let args = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap();
        assert!(args.windows(3).any(|mount| {
            mount
                == [
                    "--ro-bind",
                    staged.to_str().unwrap(),
                    "/home/safebox/Imported/suspicious sample.txt",
                ]
        }));
        assert!(!args.iter().any(|arg| arg == source.to_str().unwrap()));
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn import_file_hardening_limits_cleanup_special_chars_and_reuse() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_hard_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        // Missing file & directory rejected
        assert!(stage_import_file(&tmp.join("missing.txt"), &paths).is_err());
        assert!(stage_import_file(&tmp, &paths).is_err());

        // Special characters supported & mounted read-only under /home/safebox/Imported
        let special = tmp.join("odd 'name\" $(id) [2] & üğşçö.txt");
        fs::write(&special, b"first import payload").unwrap();
        let staged1 = stage_import_file(&special, &paths).unwrap();
        assert_eq!(fs::read(&staged1).unwrap(), b"first import payload");
        assert_eq!(
            fs::metadata(&staged1).unwrap().permissions().mode() & 0o777,
            0o400
        );

        // Oversized check rejects > MAX_IMPORT_FILE_BYTES without creating staged artifacts
        let fresh_paths = RuntimePaths::for_test_base(&tmp.join("fresh"));
        let oversized = tmp.join("too_big.bin");
        let f = File::create(&oversized).unwrap();
        f.set_len(MAX_IMPORT_FILE_BYTES + 1).unwrap();
        let oversize_err = stage_import_file(&oversized, &fresh_paths).unwrap_err();
        assert!(oversize_err.contains("exceeds maximum allowed size"));
        assert!(!fresh_paths.imported_file.exists());
        assert!(!fresh_paths.imported_file_tmp.exists());

        // Insufficient disk space check rejects BEFORE copying
        let small2 = tmp.join("second_file.txt");
        fs::write(&small2, b"second import payload").unwrap();
        let space_err = stage_import_file_with_limits(&small2, &fresh_paths, 1024, 1024, Some(512))
            .unwrap_err();
        assert!(space_err.contains("Insufficient free disk space"));
        assert!(!fresh_paths.imported_file.exists());
        assert!(!fresh_paths.imported_file_tmp.exists());

        // Partial/failed copy (simulated via read cap overflow or unwritable tmp) removes temp/staged copy
        fs::create_dir_all(&fresh_paths.runtime_dir).unwrap();
        fs::write(&fresh_paths.imported_file_tmp, b"partial-stale").unwrap();
        // Force OpenOptions/write failure or read overflow by racing a growing file simulation via symlink-free small max
        let copy_fail = stage_import_file_with_limits(&small2, &fresh_paths, 4, 0, Some(4096));
        assert!(copy_fail.is_err());
        assert!(!fresh_paths.imported_file.exists());

        // Sequential second staging cleanly replaces previous copy and cleans up on RuntimeGuard drop
        let staged2 = stage_import_file(&small2, &paths).unwrap();
        assert_eq!(fs::read(&staged2).unwrap(), b"second import payload");
        let mut guard = crate::lifecycle::RuntimeGuard::new(paths.clone());
        guard.session_started = true;
        guard.cleanup();
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_file_rejects_fifo_without_blocking() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_fifo_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let fifo = tmp.join("named_pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(status.success());

        let paths = RuntimePaths::for_test_base(&tmp);
        let err = stage_import_file(&fifo, &paths).unwrap_err();
        assert!(err.contains("not a regular file"), "unexpected err: {err}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_file_rejects_symlinks_to_files_and_directories() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("safebox_import_symlink_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let target_file = tmp.join("real.txt");
        fs::write(&target_file, b"real payload").unwrap();
        let target_dir = tmp.join("real_dir");
        fs::create_dir_all(&target_dir).unwrap();

        let file_symlink = tmp.join("file_link.txt");
        let dir_symlink = tmp.join("dir_link");
        let dangling_symlink = tmp.join("dangling_link.txt");
        symlink(&target_file, &file_symlink).unwrap();
        symlink(&target_dir, &dir_symlink).unwrap();
        symlink(tmp.join("missing.txt"), &dangling_symlink).unwrap();

        let paths = RuntimePaths::for_test_base(&tmp);
        for candidate in [&file_symlink, &dir_symlink, &dangling_symlink] {
            let err = stage_import_file(candidate, &paths).unwrap_err();
            assert!(err.contains("symlink"), "unexpected err: {err}");
            assert!(!paths.imported_file.exists());
            assert!(!paths.imported_file_tmp.exists());
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_file_rejects_toctou_identity_size_drift_and_cleans_up_on_copy_failure() {
        use std::os::unix::fs::symlink;

        let tmp =
            std::env::temp_dir().join(format!("safebox_core_sec_import_toctou_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let xdg = tmp.join("xdg");
        fs::create_dir_all(&xdg).unwrap();
        fs::set_permissions(&xdg, fs::Permissions::from_mode(0o755)).unwrap();
        let paths = RuntimePaths::from_home_and_xdg(tmp.join("home"), Some(xdg.clone()));

        // 1. Identity swap (same byte length, different inode) between lstat and open is rejected
        let source = tmp.join("doc.txt");
        let replacement = tmp.join("replacement.txt");
        fs::write(&source, b"payload-1234").unwrap();
        fs::write(&replacement, b"swapped-1234").unwrap();
        let mut hook_swap = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeOpen {
                fs::remove_file(&source).unwrap();
                fs::rename(&replacement, &source).unwrap();
            }
        };
        let swap_err =
            stage_import_file_inner(&source, &paths, 1024, 0, Some(4096), Some(&mut hook_swap))
                .unwrap_err();
        assert!(
            swap_err.contains("identity changed before open"),
            "err={swap_err}"
        );
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());
        // Parent $XDG_RUNTIME_DIR permissions remained untouched while runtime_dir became 0700
        assert_eq!(
            fs::symlink_metadata(&xdg).unwrap().permissions().mode() & 0o7777,
            0o755
        );
        assert_eq!(
            fs::symlink_metadata(&paths.runtime_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o700
        );

        // 2. Size drift before open (same inode, appended in place) is rejected
        fs::write(&source, b"12345").unwrap();
        let mut hook_pre_grow = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeOpen {
                let mut f = OpenOptions::new().append(true).open(&source).unwrap();
                std::io::Write::write_all(&mut f, b"67890").unwrap();
            }
        };
        let pre_grow_err = stage_import_file_inner(
            &source,
            &paths,
            1024,
            0,
            Some(4096),
            Some(&mut hook_pre_grow),
        )
        .unwrap_err();
        assert!(
            pre_grow_err.contains("size drifted before open"),
            "err={pre_grow_err}"
        );
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

        // 3. Growth during copy (same inode, appended after open) is rejected & temp cleaned up
        fs::write(&source, b"abcde").unwrap();
        let mut hook_during_grow = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeCopy {
                let mut f = OpenOptions::new().append(true).open(&source).unwrap();
                std::io::Write::write_all(&mut f, b"FGHIJ").unwrap();
            }
        };
        let copy_grow_err = stage_import_file_inner(
            &source,
            &paths,
            1024,
            0,
            Some(4096),
            Some(&mut hook_during_grow),
        )
        .unwrap_err();
        assert!(
            copy_grow_err.contains("size drifted during copy"),
            "err={copy_grow_err}"
        );
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

        // 4. Truncation during copy (same inode, truncated after open) is rejected & temp cleaned up
        fs::write(&source, b"abcdefghij").unwrap();
        let mut hook_shrink = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeCopy {
                let f = OpenOptions::new().write(true).open(&source).unwrap();
                f.set_len(3).unwrap();
            }
        };
        let shrink_err =
            stage_import_file_inner(&source, &paths, 1024, 0, Some(4096), Some(&mut hook_shrink))
                .unwrap_err();
        assert!(
            shrink_err.contains("size drifted during copy"),
            "err={shrink_err}"
        );
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

        // 5. Swapped to symlink or FIFO between lstat and open fails without following or blocking
        fs::write(&source, b"payload").unwrap();
        let victim = tmp.join("victim.txt");
        fs::write(&victim, b"secret!").unwrap();
        let mut hook_symlink = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeOpen {
                fs::remove_file(&source).unwrap();
                symlink(&victim, &source).unwrap();
            }
        };
        assert!(stage_import_file_inner(
            &source,
            &paths,
            1024,
            0,
            Some(4096),
            Some(&mut hook_symlink),
        )
        .is_err());

        let fifo_tmp = tmp.join("fifo_src");
        let st = std::process::Command::new("mkfifo")
            .arg(&fifo_tmp)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());
        let dummy = tmp.join("dummy.txt");
        fs::write(&dummy, b"abc").unwrap();
        let mut hook_fifo = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeOpen {
                fs::remove_file(&dummy).unwrap();
                fs::rename(&fifo_tmp, &dummy).unwrap();
            }
        };
        assert!(
            stage_import_file_inner(&dummy, &paths, 1024, 0, Some(4096), Some(&mut hook_fifo),)
                .is_err()
        );

        // Previously staged imported_file is cleared when a subsequent copy fails mid-flight
        let seed = tmp.join("seed.txt");
        fs::write(&seed, b"seeded").unwrap();
        stage_import_file(&seed, &paths).unwrap();
        assert!(paths.imported_file.exists());
        let mut hook_mid_fail = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeCopy {
                let mut f = OpenOptions::new().append(true).open(&seed).unwrap();
                std::io::Write::write_all(&mut f, b"-extra").unwrap();
            }
        };
        assert!(stage_import_file_inner(
            &seed,
            &paths,
            1024,
            0,
            Some(4096),
            Some(&mut hook_mid_fail),
        )
        .is_err());
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

        // 6. Concurrent identical-size reads succeed & exact disk headroom boundary passes/fails properly
        let stable = tmp.join("stable.txt");
        fs::write(&stable, b"0123456789").unwrap();
        let mut hook_concurrent_read = |point: ImportHookPoint| {
            if point == ImportHookPoint::BeforeCopy {
                let mut buf = Vec::new();
                let mut f = File::open(&stable).unwrap();
                f.read_to_end(&mut buf).unwrap();
                assert_eq!(buf, b"0123456789");
            }
        };
        // 10 + 16 - 1 = 25 fails, 10 + 16 = 26 succeeds
        assert!(stage_import_file_inner(&stable, &paths, 1024, 16, Some(25), None).is_err());
        let ok_staged = stage_import_file_inner(
            &stable,
            &paths,
            1024,
            16,
            Some(26),
            Some(&mut hook_concurrent_read),
        )
        .unwrap();
        assert_eq!(fs::read(&ok_staged).unwrap(), b"0123456789");
        assert_eq!(
            fs::symlink_metadata(&ok_staged)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o400
        );

        // 7. Symlinked runtime_dir is rejected fail-closed
        let bad_paths = RuntimePaths::for_test_base(&tmp.join("bad"));
        let real_rt = tmp.join("real_rt");
        fs::create_dir_all(&real_rt).unwrap();
        fs::create_dir_all(&bad_paths.log_dir).unwrap();
        symlink(&real_rt, &bad_paths.runtime_dir).unwrap();
        assert!(stage_import_file(&stable, &bad_paths).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_files_rejects_hardlinks_and_stages_multiple_with_dedup_and_cleanup() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_multi_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("a")).unwrap();
        fs::create_dir_all(tmp.join("b")).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let f1 = tmp.join("a/report.txt");
        let f2 = tmp.join("b/report.txt");
        fs::write(&f1, b"alpha").unwrap();
        fs::write(&f2, b"beta").unwrap();

        let staged = stage_import_files(&[f1.clone(), f2.clone()], &paths).unwrap();
        assert_eq!(staged.len(), 2);
        assert_eq!(staged[0].1, "report.txt");
        assert_eq!(staged[1].1, "report (2).txt");
        assert_eq!(fs::read(&staged[0].0).unwrap(), b"alpha");
        assert_eq!(fs::read(&staged[1].0).unwrap(), b"beta");
        for (staged_path, _) in &staged {
            assert_eq!(
                fs::symlink_metadata(staged_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o400
            );
        }

        // Hardlink must be rejected and clean up any previously staged entries.
        let hl_orig = tmp.join("hl_orig.txt");
        let hl_link = tmp.join("hl_link.txt");
        fs::write(&hl_orig, b"shared").unwrap();
        fs::hard_link(&hl_orig, &hl_link).unwrap();
        let err = stage_import_files(&[f1.clone(), hl_link.clone()], &paths).unwrap_err();
        assert!(err.contains("hardlink"), "unexpected err: {err}");
        assert!(!paths.imported_files_dir.exists());

        let _ = fs::remove_dir_all(&tmp);
    }
}
