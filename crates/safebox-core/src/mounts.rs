//! Host Read-Only / RootFS mount construction, bubblewrap arguments, and CPU affinity helpers.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{RuntimePaths, SandboxConfig, SandboxMode, DEFAULT_HOSTNAME};
use crate::import_file::validate_import_filename;
use crate::lifecycle::EngineLog;
use crate::sys;

fn append_host_system_bind(
    args: &mut Vec<String>,
    host_root: &Path,
    path: &str,
    optional: bool,
) -> Result<(), String> {
    let source = host_root.join(path.trim_start_matches('/'));
    let metadata = match fs::symlink_metadata(&source) {
        Ok(metadata) => metadata,
        Err(_) if optional => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Host system directory is unavailable ({}): {error}",
                source.display()
            ))
        }
    };

    if metadata.file_type().is_symlink() {
        let resolved = fs::canonicalize(&source).map_err(|error| {
            format!(
                "Host system symlink cannot be resolved ({}): {error}",
                source.display()
            )
        })?;
        let usr_root = fs::canonicalize(host_root.join("usr"))
            .map_err(|error| format!("Host /usr cannot be resolved: {error}"))?;
        if !resolved.starts_with(&usr_root) || !resolved.is_dir() {
            return Err(format!(
                "Host system symlink points outside /usr ({} -> {})",
                source.display(),
                resolved.display()
            ));
        }
        let root = fs::canonicalize(host_root)
            .map_err(|error| format!("Host root cannot be resolved: {error}"))?;
        let target = resolved.strip_prefix(root).map_err(|_| {
            format!(
                "Host system symlink escapes host root: {}",
                source.display()
            )
        })?;
        args.extend([
            "--symlink".into(),
            target.to_string_lossy().into_owned(),
            path.into(),
        ]);
    } else if metadata.is_dir() {
        args.extend([
            "--ro-bind".into(),
            source.to_string_lossy().into_owned(),
            path.into(),
        ]);
    } else {
        return Err(format!(
            "Host system path is not a directory ({}).",
            source.display()
        ));
    }
    Ok(())
}

const ALLOWED_OS_RELEASE_SYMLINKS: &[&str] = &["../usr/lib/os-release", "/usr/lib/os-release"];
const ALLOWED_RESOLV_CONF_SYMLINKS: &[&str] = &[
    "../run/systemd/resolve/stub-resolv.conf",
    "/run/systemd/resolve/stub-resolv.conf",
    "../run/systemd/resolve/resolv.conf",
    "/run/systemd/resolve/resolv.conf",
];

/// Returns `true` only when `rootfs.join(rel_path)` is an existing regular file
/// directly inside `rootfs` with no symlinks along the path or at the leaf,
/// so a bind target can never escape `rootfs` or resolve symlinks against the host.
#[allow(dead_code)]
pub(crate) fn is_safe_rootfs_bind_target(rootfs: &Path, rel_path: &str) -> bool {
    let trimmed = rel_path.trim_start_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let mut components = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            std::path::Component::Normal(seg) => components.push(seg),
            std::path::Component::CurDir => {}
            _ => return false,
        }
    }
    if components.is_empty() {
        return false;
    }
    let mut current = rootfs.to_path_buf();
    for (idx, seg) in components.iter().enumerate() {
        current.push(seg);
        let Ok(meta) = fs::symlink_metadata(&current) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        let is_last = idx + 1 == components.len();
        if is_last {
            return meta.file_type().is_file();
        }
        if !meta.file_type().is_dir() {
            return false;
        }
    }
    false
}

fn reject_if_rootfs_symlink(path: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "RootFS hedefi güvensiz bir sembolik bağlantı ({label}): {}",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "RootFS hedefi doğrulanamadı ({label}, {}): {err}",
            path.display()
        )),
    }
}

fn reject_if_rootfs_symlink_except(
    path: &Path,
    label: &str,
    allowed_targets: &[&str],
) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            let target = fs::read_link(path).map_err(|err| {
                format!(
                    "RootFS sembolik bağlantı hedefi okunamadı ({label}, {}): {err}",
                    path.display()
                )
            })?;
            if target
                .to_str()
                .is_some_and(|t| allowed_targets.contains(&t))
            {
                Ok(())
            } else {
                Err(format!(
                    "RootFS hedefi güvensiz bir sembolik bağlantı ({label}): {}",
                    path.display()
                ))
            }
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "RootFS hedefi doğrulanamadı ({label}, {}): {err}",
            path.display()
        )),
    }
}

fn resolve_guest_timezone(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.contains(['\0', '\n', '\r']) {
        return None;
    }
    let value = value.trim().trim_start_matches(':');
    if value.is_empty() || value.len() > 64 || value.contains("..") || value.starts_with('/') {
        return None;
    }
    let parts: Vec<&str> = value.split('/').collect();
    if parts.len() > 3
        || parts.iter().any(|p| {
            p.is_empty()
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
        })
    {
        return None;
    }
    Some(value.to_string())
}

fn resolve_host_resolv_conf(host_root: &Path) -> Option<PathBuf> {
    let etc_root = fs::canonicalize(host_root.join("etc")).ok()?;
    let usr_root = fs::canonicalize(host_root.join("usr")).ok();
    let run_root = fs::canonicalize(host_root.join("run")).ok();
    let allowed_resolve_run_dirs = run_root
        .as_ref()
        .map(|run| {
            [
                run.join("systemd/resolve"),
                run.join("NetworkManager"),
                run.join("resolvconf"),
                run.join("connman"),
            ]
        })
        .unwrap_or_default();
    let resolved = fs::canonicalize(host_root.join("etc/resolv.conf")).ok()?;
    let meta = fs::metadata(&resolved).ok()?;
    if !meta.is_file() {
        return None;
    }
    let allowed = resolved.starts_with(&etc_root)
        || usr_root.as_ref().is_some_and(|u| resolved.starts_with(u))
        || allowed_resolve_run_dirs
            .iter()
            .any(|dir| resolved.starts_with(dir));
    allowed.then_some(resolved)
}

#[allow(dead_code)]
pub(crate) fn build_host_mount_args(
    host_root: &Path,
    network: bool,
) -> Result<Vec<String>, String> {
    build_host_mount_args_with_options(host_root, network, false)
}

pub(crate) fn build_host_mount_args_with_options(
    host_root: &Path,
    network: bool,
    identity_mask: bool,
) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let usr = host_root.join("usr");
    let usr_metadata =
        fs::symlink_metadata(&usr).map_err(|error| format!("Host /usr is unavailable: {error}"))?;
    if usr_metadata.file_type().is_symlink() || !usr_metadata.is_dir() {
        return Err("Host /usr must be a real directory.".into());
    }
    args.extend([
        "--ro-bind".into(),
        usr.to_string_lossy().into_owned(),
        "/usr".into(),
    ]);

    for (path, optional) in [
        ("/bin", false),
        ("/sbin", false),
        ("/lib", false),
        ("/lib64", true),
    ] {
        append_host_system_bind(&mut args, host_root, path, optional)?;
    }

    args.extend(["--tmpfs".into(), "/etc".into()]);
    let etc_root = fs::canonicalize(host_root.join("etc"))
        .map_err(|error| format!("Host /etc cannot be resolved: {error}"))?;
    let usr_root =
        fs::canonicalize(&usr).map_err(|error| format!("Host /usr cannot be resolved: {error}"))?;
    let run_root = fs::canonicalize(host_root.join("run")).ok();
    let safe_etc_entries = [
        ("alternatives", true, false),
        ("fonts", true, false),
        ("ssl", true, false),
        ("ca-certificates", true, false),
        ("ld.so.cache", false, false),
        ("ld.so.conf", false, false),
        ("ld.so.conf.d", true, false),
        ("xdg", true, false),
        ("X11", true, false),
        ("gtk-3.0", true, false),
        ("gtk-4.0", true, false),
        ("localtime", false, false),
        ("timezone", false, false),
        ("resolv.conf", false, true),
    ];

    let forbidden_etc_targets = [
        "shadow",
        "shadow-",
        "gshadow",
        "gshadow-",
        "passwd-",
        "group-",
        "sudoers",
        "sudoers.d",
        "subuid",
        "subuid-",
        "subgid",
        "subgid-",
        "ssh",
        "polkit-1",
    ];
    let allowed_resolve_run_dirs = run_root
        .as_ref()
        .map(|run| {
            [
                run.join("systemd/resolve"),
                run.join("NetworkManager"),
                run.join("resolvconf"),
                run.join("connman"),
            ]
        })
        .unwrap_or_default();

    for (entry, is_dir, network_only) in safe_etc_entries {
        if network_only && !network {
            continue;
        }
        if identity_mask && matches!(entry, "localtime" | "timezone") {
            continue;
        }
        let source = host_root.join("etc").join(entry);
        let Ok(resolved) = fs::canonicalize(&source) else {
            continue;
        };
        if forbidden_etc_targets.iter().any(|forbidden| {
            let path = etc_root.join(forbidden);
            resolved == path || resolved.starts_with(&path)
        }) {
            continue;
        }
        let ssl_private = etc_root.join("ssl/private");
        if resolved == ssl_private || resolved.starts_with(&ssl_private) {
            continue;
        }
        let allowed_source = resolved.starts_with(&etc_root)
            || resolved.starts_with(&usr_root)
            || (network_only
                && allowed_resolve_run_dirs
                    .iter()
                    .any(|dir| resolved.starts_with(dir)));
        let metadata = match fs::metadata(&resolved) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !allowed_source || metadata.is_dir() != is_dir {
            continue;
        }
        args.extend([
            "--ro-bind".into(),
            resolved.to_string_lossy().into_owned(),
            format!("/etc/{entry}"),
        ]);
        if entry == "ssl" {
            let private_dir = resolved.join("private");
            // Mask even non-listable (e.g. 0700/0711 root-owned) ssl/private directories.
            if fs::symlink_metadata(&private_dir).is_ok_and(|metadata| metadata.is_dir()) {
                args.extend(["--tmpfs".into(), "/etc/ssl/private".into()]);
            }
        } else if entry == "xdg" {
            let autostart_dir = resolved.join("autostart");
            if fs::symlink_metadata(&autostart_dir).is_ok_and(|metadata| metadata.is_dir()) {
                args.extend(["--tmpfs".into(), "/etc/xdg/autostart".into()]);
            }
        }
    }
    Ok(args)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BwrapFeatures {
    pub disable_userns: bool,
    pub assert_userns_disabled: bool,
    pub tmp_overlay: bool,
    pub multi_uid: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_bwrap_args(
    cfg: &SandboxConfig,
    paths: &RuntimePaths,
    disp: &str,
    log: &mut Option<EngineLog>,
) -> Result<Vec<String>, String> {
    build_bwrap_args_with_features(cfg, paths, disp, BwrapFeatures::default(), log)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_bwrap_args_with_features(
    cfg: &SandboxConfig,
    paths: &RuntimePaths,
    disp: &str,
    features: BwrapFeatures,
    log: &mut Option<EngineLog>,
) -> Result<Vec<String>, String> {
    build_bwrap_args_with_hostname(cfg, paths, disp, DEFAULT_HOSTNAME, features, log)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn build_bwrap_args_with_hostname(
    cfg: &SandboxConfig,
    paths: &RuntimePaths,
    disp: &str,
    guest_hostname: &str,
    features: BwrapFeatures,
    log: &mut Option<EngineLog>,
) -> Result<Vec<String>, String> {
    build_bwrap_args_with_options(cfg, paths, disp, guest_hostname, features, &[], &[], log)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_bwrap_args_with_options(
    cfg: &SandboxConfig,
    paths: &RuntimePaths,
    disp: &str,
    guest_hostname: &str,
    features: BwrapFeatures,
    fuse_overlay_binds: &[(PathBuf, String)],
    staged_imports: &[(PathBuf, String)],
    log: &mut Option<EngineLog>,
) -> Result<Vec<String>, String> {
    let mut emit = |msg: &str| {
        if let Some(l) = log.as_mut() {
            l.line(msg);
        }
    };

    let push_bind = |args: &mut Vec<String>, flag: &str, src: &Path, dst: &str| {
        args.push(flag.to_string());
        args.push(src.to_string_lossy().into_owned());
        args.push(dst.to_string());
    };
    let share_enabled = cfg.share_folder && cfg.mode == SandboxMode::Rootfs;

    if (cfg.experimental_writable || cfg.experimental_sudo || features.multi_uid)
        && cfg.mode != SandboxMode::Rootfs
    {
        return Err(
            "Yazılabilir katman ve deneysel sudo yalnızca RootFS modunda kullanılabilir.".into(),
        );
    }

    let mut args: Vec<String> = vec!["--clearenv".into()];
    if features.multi_uid {
        // User namespace is pre-created via unshare(CLONE_NEWUSER) + newuidmap/newgidmap
        // with uid 0 mapped to host uid and 1..N mapped to subuid/subgid.
        args.extend([
            "--unshare-ipc".into(),
            "--unshare-pid".into(),
            "--unshare-uts".into(),
            "--unshare-cgroup-try".into(),
        ]);
    } else {
        let mapped_id = if cfg.experimental_sudo { "0" } else { "1000" };
        args.extend([
            "--unshare-all".into(),
            "--unshare-user".into(),
            "--uid".into(),
            mapped_id.into(),
            "--gid".into(),
            mapped_id.into(),
        ]);
        if features.disable_userns {
            args.push("--disable-userns".into());
            if features.assert_userns_disabled {
                args.push("--assert-userns-disabled".into());
            }
        }
    }

    args.extend([
        "--cap-drop".into(),
        "ALL".into(),
        "--hostname".into(),
        guest_hostname.to_string(),
    ]);

    let effective_writable = cfg.effective_writable_rootfs();

    if features.multi_uid {
        for cap in [
            "CAP_DAC_OVERRIDE",
            "CAP_DAC_READ_SEARCH",
            "CAP_FOWNER",
            "CAP_CHOWN",
            "CAP_SETUID",
            "CAP_SETGID",
            "CAP_FSETID",
            "CAP_KILL",
        ] {
            args.extend(["--cap-add".into(), cap.into()]);
        }
    } else if cfg.experimental_sudo {
        for cap in [
            "CAP_DAC_OVERRIDE",
            "CAP_DAC_READ_SEARCH",
            "CAP_FOWNER",
            "CAP_CHOWN",
            "CAP_FSETID",
            "CAP_KILL",
        ] {
            args.extend(["--cap-add".into(), cap.into()]);
        }
    } else if cfg.experimental_writable {
        for cap in ["CAP_DAC_OVERRIDE", "CAP_FOWNER", "CAP_CHOWN"] {
            args.extend(["--cap-add".into(), cap.into()]);
        }
    }

    match cfg.mode {
        SandboxMode::Rootfs => {
            reject_if_rootfs_symlink(&cfg.rootfs.join("etc"), "/etc")?;
            reject_if_rootfs_symlink(&cfg.rootfs.join("etc/machine-id"), "/etc/machine-id")?;
            reject_if_rootfs_symlink_except(
                &cfg.rootfs.join("etc/os-release"),
                "/etc/os-release",
                ALLOWED_OS_RELEASE_SYMLINKS,
            )?;
            if fs::symlink_metadata(cfg.rootfs.join("etc/os-release"))
                .is_ok_and(|m| m.file_type().is_symlink())
            {
                reject_if_rootfs_symlink(&cfg.rootfs.join("usr"), "/usr")?;
                reject_if_rootfs_symlink(&cfg.rootfs.join("usr/lib"), "/usr/lib")?;
                reject_if_rootfs_symlink(
                    &cfg.rootfs.join("usr/lib/os-release"),
                    "/usr/lib/os-release",
                )?;
            }
            reject_if_rootfs_symlink(&cfg.rootfs.join("var/lib/dbus"), "/var/lib/dbus")?;
            reject_if_rootfs_symlink(
                &cfg.rootfs.join("var/lib/dbus/machine-id"),
                "/var/lib/dbus/machine-id",
            )?;
            if effective_writable {
                if !fuse_overlay_binds.is_empty() {
                    // Fallback engine for older bwrap without --overlay-src:
                    // bind rootfs read-only and layer host-mounted fuse-overlayfs merged dirs on top.
                    push_bind(&mut args, "--ro-bind", &cfg.rootfs, "/");
                    for (merged_host, guest_target) in fuse_overlay_binds {
                        push_bind(&mut args, "--bind", merged_host, guest_target);
                    }
                    for masked_dir in
                        collect_unreadable_rootfs_mask_dirs(&cfg.rootfs, fuse_overlay_binds)
                    {
                        args.extend(["--tmpfs".into(), masked_dir]);
                    }
                } else if features.multi_uid && features.tmp_overlay {
                    // Option A: in-memory --tmp-overlay leaves zero subuid-owned files on host disk.
                    args.extend([
                        "--overlay-src".into(),
                        cfg.rootfs.to_string_lossy().into_owned(),
                        "--tmp-overlay".into(),
                        "/".into(),
                    ]);
                } else {
                    let overlay_upper = paths.overlay_dir.join("upper");
                    let overlay_work = paths.overlay_dir.join("work");
                    args.extend([
                        "--overlay-src".into(),
                        cfg.rootfs.to_string_lossy().into_owned(),
                        "--overlay".into(),
                        overlay_upper.to_string_lossy().into_owned(),
                        overlay_work.to_string_lossy().into_owned(),
                        "/".into(),
                    ]);
                }
            } else {
                push_bind(&mut args, "--ro-bind", &cfg.rootfs, "/");
            }
            for f in [
                "passwd",
                "group",
                "shadow",
                "nsswitch.conf",
                "hostname",
                "hosts",
            ] {
                reject_if_rootfs_symlink(&cfg.rootfs.join("etc").join(f), f)?;
            }
            // In writable / sudo RootFS mode (both single-UID and multi-UID), keep
            // /etc/{passwd,group,shadow} on the temporary writable overlay rather than
            // --ro-bind so apt/dpkg/adduser can manage system accounts without EROFS.
            let guest_etc_files: &[&str] = if effective_writable {
                &["nsswitch.conf", "hostname", "hosts"]
            } else {
                &[
                    "passwd",
                    "group",
                    "shadow",
                    "nsswitch.conf",
                    "hostname",
                    "hosts",
                ]
            };
            let use_mock_host_files = cfg.identity_mask || guest_hostname != DEFAULT_HOSTNAME;
            for &f in guest_etc_files {
                let src = if use_mock_host_files && matches!(f, "hostname" | "hosts") {
                    paths.etc_mock_dir.join(f)
                } else {
                    cfg.share_dir.join("guest-etc").join(f)
                };
                push_bind(&mut args, "--ro-bind", &src, &format!("/etc/{f}"));
            }
        }
        SandboxMode::Host => {
            args.extend(build_host_mount_args_with_options(
                Path::new("/"),
                cfg.net,
                cfg.identity_mask,
            )?);
            let use_mock_host_files = cfg.identity_mask || guest_hostname != DEFAULT_HOSTNAME;
            for f in ["passwd", "group", "nsswitch.conf", "hostname", "hosts"] {
                let src = if use_mock_host_files && matches!(f, "hostname" | "hosts") {
                    paths.etc_mock_dir.join(f)
                } else {
                    cfg.share_dir.join("guest-etc").join(f)
                };
                push_bind(&mut args, "--ro-bind", &src, &format!("/etc/{f}"));
            }
        }
    }

    push_bind(
        &mut args,
        "--ro-bind",
        &paths.etc_mock_dir.join("machine-id"),
        "/etc/machine-id",
    );
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.etc_mock_dir.join("os-release"),
        "/etc/os-release",
    );

    args.extend(["--dev".into(), "/dev".into()]);
    for dev in [
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
    ] {
        args.extend(["--dev-bind".into(), dev.into(), dev.into()]);
    }

    args.extend(["--proc".into(), "/proc".into()]);
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.proc_mock_dir.join("meminfo"),
        "/proc/meminfo",
    );
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.proc_mock_dir.join("cpuinfo"),
        "/proc/cpuinfo",
    );
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.proc_mock_dir.join("stat"),
        "/proc/stat",
    );

    args.extend(["--tmpfs".into(), "/sys".into()]);
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.sys_mock_dir.join("devices/system/cpu/online"),
        "/sys/devices/system/cpu/online",
    );
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.sys_mock_dir.join("devices/system/cpu/possible"),
        "/sys/devices/system/cpu/possible",
    );

    if cfg.mode == SandboxMode::Host {
        args.extend([
            "--dir".into(),
            "/home".into(),
            "--tmpfs".into(),
            "/home/safebox".into(),
        ]);
    } else {
        args.extend([
            "--tmpfs".into(),
            "/home".into(),
            "--dir".into(),
            "/home/safebox".into(),
        ]);
    }
    args.extend(["--dir".into(), "/home/safebox/.local/share".into()]);
    if !staged_imports.is_empty() {
        args.extend(["--dir".into(), "/home/safebox/Imported".into()]);
        for (staged_path, filename) in staged_imports {
            args.extend([
                "--ro-bind".into(),
                staged_path.to_string_lossy().into_owned(),
                format!("/home/safebox/Imported/{filename}"),
            ]);
        }
    } else if let Some(import_file) = cfg.import_files.first() {
        let filename = validate_import_filename(import_file)?;
        args.extend([
            "--dir".into(),
            "/home/safebox/Imported".into(),
            "--ro-bind".into(),
            paths.imported_file.to_string_lossy().into_owned(),
            format!("/home/safebox/Imported/{filename}"),
        ]);
    }
    args.extend([
        "--tmpfs".into(),
        "/tmp".into(),
        "--dir".into(),
        "/tmp/.X11-unix".into(),
    ]);
    if effective_writable {
        args.extend([
            "--dir".into(),
            "/var/tmp".into(),
            "--dir".into(),
            "/var/lib/dbus".into(),
        ]);
    } else {
        args.extend([
            "--tmpfs".into(),
            "/var".into(),
            "--dir".into(),
            "/var/tmp".into(),
            "--dir".into(),
            "/var/lib/dbus".into(),
            "--symlink".into(),
            "/run".into(),
            "/var/run".into(),
        ]);
    }
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.etc_mock_dir.join("machine-id"),
        "/var/lib/dbus/machine-id",
    );

    args.extend([
        "--tmpfs".into(),
        "/run".into(),
        "--dir".into(),
        "/run/dbus".into(),
        "--dir".into(),
        "/run/user/1000".into(),
        "--setenv".into(),
        "XDG_RUNTIME_DIR".into(),
        "/run/user/1000".into(),
    ]);
    if cfg.identity_mask || effective_writable {
        args.extend(["--dir".into(), "/run/safebox".into()]);
    }
    if cfg.identity_mask {
        push_bind(
            &mut args,
            "--ro-bind",
            &paths.etc_mock_dir.join("localtime"),
            "/run/safebox/utc.tzif",
        );
    }
    if effective_writable {
        push_bind(
            &mut args,
            "--ro-bind",
            &cfg.share_dir.join("guest-etc"),
            "/run/safebox/guest-etc",
        );
    }
    let guest_user = if cfg.experimental_sudo {
        "root"
    } else {
        "safebox"
    };
    let guest_path = if cfg.experimental_sudo {
        "/home/safebox/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    } else {
        "/home/safebox/.local/bin:/usr/local/bin:/usr/bin:/bin"
    };
    args.extend([
        "--dir".into(),
        "/home/safebox/.local/bin".into(),
        "--setenv".into(),
        "HOME".into(),
        "/home/safebox".into(),
        "--setenv".into(),
        "USER".into(),
        guest_user.into(),
        "--setenv".into(),
        "LOGNAME".into(),
        guest_user.into(),
        "--setenv".into(),
        "DISPLAY".into(),
        disp.to_string(),
        "--setenv".into(),
        "PATH".into(),
        guest_path.into(),
        "--setenv".into(),
        "SAFEBOX_SHARE".into(),
        if share_enabled { "1" } else { "0" }.into(),
        "--setenv".into(),
        "SAFEBOX_DESKTOP".into(),
        cfg.desktop.as_str().into(),
        "--setenv".into(),
        "SAFEBOX_MODE".into(),
        cfg.mode.as_str().into(),
        "--setenv".into(),
        "SAFEBOX_RESOLUTION".into(),
        cfg.resolution.clone(),
        "--chdir".into(),
        "/home/safebox".into(),
    ]);
    if effective_writable {
        args.extend([
            "--setenv".into(),
            "SAFEBOX_WRITABLE_ROOTFS".into(),
            "1".into(),
        ]);
    }
    if cfg.experimental_sudo {
        args.extend([
            "--setenv".into(),
            "SAFEBOX_EXPERIMENTAL_SUDO".into(),
            "1".into(),
            "--setenv".into(),
            "SHELL".into(),
            "/bin/bash".into(),
        ]);
    }
    if features.multi_uid {
        args.extend(["--setenv".into(), "SAFEBOX_MULTI_UID".into(), "1".into()]);
    }
    if cfg.landlock {
        args.extend(["--setenv".into(), "SAFEBOX_LANDLOCK".into(), "1".into()]);
        if cfg.strict_seccomp && !cfg.net && cfg.seccomp {
            args.extend([
                "--setenv".into(),
                "SAFEBOX_LANDLOCK_BLOCK_TCP".into(),
                "1".into(),
            ]);
        }
    }
    if cfg.non_dumpable {
        args.extend(["--setenv".into(), "SAFEBOX_NON_DUMPABLE".into(), "1".into()]);
    }
    if cfg.fullscreen {
        args.extend(["--setenv".into(), "SAFEBOX_FULLSCREEN".into(), "1".into()]);
    }

    if cfg.identity_mask {
        args.extend([
            "--setenv".into(),
            "SAFEBOX_IDENTITY_MASK".into(),
            "1".into(),
            "--setenv".into(),
            "SAFEBOX_LANG".into(),
            "C.UTF-8".into(),
            "--setenv".into(),
            "TZ".into(),
            "UTC".into(),
        ]);
    } else {
        let host_locale = env::var("LC_ALL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| {
                env::var("LC_MESSAGES")
                    .ok()
                    .filter(|v| !v.trim().is_empty())
            })
            .or_else(|| env::var("LANG").ok().filter(|v| !v.trim().is_empty()));
        let forwarded_lang = resolve_guest_lang(
            env::var("SAFEBOX_LANG").ok().as_deref(),
            host_locale.as_deref(),
        );
        if let Some(lang) = forwarded_lang.as_deref() {
            args.extend(["--setenv".into(), "SAFEBOX_LANG".into(), lang.into()]);
        }
        if let Some(layout) = resolve_guest_kb_layout(
            env::var("SAFEBOX_KB_LAYOUT").ok().as_deref(),
            forwarded_lang.as_deref(),
        ) {
            args.extend(["--setenv".into(), "SAFEBOX_KB_LAYOUT".into(), layout]);
        }
        if let Some(timezone) = resolve_guest_timezone(env::var("TZ").ok().as_deref()) {
            args.extend(["--setenv".into(), "TZ".into(), timezone]);
        }
    }

    push_bind(
        &mut args,
        "--ro-bind",
        &cfg.share_dir.join("guest-apps"),
        "/tmp/guest-apps",
    );
    push_bind(
        &mut args,
        "--ro-bind",
        &cfg.share_dir.join("safebox-guest-blocker"),
        "/home/safebox/.local/bin/safebox",
    );
    args.extend(["--die-with-parent".into(), "--new-session".into()]);

    if cfg.net {
        emit("[BİLGİ] Ağ namespace'i paylaşılıyor (Ana makine internet erişimi).");
        if !features.multi_uid {
            args.push("--share-net".into());
        }
        if cfg.mode == SandboxMode::Rootfs {
            reject_if_rootfs_symlink_except(
                &cfg.rootfs.join("etc/resolv.conf"),
                "/etc/resolv.conf",
                ALLOWED_RESOLV_CONF_SYMLINKS,
            )?;
            if let Some(host_resolv) = resolve_host_resolv_conf(Path::new("/")) {
                let rootfs_resolv = cfg.rootfs.join("etc/resolv.conf");
                if fs::symlink_metadata(&rootfs_resolv).is_ok_and(|m| m.file_type().is_symlink()) {
                    if let Ok(target) = fs::read_link(&rootfs_resolv) {
                        if let Some(file_name) = target.file_name().and_then(|n| n.to_str()) {
                            args.extend(["--dir".into(), "/run/systemd/resolve".into()]);
                            push_bind(
                                &mut args,
                                "--ro-bind",
                                &host_resolv,
                                &format!("/run/systemd/resolve/{file_name}"),
                            );
                        }
                    }
                } else {
                    push_bind(&mut args, "--ro-bind-try", &host_resolv, "/etc/resolv.conf");
                }
            }
        }
    } else {
        emit("[BİLGİ] Ağ namespace'i tamamen izole ediliyor (İnternet yok).");
        if cfg.mode == SandboxMode::Rootfs {
            reject_if_rootfs_symlink_except(
                &cfg.rootfs.join("etc/resolv.conf"),
                "/etc/resolv.conf",
                ALLOWED_RESOLV_CONF_SYMLINKS,
            )?;
            if let Ok(metadata) = fs::symlink_metadata(cfg.rootfs.join("etc/resolv.conf")) {
                if metadata.file_type().is_symlink() {
                    push_bind(
                        &mut args,
                        "--ro-bind-try",
                        Path::new("/dev/null"),
                        "/etc/resolv.conf",
                    );
                } else if metadata.is_file() {
                    push_bind(
                        &mut args,
                        "--ro-bind",
                        Path::new("/dev/null"),
                        "/etc/resolv.conf",
                    );
                }
            }
        }
        if features.multi_uid {
            args.push("--unshare-net".into());
        }
    }

    if cfg.audio {
        let host_runtime = env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", sys::current_uid())));
        let pulse_sock = host_runtime.join("pulse/native");
        let pipewire_sock = host_runtime.join("pipewire-0");
        if sys::is_socket_file(&pulse_sock) {
            emit("[BİLGİ] PulseAudio soketi bulundu");
            push_bind(
                &mut args,
                "--bind",
                &pulse_sock,
                "/run/user/1000/pulse/native",
            );
            args.extend([
                "--setenv".into(),
                "PULSE_SERVER".into(),
                "unix:/run/user/1000/pulse/native".into(),
            ]);
        } else if sys::is_socket_file(&pipewire_sock) {
            emit("[BİLGİ] PipeWire soketi bulundu");
            push_bind(
                &mut args,
                "--bind",
                &pipewire_sock,
                "/run/user/1000/pipewire-0",
            );
            args.extend([
                "--setenv".into(),
                "PIPEWIRE_REMOTE".into(),
                "/run/user/1000/pipewire-0".into(),
            ]);
        } else {
            emit("[UYARI] Aktif bir ses soketi bulunamadı!");
        }
    }

    if share_enabled {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let share_host = home.join("SafeBox-Paylasim");
        let euid = sys::current_euid();
        match fs::symlink_metadata(&share_host) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
                    return Err(format!(
                        "Paylaşım klasörü güvenli değil (symlink, dizin dışı veya farklı sahip reddedildi): {}",
                        share_host.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(&share_host).map_err(|e| {
                    format!(
                        "Paylaşım klasörü oluşturulamadı ({}): {e}",
                        share_host.display()
                    )
                })?;
            }
            Err(err) => {
                return Err(format!(
                    "Paylaşım klasörü doğrulanamadı ({}): {err}",
                    share_host.display()
                ));
            }
        }
        let share_fd = fs::OpenOptions::new()
            .read(true)
            .custom_flags(sys::O_DIRECTORY | sys::O_NOFOLLOW)
            .open(&share_host)
            .map_err(|e| {
                format!(
                    "Paylaşım klasörü güvenli biçimde açılamadı ({}): {e}",
                    share_host.display()
                )
            })?;
        let share_meta = share_fd.metadata().map_err(|e| {
            format!(
                "Paylaşım klasörü bilgisi okunamadı ({}): {e}",
                share_host.display()
            )
        })?;
        if !share_meta.is_dir() || share_meta.uid() != euid {
            return Err(format!(
                "Paylaşım klasörü sahibi veya türü doğrulanamadı: {}",
                share_host.display()
            ));
        }
        drop(share_fd);
        push_bind(&mut args, "--bind", &share_host, "/home/safebox/Paylasim");
        emit(&format!(
            "[BİLGİ] Paylaşım klasörü bağlandı: {} -> /home/safebox/Paylasim",
            share_host.display()
        ));
    } else if cfg.share_folder {
        emit("[UYARI] Yazılabilir paylaşım yalnızca RootFS modunda kullanılabilir.");
    } else {
        emit("[BİLGİ] Paylaşım klasörü kapalı.");
    }

    if cfg.quarantine_export {
        args.extend([
            "--dir".into(),
            "/home/safebox/Karantina-Cikis".into(),
            "--bind".into(),
            paths.quarantine_staging_dir.to_string_lossy().into_owned(),
            "/home/safebox/Karantina-Cikis".into(),
            "--setenv".into(),
            "SAFEBOX_QUARANTINE_EXPORT".into(),
            "1".into(),
        ]);
        emit("[BİLGİ] Kontrollü çıkış/karantina klasörü bağlandı: /home/safebox/Karantina-Cikis (kapanışta 0600/non-exec olarak ~/SafeBox-Karantina altına aktarılacak).");
    }

    let disp_num = disp.strip_prefix(':').unwrap_or(disp);
    let x11_sock = format!("/tmp/.X11-unix/X{disp_num}");
    args.extend(["--bind".into(), x11_sock.clone(), x11_sock]);
    push_bind(
        &mut args,
        "--ro-bind",
        &paths.xauthority,
        "/run/user/1000/Xauthority",
    );
    args.extend([
        "--setenv".into(),
        "XAUTHORITY".into(),
        "/run/user/1000/Xauthority".into(),
    ]);
    args.extend(["--info-fd".into(), "8".into()]);

    if cfg.seccomp {
        args.extend(["--seccomp".into(), "7".into()]);
    }

    let wallpaper = cfg.share_dir.join("safebox-wallpaper.xbm");
    if wallpaper.is_file() {
        push_bind(
            &mut args,
            "--ro-bind",
            &wallpaper,
            "/home/safebox/.local/share/safebox-wallpaper.xbm",
        );
    }
    let wallpaper_png = cfg.share_dir.join("safebox-wallpaper.png");
    if wallpaper_png.is_file() {
        push_bind(
            &mut args,
            "--ro-bind",
            &wallpaper_png,
            "/home/safebox/.local/share/safebox-wallpaper.png",
        );
    }

    if let Some((icon_src, icon_guest_dst)) = resolve_safebox_icon(&cfg.share_dir) {
        push_bind(&mut args, "--ro-bind", &icon_src, icon_guest_dst);
    }

    let landlock_helper = cfg.share_dir.join("guest_landlock.py");
    if landlock_helper.is_file() {
        push_bind(
            &mut args,
            "--ro-bind",
            &landlock_helper,
            "/home/safebox/.local/bin/guest_landlock.py",
        );
    }

    push_bind(
        &mut args,
        "--ro-bind",
        &cfg.share_dir.join("guest-init"),
        "/home/safebox/.local/bin/guest-init",
    );
    args.push("/home/safebox/.local/bin/guest-init".into());
    Ok(args)
}

fn collect_unreadable_rootfs_mask_dirs(
    rootfs: &Path,
    fuse_overlay_binds: &[(PathBuf, String)],
) -> Vec<String> {
    let mut masked = Vec::new();
    for top in ["root", "etc", "usr", "var", "opt", "srv", "mnt", "media"] {
        let guest_path = format!("/{top}");
        if fuse_overlay_binds.iter().any(|(_, dst)| dst == &guest_path) {
            continue;
        }
        let dir = rootfs.join(top);
        if fs::symlink_metadata(&dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
            && fs::read_dir(&dir).is_err()
        {
            masked.push(guest_path);
        }
    }
    for sub in [
        "etc/ssl/private",
        "etc/polkit-1/localauthority",
        "var/cache/ldconfig",
        "var/cache/apt/archives/partial",
        "var/lib/apt/lists/partial",
        "var/lib/polkit-1",
        "var/lib/private",
    ] {
        let dir = rootfs.join(sub);
        if fs::symlink_metadata(&dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
            && fs::read_dir(&dir).is_err()
        {
            masked.push(format!("/{sub}"));
        }
    }
    masked
}

fn is_valid_safebox_icon_file(path: &Path, is_svg: bool) -> bool {
    const MAX_ICON_BYTES: u64 = 4 * 1024 * 1024;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink()
        || !meta.is_file()
        || meta.len() == 0
        || meta.len() > MAX_ICON_BYTES
    {
        return false;
    }
    if is_svg {
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return false;
        };
        !text.contains('\0')
            && text.contains("<svg")
            && (text.contains("</svg>") || text.contains("/>"))
    } else {
        if meta.len() < 8 {
            return false;
        }
        let Ok(mut file) = fs::File::open(path) else {
            return false;
        };
        let mut sig = [0u8; 8];
        std::io::Read::read_exact(&mut file, &mut sig).is_ok() && &sig == b"\x89PNG\r\n\x1a\n"
    }
}

fn resolve_safebox_icon(share_dir: &Path) -> Option<(PathBuf, &'static str)> {
    let mut candidates: Vec<(PathBuf, &'static str)> = vec![(
        share_dir.join("safebox.svg"),
        "/home/safebox/.local/share/safebox-icon.svg",
    )];
    if let Some(share_parent) = share_dir.parent() {
        candidates.push((
            share_parent.join("icons/hicolor/scalable/apps/safebox.svg"),
            "/home/safebox/.local/share/safebox-icon.svg",
        ));
    }
    candidates.push((
        share_dir.join("safebox.png"),
        "/home/safebox/.local/share/safebox-icon.png",
    ));
    if let Some(share_parent) = share_dir.parent() {
        for size in ["128x128", "64x64", "48x48"] {
            candidates.push((
                share_parent.join(format!("icons/hicolor/{size}/apps/safebox.png")),
                "/home/safebox/.local/share/safebox-icon.png",
            ));
        }
    }
    candidates
        .into_iter()
        .find(|(path, dst)| is_valid_safebox_icon_file(path, dst.ends_with(".svg")))
}

fn resolve_guest_lang(safebox_lang: Option<&str>, host_lang: Option<&str>) -> Option<String> {
    let valid_locale = |raw: &str| {
        let s = raw.trim();
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    if let Some(raw) = safebox_lang.filter(|s| valid_locale(s)) {
        return Some(raw.trim().to_string());
    }
    if host_lang.is_some_and(|l| l.trim().starts_with("tr_")) {
        return Some("tr_TR.UTF-8".to_string());
    }
    None
}

fn resolve_guest_kb_layout(
    safebox_layout: Option<&str>,
    forwarded_lang: Option<&str>,
) -> Option<String> {
    let valid_layout = |raw: &str| {
        let s = raw.trim();
        !s.is_empty()
            && s.len() <= 16
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    if let Some(raw) = safebox_layout.filter(|s| valid_layout(s)) {
        return Some(raw.trim().to_string());
    }
    if forwarded_lang.is_some_and(|l| l.starts_with("tr_")) {
        return Some("tr".to_string());
    }
    None
}

fn parse_cpu_list(spec: &str) -> Result<Vec<usize>, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("empty CPU list".into());
    }
    let mut cpus = Vec::new();
    for part in trimmed.split(',') {
        let token = part.trim();
        if token.is_empty() {
            return Err(format!("invalid empty token in CPU list: {spec}"));
        }
        if let Some((start_s, end_s)) = token.split_once('-') {
            let start = start_s
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("invalid CPU range start: {token}"))?;
            let end = end_s
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("invalid CPU range end: {token}"))?;
            if end < start {
                return Err(format!("reversed CPU range: {token}"));
            }
            cpus.extend(start..=end);
        } else {
            let cpu = token
                .parse::<usize>()
                .map_err(|_| format!("invalid CPU id: {token}"))?;
            cpus.push(cpu);
        }
    }
    cpus.sort_unstable();
    cpus.dedup();
    if cpus.is_empty() {
        return Err("no CPUs parsed".into());
    }
    Ok(cpus)
}

fn format_cpu_list(cpus: &[usize]) -> String {
    if cpus.is_empty() {
        return String::from("0");
    }
    let mut parts = Vec::new();
    let mut start = cpus[0];
    let mut prev = cpus[0];

    for &cpu in &cpus[1..] {
        if cpu == prev + 1 {
            prev = cpu;
        } else {
            parts.push(if start == prev {
                start.to_string()
            } else {
                format!("{start}-{prev}")
            });
            start = cpu;
            prev = cpu;
        }
    }
    parts.push(if start == prev {
        start.to_string()
    } else {
        format!("{start}-{prev}")
    });
    parts.join(",")
}

fn parse_cpus_allowed_from_status(proc_status_path: &Path) -> Option<Vec<usize>> {
    let raw = fs::read_to_string(proc_status_path).ok()?;
    for line in raw.lines() {
        if let Some((key, val)) = line.split_once(':') {
            if key.trim() == "Cpus_allowed_list" {
                return parse_cpu_list(val).ok();
            }
        }
    }
    None
}

pub(crate) fn resolve_cpu_affinity(
    proc_status_path: &Path,
    requested_cores: u32,
    fallback_cores: usize,
) -> (usize, String) {
    if let Some(allowed) = parse_cpus_allowed_from_status(proc_status_path) {
        let host_avail = allowed.len().max(1);
        let effective = usize::try_from(requested_cores)
            .unwrap_or(host_avail)
            .min(host_avail)
            .max(1);
        let affinity = format_cpu_list(&allowed[..effective]);
        return (effective, affinity);
    }

    let host_fallback = fallback_cores.max(1);
    let effective = usize::try_from(requested_cores)
        .unwrap_or(host_fallback)
        .min(host_fallback)
        .max(1);
    let fallback_list: Vec<usize> = (0..effective).collect();
    (effective, format_cpu_list(&fallback_list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{validate_rootfs, DesktopEnvironment};
    use std::os::unix::fs::PermissionsExt;
    use std::process;

    #[test]
    fn bwrap_args_include_hardening_and_seccomp() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_args_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            import_files: Vec::new(),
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
        assert!(args.contains(&"--unshare-all".to_string()));
        assert!(args.contains(&"--unshare-user".to_string()));
        assert!(args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        assert!(!args.contains(&"--share-net".to_string()));
        assert!(args.windows(2).any(|w| w == ["--seccomp", "7"]));
        assert!(args.windows(2).any(|w| w == ["--info-fd", "8"]));
        assert!(args
            .windows(3)
            .any(|w| w[0] == "--ro-bind" && w[2] == "/sys/devices/system/cpu/possible"));
        assert!(args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_RESOLUTION", "1280x720"]));
        assert!(args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_MODE", "rootfs"]));
        assert!(args.windows(3).any(|w| {
            w[0] == "--ro-bind"
                && w[1].ends_with("/safebox-wallpaper.xbm")
                && w[2] == "/home/safebox/.local/share/safebox-wallpaper.xbm"
        }));
        assert_eq!(
            resolve_guest_lang(None, Some("tr_TR.UTF-8")),
            Some("tr_TR.UTF-8".into())
        );
        assert_eq!(
            resolve_guest_kb_layout(None, Some("tr_TR.UTF-8")),
            Some("tr".into())
        );
        assert_eq!(resolve_guest_lang(None, Some("en_US.UTF-8")), None);
        assert_eq!(
            resolve_guest_lang(Some("bad;rm"), Some("en_US.UTF-8")),
            None
        );
        assert!(args
            .iter()
            .any(|a| a == "/home/safebox/.local/bin/guest-init"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn host_mode_mounts_read_only_system_without_home_or_shadow() {
        let tmp = std::env::temp_dir().join(format!("safebox_host_args_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Host,
            desktop: DesktopEnvironment::Auto,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: true,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("unused-rootfs"),
            share_dir: share_dir.clone(),
            import_files: Vec::new(),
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

        assert!(args
            .windows(3)
            .any(|args| args == ["--ro-bind", "/usr", "/usr"]));
        assert!(args.windows(3).any(|args| {
            args[0] == "--ro-bind"
                && args[1] == share_dir.join("guest-init").to_string_lossy()
                && args[2] == "/home/safebox/.local/bin/guest-init"
        }));
        assert!(args
            .windows(2)
            .any(|args| args == ["--tmpfs", "/home/safebox"]));
        assert!(args
            .windows(2)
            .any(|args| args == ["--dir", "/tmp/.X11-unix"]));
        assert!(args
            .windows(3)
            .any(|args| args == ["--setenv", "SAFEBOX_SHARE", "0"]));
        assert!(!args.iter().any(|arg| arg.contains("SafeBox-Paylasim")));
        let share_icons_dir = share_dir.parent().map(|p| p.join("icons"));
        for mount in args.windows(3) {
            if matches!(
                mount[0].as_str(),
                "--ro-bind" | "--bind" | "--ro-bind-try" | "--bind-try" | "--dev-bind"
            ) {
                let source = Path::new(&mount[1]);
                assert!(
                    !source.starts_with("/home")
                        || source.starts_with(&share_dir)
                        || share_icons_dir
                            .as_ref()
                            .is_some_and(|icons| source.starts_with(icons)),
                    "host home bound: {mount:?}"
                );
                assert_ne!(source, Path::new("/root"), "host root bound: {mount:?}");
                assert_ne!(
                    source,
                    Path::new("/etc/shadow"),
                    "host shadow bound: {mount:?}"
                );
                assert_ne!(
                    source,
                    Path::new("/etc/gshadow"),
                    "host gshadow bound: {mount:?}"
                );
                assert_ne!(mount[2], "/etc/shadow", "shadow path mounted: {mount:?}");
                assert_ne!(mount[2], "/etc/gshadow", "gshadow path mounted: {mount:?}");
            }
        }
        assert!(args.contains(&"--unshare-all".to_string()));
        assert!(args.contains(&"--unshare-user".to_string()));
        assert!(args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        assert!(!args.contains(&"--share-net".to_string()));
        assert!(args.windows(2).any(|args| args == ["--seccomp", "7"]));
        assert!(args.windows(3).any(|args| {
            args[0] == "--ro-bind"
                && args[1] == share_dir.join("guest-etc/hosts").to_string_lossy()
                && args[2] == "/etc/hosts"
        }));
        assert!(args
            .windows(3)
            .any(|args| args == ["--symlink", "/run", "/var/run"]));
        assert!(!args.iter().any(|arg| arg == "/etc/resolv.conf"));
        assert!(!args.iter().any(|arg| arg == "/tmp/.X11-unix/X0"));
        assert!(!args.iter().any(|arg| arg == "/dev/dri"));
        assert!(!args.iter().any(|arg| arg.starts_with("/dev/nvidia")));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn host_mounts_skip_missing_optional_etc_paths() {
        let tmp =
            std::env::temp_dir().join(format!("safebox_host_optional_mounts_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        for path in ["usr", "bin", "sbin", "lib", "etc"] {
            fs::create_dir_all(tmp.join(path)).unwrap();
        }
        fs::write(tmp.join("etc/hosts"), "127.0.0.1 localhost\n").unwrap();

        let args = build_host_mount_args(&tmp, false).unwrap();
        assert!(args
            .windows(3)
            .any(|args| args == ["--ro-bind", tmp.join("usr").to_str().unwrap(), "/usr"]));
        assert!(!args.iter().any(|arg| arg == "/etc/hosts"));
        for missing in [
            "/etc/localtime",
            "/etc/timezone",
            "/etc/gtk-4.0",
            "/etc/gtk-3.0",
            "/etc/alternatives",
            "/etc/ssl",
        ] {
            assert!(
                !args.iter().any(|arg| arg == missing),
                "unexpected {missing}"
            );
        }

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn host_timezone_mounts_are_unique_and_skip_invalid_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp =
            std::env::temp_dir().join(format!("safebox_host_timezone_mounts_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        for path in ["usr/share/zoneinfo", "bin", "sbin", "lib", "etc"] {
            fs::create_dir_all(tmp.join(path)).unwrap();
        }
        fs::write(tmp.join("usr/share/zoneinfo/UTC"), "timezone data").unwrap();
        symlink(
            tmp.join("usr/share/zoneinfo/UTC"),
            tmp.join("etc/localtime"),
        )
        .unwrap();
        fs::write(tmp.join("etc/timezone"), "Etc/UTC\n").unwrap();

        let args = build_host_mount_args(&tmp, false).unwrap();
        for target in ["/etc/localtime", "/etc/timezone"] {
            assert_eq!(
                args.windows(3).filter(|mount| mount[2] == target).count(),
                1,
                "expected exactly one mount for {target}: {args:?}"
            );
        }

        fs::remove_file(tmp.join("etc/timezone")).unwrap();
        symlink("missing-timezone", tmp.join("etc/timezone")).unwrap();
        let args = build_host_mount_args(&tmp, false).unwrap();
        assert!(args.windows(3).any(|mount| mount[2] == "/etc/localtime"));
        assert!(!args.iter().any(|arg| arg == "/etc/timezone"));

        fs::remove_file(tmp.join("etc/timezone")).unwrap();
        fs::remove_file(tmp.join("etc/localtime")).unwrap();
        symlink("missing-zoneinfo", tmp.join("etc/localtime")).unwrap();
        symlink("missing-timezone", tmp.join("etc/timezone")).unwrap();
        let args = build_host_mount_args(&tmp, false).unwrap();
        assert!(
            !args
                .iter()
                .any(|arg| matches!(arg.as_str(), "/etc/localtime" | "/etc/timezone")),
            "broken timezone symlinks must not be mounted: {args:?}"
        );

        fs::remove_file(tmp.join("etc/localtime")).unwrap();
        fs::remove_file(tmp.join("etc/timezone")).unwrap();
        symlink("timezone-loop", tmp.join("etc/localtime")).unwrap();
        symlink("localtime", tmp.join("etc/timezone-loop")).unwrap();
        symlink("timezone", tmp.join("etc/localtime-loop")).unwrap();
        fs::remove_file(tmp.join("etc/localtime")).unwrap();
        symlink("localtime-loop", tmp.join("etc/localtime")).unwrap();
        symlink("localtime-loop", tmp.join("etc/timezone")).unwrap();

        let args = build_host_mount_args(&tmp, false).unwrap();
        assert!(
            !args
                .iter()
                .any(|arg| matches!(arg.as_str(), "/etc/localtime" | "/etc/timezone")),
            "broken and looping timezone links must not be mounted: {args:?}"
        );

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn guest_timezone_environment_is_trimmed_and_rejects_empty_or_multiline_values() {
        assert_eq!(
            resolve_guest_timezone(Some("  Europe/Istanbul  ")),
            Some("Europe/Istanbul".into())
        );
        assert_eq!(resolve_guest_timezone(None), None);
        assert_eq!(resolve_guest_timezone(Some(" \t ")), None);
        assert_eq!(resolve_guest_timezone(Some("UTC\nTZ=bad")), None);
        assert_eq!(resolve_guest_timezone(Some("UTC\r")), None);
        assert_eq!(resolve_guest_timezone(Some("UTC\0")), None);
    }

    #[test]
    fn validate_rootfs_requires_marker_bash_and_xfce() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_rootfs_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("bin")).unwrap();
        fs::create_dir_all(tmp.join("usr/bin")).unwrap();

        assert!(!validate_rootfs(&tmp));
        fs::write(tmp.join(".safebox-rootfs-complete"), b"").unwrap();
        assert!(!validate_rootfs(&tmp));

        for p in [tmp.join("bin/bash"), tmp.join("usr/bin/xfce4-session")] {
            fs::write(&p, b"#!/bin/sh\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(validate_rootfs(&tmp));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cpu_list_parser_and_dynamic_affinity_selection() {
        assert_eq!(parse_cpu_list("0-3"), Ok(vec![0, 1, 2, 3]));
        assert_eq!(parse_cpu_list("2-5,8"), Ok(vec![2, 3, 4, 5, 8]));
        assert_eq!(parse_cpu_list("1,3,5"), Ok(vec![1, 3, 5]));
        assert_eq!(parse_cpu_list("2-3,6,8-9"), Ok(vec![2, 3, 6, 8, 9]));
        assert!(parse_cpu_list("").is_err());
        assert!(parse_cpu_list("5-2").is_err());

        let tmp = std::env::temp_dir().join(format!("safebox_unit_cpulist_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let status_ranges = tmp.join("status_ranges");
        fs::write(
            &status_ranges,
            "Name:\tbash\nCpus_allowed_list:\t2-3,6,8-9\n",
        )
        .unwrap();
        assert_eq!(
            resolve_cpu_affinity(&status_ranges, 3, 8),
            (3, "2-3,6".to_string())
        );
        assert_eq!(
            resolve_cpu_affinity(&status_ranges, 8, 8),
            (5, "2-3,6,8-9".to_string())
        );

        let status_sparse = tmp.join("status_sparse");
        fs::write(&status_sparse, "Cpus_allowed_list:\t1,3,5\n").unwrap();
        assert_eq!(
            resolve_cpu_affinity(&status_sparse, 2, 8),
            (2, "1,3".to_string())
        );

        let status_contiguous = tmp.join("status_contig");
        fs::write(&status_contiguous, "Cpus_allowed_list:\t0-3\n").unwrap();
        assert_eq!(
            resolve_cpu_affinity(&status_contiguous, 1, 4),
            (1, "0".to_string())
        );
        assert_eq!(
            resolve_cpu_affinity(&status_contiguous, 4, 4),
            (4, "0-3".to_string())
        );

        let missing_status = tmp.join("does_not_exist");
        assert_eq!(
            resolve_cpu_affinity(&missing_status, 2, 4),
            (2, "0-1".to_string())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn host_mounts_reject_sensitive_etc_and_run_symlink_escapes() {
        let tmp = std::env::temp_dir().join(format!("safebox_host_escape_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        for path in [
            "usr",
            "bin",
            "sbin",
            "lib",
            "etc/ssl/certs",
            "etc/ssl/private",
            "etc/sudoers.d",
            "etc/ssh",
            "home/victim",
            "run/user/1000",
            "run/systemd/resolve",
        ] {
            fs::create_dir_all(tmp.join(path)).unwrap();
        }
        fs::write(tmp.join("home/victim/secret"), "SECRET").unwrap();
        fs::write(tmp.join("etc/shadow-"), "root:*:19000:0:99999:7:::\n").unwrap();
        fs::write(tmp.join("run/user/1000/secret"), "TOKEN").unwrap();
        fs::write(
            tmp.join("run/systemd/resolve/stub-resolv.conf"),
            "nameserver 127.0.0.53\n",
        )
        .unwrap();

        // Symlink /etc/hosts -> /etc/shadow- and /etc/xdg -> /home/victim and /etc/resolv.conf -> /run/user/1000/secret
        std::os::unix::fs::symlink(tmp.join("etc/shadow-"), tmp.join("etc/hosts")).unwrap();
        std::os::unix::fs::symlink(tmp.join("home/victim"), tmp.join("etc/xdg")).unwrap();
        std::os::unix::fs::symlink(
            tmp.join("run/user/1000/secret"),
            tmp.join("etc/resolv.conf"),
        )
        .unwrap();

        let args = build_host_mount_args(&tmp, true).unwrap();
        for forbidden in ["/etc/hosts", "/etc/xdg", "/etc/resolv.conf"] {
            assert!(
                !args.windows(3).any(|w| w[2] == forbidden),
                "escaped symlink was mounted at {forbidden}: {args:?}"
            );
        }
        // Non-listable (0711/0700) /etc/ssl/private on host is still masked with --tmpfs
        fs::set_permissions(
            tmp.join("etc/ssl/private"),
            fs::Permissions::from_mode(0o711),
        )
        .unwrap();
        let args_711 = build_host_mount_args(&tmp, false).unwrap();
        assert!(args_711
            .windows(2)
            .any(|w| w == ["--tmpfs", "/etc/ssl/private"]));
        fs::set_permissions(
            tmp.join("etc/ssl/private"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        // Valid /etc/resolv.conf -> /run/systemd/resolve/stub-resolv.conf is mounted only when network=true
        let _ = fs::remove_file(tmp.join("etc/resolv.conf"));
        std::os::unix::fs::symlink(
            tmp.join("run/systemd/resolve/stub-resolv.conf"),
            tmp.join("etc/resolv.conf"),
        )
        .unwrap();
        let net_off = build_host_mount_args(&tmp, false).unwrap();
        assert!(!net_off.iter().any(|a| a == "/etc/resolv.conf"));
        let net_on = build_host_mount_args(&tmp, true).unwrap();
        assert!(net_on.windows(3).any(|w| w[2] == "/etc/resolv.conf"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rootfs_mode_masks_resolv_conf_when_network_disabled() {
        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_resolv_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        fs::write(rootfs.join("etc/resolv.conf"), "nameserver 8.8.8.8\n").unwrap();
        fs::write(rootfs.join("etc/localtime"), "rootfs timezone data").unwrap();
        fs::write(rootfs.join("etc/timezone"), "Etc/UTC\n").unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 1,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs,
            share_dir,
            import_files: Vec::new(),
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
        assert!(args
            .windows(3)
            .any(|w| w == ["--ro-bind", "/dev/null", "/etc/resolv.conf"]));
        assert!(
            !args.windows(3).any(|w| {
                w[0] == "--ro-bind" && matches!(w[2].as_str(), "/etc/localtime" | "/etc/timezone")
            }),
            "rootfs already provides its own timezone files; do not bind over read-only rootfs"
        );
        assert!(args
            .windows(3)
            .any(|w| w == ["--symlink", "/run", "/var/run"]));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn host_mounts_mask_etc_xdg_autostart_with_tmpfs() {
        let tmp =
            std::env::temp_dir().join(format!("safebox_host_xdg_autostart_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        for path in ["usr", "bin", "sbin", "lib", "etc/xdg/autostart"] {
            fs::create_dir_all(tmp.join(path)).unwrap();
        }
        fs::write(
            tmp.join("etc/xdg/autostart/deja-dup-monitor.desktop"),
            "[Desktop Entry]\nName=Backup\n",
        )
        .unwrap();

        let args = build_host_mount_args(&tmp, false).unwrap();
        let xdg_bind_pos = args
            .windows(3)
            .position(|w| w[0] == "--ro-bind" && w[2] == "/etc/xdg")
            .expect("/etc/xdg should be bound");
        let autostart_mask_pos = args
            .windows(2)
            .position(|w| w == ["--tmpfs", "/etc/xdg/autostart"])
            .expect("/etc/xdg/autostart should be masked with tmpfs");
        assert!(
            autostart_mask_pos > xdg_bind_pos,
            "autostart mask must follow /etc/xdg bind: {args:?}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rootfs_rejects_etc_symlinks_and_masks_symlink_resolv_conf() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_sym_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let passwd_target = tmp.join("outside_passwd");
        fs::write(&passwd_target, "x").unwrap();
        symlink(&passwd_target, rootfs.join("etc/passwd")).unwrap();

        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 1,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: rootfs.clone(),
            share_dir,
            import_files: Vec::new(),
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
        let err = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap_err();
        assert!(err.contains("sembolik bağlantı"), "err={err}");

        fs::remove_file(rootfs.join("etc/passwd")).unwrap();
        fs::write(rootfs.join("etc/passwd"), "").unwrap();
        symlink(
            "../run/systemd/resolve/stub-resolv.conf",
            rootfs.join("etc/resolv.conf"),
        )
        .unwrap();
        let args = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap();
        assert!(
            args.windows(3)
                .any(|w| w == ["--ro-bind-try", "/dev/null", "/etc/resolv.conf"]),
            "symlinked resolv.conf must be masked with --ro-bind-try: {args:?}"
        );

        // Allowed internal os-release symlinks succeed; arbitrary/escaping targets fail.
        fs::create_dir_all(rootfs.join("usr/lib")).unwrap();
        fs::write(rootfs.join("usr/lib/os-release"), "ID=ubuntu\n").unwrap();
        for allowed in ["../usr/lib/os-release", "/usr/lib/os-release"] {
            let _ = fs::remove_file(rootfs.join("etc/os-release"));
            symlink(allowed, rootfs.join("etc/os-release")).unwrap();
            assert!(
                build_bwrap_args(&cfg, &paths, ":10", &mut log).is_ok(),
                "expected allowed os-release symlink {allowed} to succeed"
            );
        }
        for denied in ["../../outside", "/etc/shadow"] {
            let _ = fs::remove_file(rootfs.join("etc/os-release"));
            symlink(denied, rootfs.join("etc/os-release")).unwrap();
            let err = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap_err();
            assert!(
                err.contains("sembolik bağlantı"),
                "expected rejection for os-release -> {denied}, got {err}"
            );
        }
        let _ = fs::remove_file(rootfs.join("etc/os-release"));

        // Allowed systemd-resolved symlinks succeed in both net=true and net=false; arbitrary fail.
        let mut net_cfg = cfg.clone();
        net_cfg.net = true;
        for allowed in [
            "../run/systemd/resolve/stub-resolv.conf",
            "/run/systemd/resolve/resolv.conf",
        ] {
            let _ = fs::remove_file(rootfs.join("etc/resolv.conf"));
            symlink(allowed, rootfs.join("etc/resolv.conf")).unwrap();
            assert!(
                build_bwrap_args(&cfg, &paths, ":10", &mut log).is_ok(),
                "expected allowed resolv.conf symlink {allowed} with net=false"
            );
            assert!(
                build_bwrap_args(&net_cfg, &paths, ":10", &mut log).is_ok(),
                "expected allowed resolv.conf symlink {allowed} with net=true"
            );
        }
        let _ = fs::remove_file(rootfs.join("etc/resolv.conf"));
        symlink("../../etc/shadow", rootfs.join("etc/resolv.conf")).unwrap();
        assert!(build_bwrap_args(&cfg, &paths, ":10", &mut log)
            .unwrap_err()
            .contains("sembolik bağlantı"));
        assert!(build_bwrap_args(&net_cfg, &paths, ":10", &mut log)
            .unwrap_err()
            .contains("sembolik bağlantı"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn share_folder_rejects_symlink_target() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("safebox_share_sym_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fake_home = tmp.join("home");
        let victim_dir = tmp.join("victim_ssh");
        fs::create_dir_all(&fake_home).unwrap();
        fs::create_dir_all(&victim_dir).unwrap();
        symlink(&victim_dir, fake_home.join("SafeBox-Paylasim")).unwrap();

        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 1,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: true,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir,
            import_files: Vec::new(),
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

        let prev_home = env::var_os("HOME");
        env::set_var("HOME", &fake_home);
        let mut log = None;
        let res = build_bwrap_args(&cfg, &paths, ":10", &mut log);
        match prev_home {
            Some(v) => env::set_var("HOME", v),
            None => env::remove_var("HOME"),
        }
        let err = res.unwrap_err();
        assert!(err.contains("Paylaşım klasörü güvenli değil"), "err={err}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn experimental_writable_uses_overlay_and_caps_only_when_enabled() {
        let tmp = std::env::temp_dir().join(format!("safebox_ovl_args_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("rootfs/etc")).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let default_cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            share_dir: share_dir.clone(),
            import_files: Vec::new(),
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
        let default_args = build_bwrap_args(&default_cfg, &paths, ":10", &mut log).unwrap();
        assert!(!default_args.iter().any(|a| a == "--overlay"));
        assert!(!default_args.iter().any(|a| a == "--overlay-src"));
        assert!(!default_args.iter().any(|a| a == "--cap-add"));
        assert!(default_args.windows(2).any(|w| w == ["--tmpfs", "/var"]));

        let mut writable_cfg = default_cfg.clone();
        writable_cfg.experimental_writable = true;
        let writable_args = build_bwrap_args(&writable_cfg, &paths, ":10", &mut log).unwrap();
        assert!(writable_args
            .windows(2)
            .any(|w| w == ["--overlay-src", tmp.join("rootfs").to_str().unwrap()]));
        assert!(writable_args.windows(4).any(|w| {
            w == [
                "--overlay",
                paths.overlay_dir.join("upper").to_str().unwrap(),
                paths.overlay_dir.join("work").to_str().unwrap(),
                "/",
            ]
        }));
        assert!(writable_args
            .windows(2)
            .any(|w| w == ["--cap-add", "CAP_DAC_OVERRIDE"]));
        assert!(writable_args
            .windows(2)
            .any(|w| w == ["--cap-add", "CAP_FOWNER"]));
        assert!(writable_args
            .windows(2)
            .any(|w| w == ["--cap-add", "CAP_CHOWN"]));
        assert!(writable_args.windows(2).any(|w| w == ["--uid", "1000"]));
        assert!(!writable_args.windows(2).any(|w| w == ["--tmpfs", "/var"]));

        let mut host_writable_cfg = writable_cfg.clone();
        host_writable_cfg.mode = SandboxMode::Host;
        assert!(build_bwrap_args(&host_writable_cfg, &paths, ":10", &mut log).is_err());

        let mut sudo_cfg = default_cfg;
        sudo_cfg.experimental_sudo = true;
        sudo_cfg.import_files = vec![PathBuf::from("/tmp/sample-import.txt")];
        let sudo_args = build_bwrap_args(&sudo_cfg, &paths, ":10", &mut log).unwrap();
        assert!(sudo_args.windows(2).any(|w| w == ["--uid", "0"]));
        assert!(sudo_args.windows(2).any(|w| w == ["--gid", "0"]));
        assert!(sudo_args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        for cap in [
            "CAP_DAC_OVERRIDE",
            "CAP_DAC_READ_SEARCH",
            "CAP_FOWNER",
            "CAP_CHOWN",
            "CAP_FSETID",
            "CAP_KILL",
        ] {
            assert!(
                sudo_args.windows(2).any(|w| w == ["--cap-add", cap]),
                "missing guest-root cap {cap}"
            );
        }
        assert!(sudo_args
            .windows(2)
            .any(|w| w == ["--overlay-src", sudo_cfg.rootfs.to_str().unwrap()]));
        assert!(sudo_args.contains(&"--overlay".to_string()));
        assert!(!sudo_args.windows(2).any(|w| w == ["--tmpfs", "/var"]));
        assert!(sudo_args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_WRITABLE_ROOTFS", "1"]));
        assert!(sudo_args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_EXPERIMENTAL_SUDO", "1"]));
        assert!(sudo_args
            .windows(3)
            .any(|w| w == ["--setenv", "USER", "root"]));
        assert!(sudo_args
            .windows(3)
            .any(|w| w == ["--setenv", "LOGNAME", "root"]));
        assert!(sudo_args
            .windows(3)
            .any(|w| w == ["--setenv", "SHELL", "/bin/bash"]));
        assert!(sudo_args.windows(3).any(|w| {
            w[0] == "--setenv"
                && w[1] == "PATH"
                && w[2].contains("/usr/local/sbin")
                && w[2].contains("/usr/sbin")
                && w[2].contains("/sbin")
        }));
        assert!(default_args.windows(3).any(|w| {
            w == [
                "--setenv",
                "PATH",
                "/home/safebox/.local/bin:/usr/local/bin:/usr/bin:/bin",
            ]
        }));
        for omitted in ["/etc/passwd", "/etc/group", "/etc/shadow"] {
            assert!(
                !sudo_args.windows(3).any(|w| w[2] == omitted),
                "single-UID sudo mode must leave {omitted} writable on overlay"
            );
            assert!(
                !writable_args.windows(3).any(|w| w[2] == omitted),
                "writable mode must leave {omitted} writable on overlay"
            );
        }
        assert!(sudo_args
            .windows(3)
            .any(|w| w[0] == "--ro-bind" && w[2] == "/run/safebox/guest-etc"));
        // Host-imported files stay strictly read-only even in guest root mode.
        assert!(sudo_args.windows(3).any(|w| {
            w[0] == "--ro-bind" && w[2] == "/home/safebox/Imported/sample-import.txt"
        }));
        assert!(sudo_args.windows(2).any(|w| w == ["--seccomp", "7"]));

        sudo_cfg.mode = SandboxMode::Host;
        assert!(build_bwrap_args(&sudo_cfg, &paths, ":10", &mut log).is_err());

        // Multi-UID + writable uses --tmp-overlay, drops ALL caps before adding setuid/setgid/chown,
        // omits --unshare-user/--uid/--gid, and leaves /etc/{passwd,group,shadow} writable on overlay.
        let mut multi_cfg = writable_cfg.clone();
        multi_cfg.experimental_sudo = true;
        multi_cfg.net = true;
        let multi_features = BwrapFeatures {
            disable_userns: true,
            assert_userns_disabled: true,
            tmp_overlay: true,
            multi_uid: true,
        };
        let multi_args =
            build_bwrap_args_with_features(&multi_cfg, &paths, ":10", multi_features, &mut log)
                .unwrap();
        assert!(!multi_args.contains(&"--unshare-user".to_string()));
        assert!(!multi_args.contains(&"--unshare-all".to_string()));
        assert!(!multi_args.contains(&"--uid".to_string()));
        assert!(!multi_args.contains(&"--gid".to_string()));
        assert!(!multi_args.contains(&"--disable-userns".to_string()));
        assert!(multi_args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        for cap in [
            "CAP_DAC_OVERRIDE",
            "CAP_FOWNER",
            "CAP_CHOWN",
            "CAP_SETUID",
            "CAP_SETGID",
            "CAP_FSETID",
        ] {
            assert!(
                multi_args.windows(2).any(|w| w == ["--cap-add", cap]),
                "missing cap {cap}"
            );
        }
        assert!(multi_args.windows(2).any(|w| w == ["--tmp-overlay", "/"]));
        assert!(!multi_args.contains(&"--overlay".to_string()));
        assert!(multi_args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_MULTI_UID", "1"]));
        for omitted in ["/etc/passwd", "/etc/group", "/etc/shadow"] {
            assert!(
                !multi_args.windows(3).any(|w| w[2] == omitted),
                "multi-UID writable mode must not ro-bind {omitted}"
            );
        }

        // Single-UID with disable_userns + net=true emits --unshare-all, --share-net, --disable-userns, --assert-userns-disabled.
        let single_hardened = build_bwrap_args_with_features(
            &multi_cfg,
            &paths,
            ":10",
            BwrapFeatures {
                disable_userns: true,
                assert_userns_disabled: true,
                tmp_overlay: true,
                multi_uid: false,
            },
            &mut log,
        )
        .unwrap();
        assert!(single_hardened.contains(&"--unshare-all".to_string()));
        assert!(single_hardened.contains(&"--unshare-user".to_string()));
        assert!(single_hardened.contains(&"--share-net".to_string()));
        assert!(single_hardened.contains(&"--disable-userns".to_string()));
        assert!(single_hardened.contains(&"--assert-userns-disabled".to_string()));
        assert!(single_hardened
            .windows(2)
            .any(|w| w == ["--cap-drop", "ALL"]));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn isolated_rootfs_bwrap_args_block_host_apps_run_and_secrets() {
        let tmp = std::env::temp_dir().join(format!("safebox_rootfs_leak_audit_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        fs::write(rootfs.join("etc/resolv.conf"), "").unwrap();

        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let polluted_vars = [
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("SSH_AUTH_SOCK", "/run/user/1000/keyring/ssh"),
            ("GPG_AGENT_INFO", "/run/user/1000/gnupg/S.gpg-agent:0:1"),
            ("XAUTHORITY", "/home/hostuser/.Xauthority"),
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("KRB5CCNAME", "FILE:/tmp/krb5cc_1000"),
            ("HISTFILE", "/home/hostuser/.bash_history"),
            ("GITHUB_TOKEN", "ghp_secret_token_should_not_leak"),
            ("AWS_SECRET_ACCESS_KEY", "aws_secret_should_not_leak"),
            ("OPENAI_API_KEY", "sk-secret-should-not-leak"),
            ("NVIDIA_VISIBLE_DEVICES", "all"),
            ("SNAP", "/snap/safebox/1"),
            ("SNAP_NAME", "safebox"),
            ("FLATPAK_ID", "org.example.HostApp"),
            ("LD_PRELOAD", "/tmp/evil.so"),
            ("LD_LIBRARY_PATH", "/opt/host/lib"),
            ("PYTHONPATH", "/opt/host/py"),
            ("TZ", "../../etc/shadow"),
        ];
        let saved: Vec<(&str, Option<std::ffi::OsString>)> = polluted_vars
            .iter()
            .map(|(k, _)| (*k, env::var_os(k)))
            .collect();
        for (k, v) in polluted_vars {
            env::set_var(k, v);
        }

        let features = BwrapFeatures {
            disable_userns: true,
            assert_userns_disabled: true,
            tmp_overlay: true,
            multi_uid: false,
        };
        let strict_cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            rootfs: rootfs.clone(),
            share_dir: share_dir.clone(),
            import_files: Vec::new(),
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
        let mut balanced_cfg = strict_cfg.clone();
        balanced_cfg.net = true;

        let mut log = None;
        let strict_args =
            build_bwrap_args_with_features(&strict_cfg, &paths, ":17", features, &mut log).unwrap();
        let balanced_args =
            build_bwrap_args_with_features(&balanced_cfg, &paths, ":17", features, &mut log)
                .unwrap();

        for (k, orig) in saved {
            match orig {
                Some(v) => env::set_var(k, v),
                None => env::remove_var(k),
            }
        }

        let forbidden_host_sources = [
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/opt",
            "/snap",
            "/var",
            "/var/lib/snapd",
            "/var/lib/flatpak",
            "/etc",
            "/run",
            "/run/systemd/resolve",
            "/media",
            "/mnt",
            "/srv",
            "/root",
            "/home",
            "/tmp",
            "/usr/share/applications",
            "/tmp/.X11-unix/X0",
            "/dev/dri",
        ];
        let forbidden_env_keys = [
            "DBUS_SESSION_BUS_ADDRESS",
            "SSH_AUTH_SOCK",
            "GPG_AGENT_INFO",
            "WAYLAND_DISPLAY",
            "KRB5CCNAME",
            "HISTFILE",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "OPENAI_API_KEY",
            "NVIDIA_VISIBLE_DEVICES",
            "SNAP",
            "SNAP_NAME",
            "FLATPAK_ID",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
            "PYTHONPATH",
            "PULSE_SERVER",
            "PIPEWIRE_REMOTE",
            "TZ",
        ];

        for (label, args) in [("strict", &strict_args), ("balanced", &balanced_args)] {
            assert_eq!(args.first().map(String::as_str), Some("--clearenv"));
            assert!(args.contains(&"--unshare-all".to_string()));
            assert!(args.contains(&"--unshare-user".to_string()));
            assert!(args.contains(&"--new-session".to_string()));
            assert!(args.contains(&"--die-with-parent".to_string()));
            assert!(args.contains(&"--disable-userns".to_string()));
            assert!(args.contains(&"--assert-userns-disabled".to_string()));
            assert!(args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
            assert!(args
                .windows(2)
                .any(|w| w == ["--hostname", "safebox-sandbox"]));
            assert!(args.windows(2).any(|w| w == ["--proc", "/proc"]));
            assert!(args.windows(2).any(|w| w == ["--dev", "/dev"]));
            assert!(args.windows(2).any(|w| w == ["--tmpfs", "/sys"]));
            assert!(args.windows(2).any(|w| w == ["--tmpfs", "/run"]));
            assert!(args.windows(2).any(|w| w == ["--tmpfs", "/home"]));
            assert!(args.windows(2).any(|w| w == ["--tmpfs", "/tmp"]));
            assert!(args
                .windows(3)
                .any(|w| w == ["--setenv", "SAFEBOX_SHARE", "0"]));
            assert!(!args.iter().any(|a| a.contains("SafeBox-Paylasim")));
            assert!(!args.iter().any(|a| a.contains("io.systemd.Resolve")));

            // Verify every bind source is strictly isolated
            for w in args.windows(3) {
                if matches!(
                    w[0].as_str(),
                    "--ro-bind" | "--bind" | "--ro-bind-try" | "--bind-try" | "--dev-bind"
                ) {
                    let src = w[1].as_str();
                    for bad in forbidden_host_sources {
                        assert_ne!(src, bad, "[{label}] forbidden host path bound: {w:?}");
                    }
                    assert!(
                        !src.contains("/.local/share/applications"),
                        "[{label}] host user applications leaked: {w:?}"
                    );
                    if src.starts_with("/run/systemd/resolve") {
                        assert!(
                            label == "balanced"
                                && (src.ends_with("/resolv.conf")
                                    || src.ends_with("/stub-resolv.conf")),
                            "[{label}] unexpected /run/systemd/resolve bind: {w:?}"
                        );
                    }
                }
            }

            // Verify no secret/host env var is forwarded via --setenv
            for w in args.windows(3) {
                if w[0] == "--setenv" {
                    assert!(
                        !forbidden_env_keys.contains(&w[1].as_str()),
                        "[{label}] forbidden env var forwarded: {w:?}"
                    );
                    if w[1] == "DISPLAY" {
                        assert_eq!(w[2], ":17");
                    }
                    if w[1] == "XAUTHORITY" {
                        assert_eq!(w[2], "/run/user/1000/Xauthority");
                    }
                }
            }
        }

        // Strict must not share network or mount any /run/systemd/resolve file
        assert!(!strict_args.contains(&"--share-net".to_string()));
        assert!(!strict_args
            .iter()
            .any(|a| a.contains("/run/systemd/resolve")));

        // Balanced shares network, never binds /run/systemd/resolve directory
        assert!(balanced_args.contains(&"--share-net".to_string()));
        assert!(!balanced_args
            .windows(3)
            .any(|w| w[0] == "--ro-bind" && w[1] == "/run/systemd/resolve"));

        // Strict timezone validation rejects path traversal and accepts valid IANA names
        assert_eq!(resolve_guest_timezone(Some("../../etc/shadow")), None);
        assert_eq!(resolve_guest_timezone(Some("/etc/localtime")), None);
        assert_eq!(resolve_guest_timezone(Some("UTC;id")), None);
        assert_eq!(
            resolve_guest_timezone(Some(":Europe/Istanbul")),
            Some("Europe/Istanbul".into())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn identity_mask_uses_dynamic_hostname_mock_hosts_utc_and_c_utf8() {
        let tmp = std::env::temp_dir().join(format!("safebox_id_mask_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            rootfs,
            share_dir,
            import_files: Vec::new(),
            experimental_writable: false,
            experimental_sudo: false,
            pids_max: crate::config::DEFAULT_PIDS_MAX,
            disable_swap: true,
            strict_seccomp: false,
            identity_mask: true,
            quarantine_export: false,
            landlock: false,
            non_dumpable: false,
        };
        let mut log = None;
        let args = build_bwrap_args_with_hostname(
            &cfg,
            &paths,
            ":10",
            "safebox-a1b2c3d4",
            BwrapFeatures::default(),
            &mut log,
        )
        .unwrap();
        assert!(args
            .windows(2)
            .any(|w| w == ["--hostname", "safebox-a1b2c3d4"]));
        assert!(args.windows(3).any(|w| {
            w == [
                "--ro-bind",
                paths.etc_mock_dir.join("hostname").to_str().unwrap(),
                "/etc/hostname",
            ]
        }));
        assert!(args.windows(3).any(|w| {
            w == [
                "--ro-bind",
                paths.etc_mock_dir.join("hosts").to_str().unwrap(),
                "/etc/hosts",
            ]
        }));
        assert!(args.windows(3).any(|w| w == ["--setenv", "TZ", "UTC"]));
        assert!(args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_IDENTITY_MASK", "1"]));
        assert!(args.windows(3).any(|w| w[0] == "--ro-bind"
            && w[2] == "/run/safebox/utc.tzif"
            && w[1].ends_with("/localtime")));
        // Never bind /etc/localtime or /etc/timezone directly at bwrap level when
        // identity_mask is active: UTC is applied via /run/safebox/utc.tzif + TZ
        // (and symlinked into /etc/localtime by guest-init only when /etc is writable).
        assert!(!args
            .windows(3)
            .any(|w| matches!(w[2].as_str(), "/etc/localtime" | "/etc/timezone")));

        // Symlinks (broken or valid) must NOT be treated as safe direct bind targets;
        // only an actual regular file inside rootfs is safe.
        use std::os::unix::fs::symlink;
        let rootfs = &cfg.rootfs;
        symlink(
            "../usr/share/zoneinfo/Etc/Missing",
            rootfs.join("etc/localtime"),
        )
        .unwrap();
        assert!(!is_safe_rootfs_bind_target(rootfs, "etc/localtime"));

        fs::remove_file(rootfs.join("etc/localtime")).unwrap();
        fs::create_dir_all(rootfs.join("usr/share/zoneinfo/Etc")).unwrap();
        fs::write(rootfs.join("usr/share/zoneinfo/Etc/UTC"), b"TZif2").unwrap();
        symlink(
            "../usr/share/zoneinfo/Etc/UTC",
            rootfs.join("etc/localtime"),
        )
        .unwrap();
        fs::write(rootfs.join("etc/timezone"), b"Etc/UTC\n").unwrap();
        assert!(!is_safe_rootfs_bind_target(rootfs, "etc/localtime"));
        assert!(is_safe_rootfs_bind_target(rootfs, "etc/timezone"));

        // Even with fuse-overlayfs /etc bind, bwrap must not directly bind /etc/localtime or /etc/timezone.
        let fuse_etc = tmp.join("overlay/etc/merged");
        fs::create_dir_all(&fuse_etc).unwrap();
        let mut writable_cfg = cfg.clone();
        writable_cfg.experimental_writable = true;
        let fuse_binds = vec![(fuse_etc, "/etc".to_string())];
        let args_valid = build_bwrap_args_with_options(
            &writable_cfg,
            &paths,
            ":12",
            "safebox-a1b2c3d4",
            BwrapFeatures::default(),
            &fuse_binds,
            &[],
            &mut log,
        )
        .unwrap();
        assert!(args_valid
            .windows(3)
            .any(|w| w[0] == "--bind" && w[2] == "/etc"));
        assert!(!args_valid
            .windows(3)
            .any(|w| matches!(w[2].as_str(), "/etc/localtime" | "/etc/timezone")));
        assert!(args_valid.windows(3).any(|w| w[0] == "--ro-bind"
            && w[2] == "/run/safebox/utc.tzif"
            && w[1].ends_with("/localtime")));
        assert!(args
            .windows(3)
            .any(|w| w == ["--setenv", "SAFEBOX_LANG", "C.UTF-8"]));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rootfs_absolute_localtime_symlink_is_never_bound_by_bwrap() {
        use std::os::unix::fs::symlink;

        let tmp =
            std::env::temp_dir().join(format!("safebox_abs_localtime_symlink_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        // Absolute symlink pointing to a path that exists on the host (/usr/share/zoneinfo/Etc/UTC)
        // while `rootfs/usr/share/zoneinfo` does NOT exist inside the guest rootfs.
        symlink("/usr/share/zoneinfo/Etc/UTC", rootfs.join("etc/localtime")).unwrap();
        assert!(!is_safe_rootfs_bind_target(&rootfs, "etc/localtime"));

        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let fuse_etc = tmp.join("overlay/etc/merged");
        fs::create_dir_all(&fuse_etc).unwrap();
        let fuse_binds = vec![(fuse_etc, "/etc".to_string())];

        for (identity_mask, experimental_writable) in
            [(true, false), (false, false), (true, true), (false, true)]
        {
            let cfg = SandboxConfig {
                mode: SandboxMode::Rootfs,
                desktop: DesktopEnvironment::Xfce,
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
                rootfs: rootfs.clone(),
                share_dir: share_dir.clone(),
                import_files: Vec::new(),
                experimental_writable,
                experimental_sudo: false,
                pids_max: crate::config::DEFAULT_PIDS_MAX,
                disable_swap: true,
                strict_seccomp: false,
                identity_mask,
                quarantine_export: false,
                landlock: false,
                non_dumpable: false,
            };
            let binds: &[(PathBuf, String)] = if experimental_writable {
                &fuse_binds
            } else {
                &[]
            };
            let mut log = None;
            let args = build_bwrap_args_with_options(
                &cfg,
                &paths,
                ":14",
                "safebox-deadbeef",
                BwrapFeatures::default(),
                binds,
                &[],
                &mut log,
            )
            .unwrap();
            assert!(
                !args
                    .windows(3)
                    .any(|w| matches!(w[2].as_str(), "/etc/localtime" | "/etc/timezone")),
                "bwrap must never bind /etc/localtime or /etc/timezone (identity_mask={identity_mask}, writable={experimental_writable}): {args:?}"
            );
            if identity_mask {
                assert!(args.windows(3).any(|w| w[0] == "--ro-bind"
                    && w[2] == "/run/safebox/utc.tzif"
                    && w[1].ends_with("/localtime")));
                assert!(args.windows(3).any(|w| w == ["--setenv", "TZ", "UTC"]));
            }
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fuse_overlay_binds_replace_native_bwrap_overlay_flags() {
        let tmp = std::env::temp_dir().join(format!("safebox_fuse_ovl_args_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            rootfs: rootfs.clone(),
            share_dir,
            import_files: Vec::new(),
            experimental_writable: true,
            experimental_sudo: false,
            pids_max: crate::config::DEFAULT_PIDS_MAX,
            disable_swap: true,
            strict_seccomp: false,
            identity_mask: false,
            quarantine_export: false,
            landlock: false,
            non_dumpable: false,
        };
        let binds = vec![
            (paths.overlay_dir.join("etc/merged"), "/etc".to_string()),
            (paths.overlay_dir.join("usr/merged"), "/usr".to_string()),
        ];
        let mut log = None;
        let args = build_bwrap_args_with_options(
            &cfg,
            &paths,
            ":10",
            DEFAULT_HOSTNAME,
            BwrapFeatures::default(),
            &binds,
            &[],
            &mut log,
        )
        .unwrap();
        assert!(!args.iter().any(|a| a == "--overlay-src"));
        assert!(!args.iter().any(|a| a == "--overlay"));
        assert!(args
            .windows(3)
            .any(|w| w == ["--ro-bind", rootfs.to_str().unwrap(), "/"]));
        assert!(args.windows(3).any(|w| {
            w == [
                "--bind",
                paths.overlay_dir.join("etc/merged").to_str().unwrap(),
                "/etc",
            ]
        }));
        assert!(args.windows(3).any(|w| {
            w == [
                "--bind",
                paths.overlay_dir.join("usr/merged").to_str().unwrap(),
                "/usr",
            ]
        }));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn safebox_icon_is_bound_readonly_when_present_and_skipped_when_missing() {
        let tmp = std::env::temp_dir().join(format!("safebox_icon_bind_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        // Real repo share_dir resolves sibling icons/hicolor/scalable/apps/safebox.svg
        let resolved = resolve_safebox_icon(&share_dir).expect("repo icon should resolve");
        assert!(resolved
            .0
            .ends_with("icons/hicolor/scalable/apps/safebox.svg"));
        assert_eq!(resolved.1, "/home/safebox/.local/share/safebox-icon.svg");

        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Xfce,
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
            rootfs: rootfs.clone(),
            share_dir,
            import_files: Vec::new(),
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
        assert!(args.windows(3).any(|w| {
            w[0] == "--ro-bind"
                && w[1].ends_with("icons/hicolor/scalable/apps/safebox.svg")
                && w[2] == "/home/safebox/.local/share/safebox-icon.svg"
        }));

        // Isolated share_dir without any icon file must gracefully skip the bind
        let empty_share = tmp.join("isolated/share/safebox");
        fs::create_dir_all(&empty_share).unwrap();
        assert!(resolve_safebox_icon(&empty_share).is_none());

        // PNG fallback when SVG is absent
        let png_path = tmp.join("isolated/share/icons/hicolor/48x48/apps/safebox.png");
        fs::create_dir_all(png_path.parent().unwrap()).unwrap();
        fs::write(&png_path, b"\x89PNG\r\n\x1a\nIHDRDATA").unwrap();
        let resolved_png = resolve_safebox_icon(&empty_share).expect("png fallback should resolve");
        assert_eq!(resolved_png.0, png_path);
        assert_eq!(
            resolved_png.1,
            "/home/safebox/.local/share/safebox-icon.png"
        );

        // 0-byte, corrupt SVG, corrupt PNG, and symlinked icons must all be rejected
        let bad_share = tmp.join("bad_icons/share/safebox");
        fs::create_dir_all(&bad_share).unwrap();
        let bad_svg = bad_share.join("safebox.svg");
        let bad_png = bad_share.join("safebox.png");
        // 0-byte files rejected
        fs::write(&bad_svg, b"").unwrap();
        fs::write(&bad_png, b"").unwrap();
        assert!(resolve_safebox_icon(&bad_share).is_none());
        // Corrupt contents rejected
        fs::write(&bad_svg, b"not an svg file").unwrap();
        fs::write(&bad_png, b"notapng!12345678").unwrap();
        assert!(resolve_safebox_icon(&bad_share).is_none());
        // Symlinked icon rejected even when pointing to a valid SVG
        fs::remove_file(&bad_svg).unwrap();
        fs::remove_file(&bad_png).unwrap();
        let valid_target = tmp.join("valid-outside.svg");
        fs::write(
            &valid_target,
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        )
        .unwrap();
        std::os::unix::fs::symlink(&valid_target, &bad_svg).unwrap();
        std::os::unix::fs::symlink(&png_path, &bad_png).unwrap();
        assert!(resolve_safebox_icon(&bad_share).is_none());

        // Host-unreadable 0700/0000 directories are masked with --tmpfs when fuse_overlay_binds is active
        if sys::current_euid() != 0 {
            let locked_root = rootfs.join("root");
            let locked_ssl = rootfs.join("etc/ssl/private");
            fs::create_dir_all(&locked_root).unwrap();
            fs::create_dir_all(&locked_ssl).unwrap();
            fs::set_permissions(&locked_root, fs::Permissions::from_mode(0o000)).unwrap();
            fs::set_permissions(&locked_ssl, fs::Permissions::from_mode(0o000)).unwrap();
            let binds = vec![(paths.overlay_dir.join("etc/merged"), "/etc".to_string())];
            let masks = collect_unreadable_rootfs_mask_dirs(&rootfs, &binds);
            fs::set_permissions(&locked_root, fs::Permissions::from_mode(0o700)).unwrap();
            fs::set_permissions(&locked_ssl, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(masks.contains(&"/root".to_string()), "masks={masks:?}");
            assert!(
                masks.contains(&"/etc/ssl/private".to_string()),
                "masks={masks:?}"
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }
}
