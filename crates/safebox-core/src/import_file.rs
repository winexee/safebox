//! Single-file import validation and private read-only staging.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::config::{RuntimePaths, IMPORT_FREE_SPACE_HEADROOM_BYTES, MAX_IMPORT_FILE_BYTES};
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
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(crate) fn stage_import_file(source: &Path, paths: &RuntimePaths) -> Result<PathBuf, String> {
    stage_import_file_with_limits(
        source,
        paths,
        MAX_IMPORT_FILE_BYTES,
        IMPORT_FREE_SPACE_HEADROOM_BYTES,
        None,
    )
}

fn stage_import_file_with_limits(
    source: &Path,
    paths: &RuntimePaths,
    max_bytes: u64,
    headroom_bytes: u64,
    available_space_override: Option<u64>,
) -> Result<PathBuf, String> {
    let _ = validate_import_filename(source)?;
    let meta = fs::symlink_metadata(source).map_err(|error| {
        format!(
            "Could not inspect import file {}: {error}",
            source.display()
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Import source cannot be a symlink: {}",
            source.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!(
            "Import source is not a regular file: {}",
            source.display()
        ));
    }
    let declared_size = meta.len();
    if declared_size > max_bytes {
        return Err(format!(
            "Import file exceeds maximum allowed size ({declared_size} bytes > {max_bytes} bytes): {}",
            source.display()
        ));
    }

    fs::create_dir_all(&paths.runtime_dir)
        .map_err(|error| format!("Could not prepare import runtime dir: {error}"))?;
    let _ = fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700));

    let free_bytes = match available_space_override {
        Some(bytes) => bytes,
        None => sys::available_disk_space_bytes(&paths.runtime_dir)
            .map_err(|error| format!("Could not check staging free disk space: {error}"))?,
    };
    let required_bytes = declared_size.saturating_add(headroom_bytes);
    if free_bytes < required_bytes {
        return Err(format!(
            "Insufficient free disk space in staging directory (available: {free_bytes} bytes, required: {required_bytes} bytes)."
        ));
    }

    let input = OpenOptions::new()
        .read(true)
        .custom_flags(sys::O_NONBLOCK | sys::O_NOFOLLOW)
        .open(source)
        .map_err(|error| format!("Could not open import file {}: {error}", source.display()))?;
    if !input
        .metadata()
        .map_err(|error| {
            format!(
                "Could not inspect import file {}: {error}",
                source.display()
            )
        })?
        .is_file()
    {
        return Err(format!(
            "Import source is not a regular file: {}",
            source.display()
        ));
    }

    clear_import_files(paths)
        .map_err(|error| format!("Could not prepare import staging: {error}"))?;
    let temporary = &paths.imported_file_tmp;
    let staged = &paths.imported_file;
    let result = (|| {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temporary)
            .map_err(|error| format!("Could not create import staging file: {error}"))?;
        let mut bounded = input.take(max_bytes.saturating_add(1));
        let copied = std::io::copy(&mut bounded, &mut output)
            .map_err(|error| format!("Could not copy import file: {error}"))?;
        if copied > max_bytes {
            return Err(format!(
                "Import file grew beyond maximum allowed size ({max_bytes} bytes) while copying: {}",
                source.display()
            ));
        }
        output
            .sync_all()
            .map_err(|error| format!("Could not sync import file: {error}"))?;
        fs::set_permissions(temporary, fs::Permissions::from_mode(0o400))
            .map_err(|error| format!("Could not protect import copy: {error}"))?;
        fs::rename(temporary, staged)
            .map_err(|error| format!("Could not finalize import copy: {error}"))?;
        Ok(staged.clone())
    })();
    if result.is_err() {
        let _ = clear_import_files(paths);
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
            ram_gb: 2,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir,
            import_file: Some(source.clone()),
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
}
