//! CLI parsing, validation, and path resolution for safebox-core.

use std::env;
use std::path::{Path, PathBuf};

use crate::display::DisplayBackendKind;
use crate::sys;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_ROOTFS: &str = "/var/lib/safebox/rootfs";
pub const DEFAULT_HOSTNAME: &str = "safebox-sandbox";
pub const DEFAULT_PIDS_MAX: u32 = 1536;
pub const MIN_PIDS_MAX: u32 = 64;
pub const MAX_PIDS_MAX: u32 = 65536;
pub const MIN_RAM_MB: u32 = 256;
pub const MAX_RAM_MB: u32 = 1024 * 1024;
pub const SQUASHFS_FILENAME: &str = "rootfs.squashfs";
pub const MAX_IMPORT_FILE_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
pub const MAX_IMPORT_FILES: usize = 64;
pub const IMPORT_FREE_SPACE_HEADROOM_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxMode {
    Host,
    Rootfs,
}

impl SandboxMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "host" => Ok(Self::Host),
            "rootfs" => Ok(Self::Rootfs),
            _ => Err(format!(
                "[HATA] Geçersiz sandbox modu: {value} (host veya rootfs olmalı)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Rootfs => "rootfs",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopEnvironment {
    Auto,
    Openbox,
    Icewm,
    Xfce,
}

impl DesktopEnvironment {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "auto" => Ok(Self::Auto),
            "openbox" => Ok(Self::Openbox),
            "icewm" => Ok(Self::Icewm),
            "xfce" | "cinnamon" | "cinnamon2d" => Ok(Self::Xfce),
            _ => Err(format!(
                "[HATA] Geçersiz masaüstü ortamı: {value} (auto, openbox, icewm veya xfce olmalı)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Openbox => "openbox",
            Self::Icewm => "icewm",
            Self::Xfce => "xfce",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Openbox => "Openbox",
            Self::Icewm => "IceWM",
            Self::Xfce => "XFCE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxConfig {
    pub mode: SandboxMode,
    pub desktop: DesktopEnvironment,
    pub display_backend: DisplayBackendKind,
    pub ram_gb: u32,
    pub ram_mb: u32,
    pub cpu_cores: u32,
    pub resolution: String,
    pub fullscreen: bool,
    pub share_folder: bool,
    pub audio: bool,
    pub net: bool,
    pub seccomp: bool,
    pub rootfs: PathBuf,
    pub share_dir: PathBuf,
    pub import_files: Vec<PathBuf>,
    pub experimental_writable: bool,
    pub experimental_sudo: bool,
    pub pids_max: u32,
    pub disable_swap: bool,
    pub strict_seccomp: bool,
    pub identity_mask: bool,
    pub quarantine_export: bool,
    pub landlock: bool,
    pub non_dumpable: bool,
}

impl SandboxConfig {
    /// Returns `true` when the guest RootFS must be mounted with an ephemeral
    /// writable OverlayFS layer — either explicitly (`--experimental-writable`)
    /// or implicitly when guest root / sudo mode (`--experimental-sudo`) is active.
    pub fn effective_writable_rootfs(&self) -> bool {
        self.mode == SandboxMode::Rootfs && (self.experimental_writable || self.experimental_sudo)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubIdRange {
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiUidSpec {
    pub subuid_start: u32,
    pub subuid_count: u32,
    pub subgid_start: u32,
    pub subgid_count: u32,
}

impl MultiUidSpec {
    pub const MIN_SUBID_COUNT: u32 = 1000;
    pub const MAX_MAPPED_SUBIDS: u32 = 65535;

    pub fn mapped_count(self) -> u32 {
        self.subuid_count
            .min(self.subgid_count)
            .min(Self::MAX_MAPPED_SUBIDS)
    }

    pub fn to_arg(self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.subuid_start, self.subuid_count, self.subgid_start, self.subgid_count
        )
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let parts: Vec<&str> = raw.split(':').collect();
        if parts.len() != 4 {
            return Err(format!(
                "[HATA] Geçersiz --multi-uid biçimi: {raw} (subuid_start:subuid_count:subgid_start:subgid_count beklenir)"
            ));
        }
        let parse_u32 = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("[HATA] Geçersiz --multi-uid sayısal değeri: {s}"))
        };
        let subuid_start = parse_u32(parts[0])?;
        let subuid_count = parse_u32(parts[1])?;
        let subgid_start = parse_u32(parts[2])?;
        let subgid_count = parse_u32(parts[3])?;
        if subuid_start == 0
            || subgid_start == 0
            || subuid_count < Self::MIN_SUBID_COUNT
            || subgid_count < Self::MIN_SUBID_COUNT
            || subuid_start.checked_add(subuid_count).is_none()
            || subgid_start.checked_add(subgid_count).is_none()
        {
            return Err(format!(
                "[HATA] Geçersiz --multi-uid aralığı: {raw} (start > 0, taşmasız ve count >= {} olmalı)",
                Self::MIN_SUBID_COUNT
            ));
        }
        Ok(Self {
            subuid_start,
            subuid_count,
            subgid_start,
            subgid_count,
        })
    }
}

/// Parses `/etc/subuid` or `/etc/subgid` contents for `username` or numeric `uid`.
///
/// Malformed lines (wrong field count, non-numeric values, zero start, `start + count`
/// overflow, or range smaller than `MultiUidSpec::MIN_SUBID_COUNT`) are skipped so a
/// single invalid entry never prevents matching a later valid record. When multiple
/// valid records exist for the same user, the first valid matching range is returned
/// (matching standard `newuidmap`/`newgidmap` precedence).
pub fn parse_subid_range(contents: &str, username: Option<&str>, uid: u32) -> Option<SubIdRange> {
    let uid_str = uid.to_string();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split(':');
        let (Some(owner_raw), Some(start_raw), Some(count_raw), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let owner = owner_raw.trim();
        let Ok(start) = start_raw.trim().parse::<u32>() else {
            continue;
        };
        let Ok(count) = count_raw.trim().parse::<u32>() else {
            continue;
        };
        if start == 0 || count < MultiUidSpec::MIN_SUBID_COUNT || start.checked_add(count).is_none()
        {
            continue;
        }
        let owner_matches =
            username.is_some_and(|u| !u.is_empty() && owner == u) || owner == uid_str;
        if owner_matches {
            return Some(SubIdRange { start, count });
        }
    }
    None
}

pub fn detect_multi_uid_support_at(
    subuid_path: &Path,
    subgid_path: &Path,
    username: Option<&str>,
    uid: u32,
) -> Result<MultiUidSpec, String> {
    if find_in_path("newuidmap").is_none() || find_in_path("newgidmap").is_none() {
        return Err("newuidmap veya newgidmap bulunamadı (uidmap paketi eksik)".into());
    }
    let subuid_raw = std::fs::read_to_string(subuid_path)
        .map_err(|e| format!("{} okunamadı: {e}", subuid_path.display()))?;
    let subgid_raw = std::fs::read_to_string(subgid_path)
        .map_err(|e| format!("{} okunamadı: {e}", subgid_path.display()))?;
    let subuid = parse_subid_range(&subuid_raw, username, uid).ok_or_else(|| {
        format!(
            "{} içinde kullanıcı için geçerli aralık bulunamadı",
            subuid_path.display()
        )
    })?;
    let subgid = parse_subid_range(&subgid_raw, username, uid).ok_or_else(|| {
        format!(
            "{} içinde kullanıcı için geçerli aralık bulunamadı",
            subgid_path.display()
        )
    })?;
    Ok(MultiUidSpec {
        subuid_start: subuid.start,
        subuid_count: subuid.count,
        subgid_start: subgid.start,
        subgid_count: subgid.count,
    })
}

pub fn detect_multi_uid_support() -> Result<MultiUidSpec, String> {
    let username = sys::current_username();
    let uid = sys::current_uid();
    detect_multi_uid_support_at(
        Path::new("/etc/subuid"),
        Path::new("/etc/subgid"),
        username.as_deref(),
        uid,
    )
}

pub const FALLBACK_CMD_SENTINEL: &str = "--safebox-fallback";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootfsAction {
    Info,
    Verify,
    CleanCache,
    Rollback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Run(SandboxConfig),
    Status {
        json: bool,
        rootfs: PathBuf,
    },
    Rootfs {
        action: RootfsAction,
        json: bool,
        rootfs: PathBuf,
    },
    Stop,
    Help,
    Version,
    ExecBwrap {
        bwrap_json: PathBuf,
        seccomp_bpf: Option<PathBuf>,
        multi_uid: Option<MultiUidSpec>,
        cmd: Vec<String>,
        fallback_cmd: Option<Vec<String>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePaths {
    pub log_dir: PathBuf,
    pub proc_mock_dir: PathBuf,
    pub sys_mock_dir: PathBuf,
    pub etc_mock_dir: PathBuf,
    pub overlay_dir: PathBuf,
    pub engine_log: PathBuf,
    pub runtime_dir: PathBuf,
    pub lock_file: PathBuf,
    pub stop_lock_file: PathBuf,
    pub pid_file: PathBuf,
    pub bwrap_json: PathBuf,
    pub state_json: PathBuf,
    pub seccomp_bpf: PathBuf,
    pub xauthority: PathBuf,
    pub xephyr_closed_flag: PathBuf,
    pub engine_heartbeat: PathBuf,
    pub desktop_heartbeat: PathBuf,
    pub imported_file: PathBuf,
    pub imported_file_tmp: PathBuf,
    pub imported_files_dir: PathBuf,
    pub quarantine_staging_dir: PathBuf,
    pub fuse_overlay_mounts_file: PathBuf,
}

impl RuntimePaths {
    pub fn from_env() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let xdg = env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self::from_home_and_xdg(home, xdg)
    }

    pub(crate) fn from_home_and_xdg(home: PathBuf, xdg_runtime_dir: Option<PathBuf>) -> Self {
        let log_dir = home.join(".local/share/safebox");
        let proc_mock_dir = log_dir.join("mock_proc");
        let sys_mock_dir = log_dir.join("mock_sys");
        let etc_mock_dir = log_dir.join("mock_etc");
        let overlay_dir = log_dir.join("overlay-session");
        let engine_log = log_dir.join("safebox-engine.log");

        let runtime_dir = match xdg_runtime_dir {
            Some(p) if sys::is_writable_dir(&p) => p.join("safebox"),
            _ => log_dir.join("run"),
        };

        let lock_file = runtime_dir.join("safebox.lock");
        let stop_lock_file = runtime_dir.join("safebox-stop.lock");
        let pid_file = runtime_dir.join("safebox-core.pid");
        let bwrap_json = runtime_dir.join("safebox-bwrap.json");
        let state_json = runtime_dir.join("safebox-state.json");
        let seccomp_bpf = runtime_dir.join("safebox-seccomp.bpf");
        let xauthority = runtime_dir.join("Xauthority");
        let xephyr_closed_flag = runtime_dir.join("xephyr-closed");
        let engine_heartbeat = runtime_dir.join("safebox-heartbeat");
        let desktop_heartbeat = runtime_dir.join("safebox-desktop-heartbeat");
        let imported_file = runtime_dir.join("safebox-imported-file");
        let imported_file_tmp = runtime_dir.join(".safebox-imported-file.tmp");
        let imported_files_dir = runtime_dir.join("imported-files");
        let quarantine_staging_dir = runtime_dir.join("quarantine-staging");
        let fuse_overlay_mounts_file = runtime_dir.join("safebox-fuse-overlays.txt");

        Self {
            log_dir,
            proc_mock_dir,
            sys_mock_dir,
            etc_mock_dir,
            overlay_dir,
            engine_log,
            runtime_dir,
            lock_file,
            stop_lock_file,
            pid_file,
            bwrap_json,
            state_json,
            seccomp_bpf,
            xauthority,
            xephyr_closed_flag,
            engine_heartbeat,
            desktop_heartbeat,
            imported_file,
            imported_file_tmp,
            imported_files_dir,
            quarantine_staging_dir,
            fuse_overlay_mounts_file,
        }
    }

    #[cfg(test)]
    pub fn for_test_base(base: &Path) -> Self {
        let runtime_dir = base.join("run");
        Self {
            log_dir: base.to_path_buf(),
            proc_mock_dir: base.join("mock_proc"),
            sys_mock_dir: base.join("mock_sys"),
            etc_mock_dir: base.join("mock_etc"),
            overlay_dir: base.join("overlay-session"),
            engine_log: base.join("engine.log"),
            lock_file: runtime_dir.join("safebox.lock"),
            stop_lock_file: runtime_dir.join("safebox-stop.lock"),
            pid_file: runtime_dir.join("safebox-core.pid"),
            bwrap_json: runtime_dir.join("safebox-bwrap.json"),
            state_json: runtime_dir.join("safebox-state.json"),
            seccomp_bpf: runtime_dir.join("safebox-seccomp.bpf"),
            xauthority: runtime_dir.join("Xauthority"),
            xephyr_closed_flag: runtime_dir.join("xephyr-closed"),
            engine_heartbeat: runtime_dir.join("safebox-heartbeat"),
            desktop_heartbeat: runtime_dir.join("safebox-desktop-heartbeat"),
            imported_file: runtime_dir.join("safebox-imported-file"),
            imported_file_tmp: runtime_dir.join(".safebox-imported-file.tmp"),
            imported_files_dir: runtime_dir.join("imported-files"),
            quarantine_staging_dir: runtime_dir.join("quarantine-staging"),
            fuse_overlay_mounts_file: runtime_dir.join("safebox-fuse-overlays.txt"),
            runtime_dir,
        }
    }
}

pub fn resolve_default_share_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os("SAFEBOX_SHARE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(override_dir);
    }
    if let Some(snap) = env::var_os("SNAP").filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(snap).join("usr/share/safebox");
        if candidate.is_dir() {
            return candidate;
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(share_dir) = resolve_share_dir_from_executable(&exe) {
            return share_dir;
        }
    }
    PathBuf::from("/usr/share/safebox")
}

fn resolve_share_dir_from_executable(exe: &Path) -> Option<PathBuf> {
    let canonical_exe = std::fs::canonicalize(exe).ok()?;
    for ancestor in canonical_exe.ancestors().take(8) {
        for candidate in [
            ancestor.join("share/safebox"),
            ancestor.join("usr/share/safebox"),
        ] {
            if candidate.join("guest-init").is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn parse_args<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();

    if let Some(first) = raw.first() {
        if first == "--exec-bwrap" {
            return parse_exec_bwrap(&raw[1..]);
        }
        if first == "status" {
            return parse_status(&raw[1..]);
        }
        if first == "rootfs" {
            return parse_rootfs(&raw[1..]);
        }
        if first == "stop" {
            if raw.len() != 1 {
                return Err("[HATA] 'stop' komutu ek argüman kabul etmez.".into());
            }
            return Ok(CliAction::Stop);
        }
    }

    let mut rootfs_override: Option<PathBuf> = env::var_os("SAFEBOX_ROOTFS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let env_mode = env::var("SAFEBOX_MODE").ok();
    let mode_default = env_mode.as_deref().unwrap_or("rootfs");
    let desktop_default = env::var("SAFEBOX_DESKTOP").unwrap_or_else(|_| "xfce".into());
    let display_default = env::var("SAFEBOX_DISPLAY_BACKEND").unwrap_or_else(|_| "x11".into());
    let mut mode = SandboxMode::parse(mode_default)?;
    let mut desktop = DesktopEnvironment::parse(&desktop_default)?;
    let mut display_backend = DisplayBackendKind::parse(&display_default)?;
    let mut share_dir_override: Option<PathBuf> = None;
    let mut import_files: Vec<PathBuf> = Vec::new();
    let mut experimental_writable = match env::var("SAFEBOX_WRITABLE_ROOTFS").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_WRITABLE_ROOTFS değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut experimental_sudo = match env::var("SAFEBOX_EXPERIMENTAL_SUDO").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_EXPERIMENTAL_SUDO değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut pids_max = match env::var("SAFEBOX_PIDS_MAX").ok().as_deref() {
        None | Some("") => DEFAULT_PIDS_MAX,
        Some(raw) => parse_pids_max(raw)?,
    };
    let mut disable_swap = match env::var("SAFEBOX_DISABLE_SWAP").ok().as_deref() {
        None | Some("") | Some("1") => true,
        Some("0") => false,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_DISABLE_SWAP değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut strict_seccomp = match env::var("SAFEBOX_STRICT_SECCOMP").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_STRICT_SECCOMP değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut identity_mask = match env::var("SAFEBOX_IDENTITY_MASK").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_IDENTITY_MASK değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut quarantine_export = match env::var("SAFEBOX_QUARANTINE_EXPORT").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_QUARANTINE_EXPORT değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut landlock = match env::var("SAFEBOX_LANDLOCK").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_LANDLOCK değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut non_dumpable = match env::var("SAFEBOX_NON_DUMPABLE").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_NON_DUMPABLE değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut fullscreen = match env::var("SAFEBOX_FULLSCREEN").ok().as_deref() {
        None | Some("") | Some("0") => false,
        Some("1") => true,
        Some(other) => {
            return Err(format!(
                "[HATA] Geçersiz SAFEBOX_FULLSCREEN değeri: {other} (0 veya 1 olmalı)"
            ));
        }
    };
    let mut ram_mb_override: Option<u32> = match env::var("SAFEBOX_RAM_MB").ok().as_deref() {
        None | Some("") => None,
        Some(val) => Some(parse_ram_mb(val)?),
    };
    let mut positionals: Vec<String> = Vec::new();

    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--mode" => {
                i += 1;
                if i >= raw.len() {
                    return Err("[HATA] --mode için host veya rootfs gereklidir.".into());
                }
                mode = SandboxMode::parse(&raw[i])?;
            }
            "--desktop" => {
                i += 1;
                if i >= raw.len() {
                    return Err("[HATA] --desktop için masaüstü adı gereklidir.".into());
                }
                desktop = DesktopEnvironment::parse(&raw[i])?;
            }
            "--display-backend" => {
                i += 1;
                if i >= raw.len() {
                    return Err("[HATA] --display-backend için x11 veya wayland gereklidir.".into());
                }
                display_backend = DisplayBackendKind::parse(&raw[i])?;
            }
            _ if arg.starts_with("--display-backend=") => {
                display_backend = DisplayBackendKind::parse(&arg["--display-backend=".len()..])?;
            }
            _ if arg.starts_with("--mode=") => {
                mode = SandboxMode::parse(&arg["--mode=".len()..])?;
            }
            _ if arg.starts_with("--desktop=") => {
                desktop = DesktopEnvironment::parse(&arg["--desktop=".len()..])?;
            }
            "--rootfs" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() || raw[i].starts_with('-') {
                    return Err(
                        "[HATA] --rootfs parametresi için bir dizin yolu gereklidir.".into(),
                    );
                }
                rootfs_override = Some(PathBuf::from(&raw[i]));
            }
            _ if arg.starts_with("--rootfs=") => {
                let val = &arg["--rootfs=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --rootfs parametresi boş olamaz.".into());
                }
                rootfs_override = Some(PathBuf::from(val));
            }
            "--experimental-writable" => {
                experimental_writable = true;
            }
            "--experimental-sudo" => {
                experimental_sudo = true;
            }
            "--pids-max" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() {
                    return Err("[HATA] --pids-max için bir sayı gereklidir.".into());
                }
                pids_max = parse_pids_max(&raw[i])?;
            }
            _ if arg.starts_with("--pids-max=") => {
                let val = &arg["--pids-max=".len()..];
                pids_max = parse_pids_max(val)?;
            }
            "--disable-swap" => {
                disable_swap = true;
            }
            "--allow-swap" => {
                disable_swap = false;
            }
            "--strict-seccomp" => {
                strict_seccomp = true;
            }
            "--identity-mask" => {
                identity_mask = true;
            }
            "--quarantine-export" => {
                quarantine_export = true;
            }
            "--landlock" => {
                landlock = true;
            }
            "--non-dumpable" => {
                non_dumpable = true;
            }
            "--fullscreen" => {
                fullscreen = true;
            }
            "--ram-mb" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() {
                    return Err("[HATA] --ram-mb için bir sayı gereklidir.".into());
                }
                ram_mb_override = Some(parse_ram_mb(&raw[i])?);
            }
            _ if arg.starts_with("--ram-mb=") => {
                let val = &arg["--ram-mb=".len()..];
                ram_mb_override = Some(parse_ram_mb(val)?);
            }
            "--share-dir" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() || raw[i].starts_with('-') {
                    return Err(
                        "[HATA] --share-dir parametresi için bir dizin yolu gereklidir.".into(),
                    );
                }
                share_dir_override = Some(PathBuf::from(&raw[i]));
            }
            "--import-file" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() || raw[i].starts_with('-') {
                    return Err("[HATA] --import-file için bir dosya yolu gereklidir.".into());
                }
                if import_files.len() >= MAX_IMPORT_FILES {
                    return Err(format!(
                        "[HATA] En fazla {MAX_IMPORT_FILES} dosya aynı anda içe aktarılabilir."
                    ));
                }
                import_files.push(PathBuf::from(&raw[i]));
            }
            _ if arg.starts_with("--import-file=") => {
                let val = &arg["--import-file=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --import-file yolu boş olamaz.".into());
                }
                if import_files.len() >= MAX_IMPORT_FILES {
                    return Err(format!(
                        "[HATA] En fazla {MAX_IMPORT_FILES} dosya aynı anda içe aktarılabilir."
                    ));
                }
                import_files.push(PathBuf::from(val));
            }
            _ if arg.starts_with("--share-dir=") => {
                let val = &arg["--share-dir=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --share-dir parametresi boş olamaz.".into());
                }
                share_dir_override = Some(PathBuf::from(val));
            }
            _ if arg.starts_with('-') => {
                return Err(format!("[HATA] Bilinmeyen seçenek: {arg}"));
            }
            _ => positionals.push(arg.clone()),
        }
        i += 1;
    }

    if positionals.len() > 7 {
        return Err(format!(
            "[HATA] Fazla konumsal argüman verildi: {} (en fazla 7 beklenir)",
            positionals.len()
        ));
    }

    let ram_raw = positionals.first().map(String::as_str).unwrap_or("4");
    let cpu_raw = positionals.get(1).map(String::as_str).unwrap_or("4");
    let res_raw = positionals.get(2).map(String::as_str).unwrap_or("1366x768");
    let share_raw = positionals.get(3).map(String::as_str).unwrap_or("0");
    let audio_raw = positionals.get(4).map(String::as_str).unwrap_or("0");
    let net_raw = positionals.get(5).map(String::as_str).unwrap_or("0");
    let seccomp_raw = positionals.get(6).map(String::as_str).unwrap_or("1");

    let parsed_ram_gb = parse_positive_int(ram_raw)
        .ok_or_else(|| format!("[HATA] Geçersiz RAM değeri: {ram_raw}"))?;
    let ram_mb = match ram_mb_override {
        Some(mb) => mb,
        None => parsed_ram_gb
            .checked_mul(1024)
            .filter(|&mb| mb <= MAX_RAM_MB)
            .ok_or_else(|| format!("[HATA] RAM değeri desteklenen sınırı aşıyor: {ram_raw}"))?,
    };
    let ram_gb = ram_mb.div_ceil(1024).max(1);
    let cpu_cores = parse_positive_int(cpu_raw)
        .ok_or_else(|| format!("[HATA] Geçersiz CPU çekirdek değeri: {cpu_raw}"))?;
    if !is_valid_resolution(res_raw) {
        return Err(format!("[HATA] Geçersiz ekran çözünürlüğü: {res_raw}"));
    }

    let share_folder = parse_bool_flag(share_raw)?;
    let audio = parse_bool_flag(audio_raw)?;
    let net = parse_bool_flag(net_raw)?;
    let seccomp = parse_bool_flag(seccomp_raw)?;

    let rootfs = rootfs_override.unwrap_or_else(|| PathBuf::from(DEFAULT_ROOTFS));
    let share_dir = share_dir_override.unwrap_or_else(resolve_default_share_dir);
    if experimental_writable && mode != SandboxMode::Rootfs {
        return Err(
            "[HATA] --experimental-writable yalnızca --mode rootfs (Tam İzole RootFS) modunda kullanılabilir; host modunda reddedildi."
                .into(),
        );
    }
    if experimental_sudo && mode != SandboxMode::Rootfs {
        return Err(
            "[HATA] --experimental-sudo yalnızca --mode rootfs (Tam İzole RootFS) modunda kullanılabilir; host modunda reddedildi."
                .into(),
        );
    }

    Ok(CliAction::Run(SandboxConfig {
        mode,
        desktop,
        display_backend,
        ram_gb,
        ram_mb,
        cpu_cores,
        resolution: res_raw.to_string(),
        fullscreen,
        share_folder,
        audio,
        net,
        seccomp,
        rootfs,
        share_dir,
        import_files,
        experimental_writable,
        experimental_sudo,
        pids_max,
        disable_swap,
        strict_seccomp,
        identity_mask,
        quarantine_export,
        landlock,
        non_dumpable,
    }))
}

fn parse_exec_bwrap(args: &[String]) -> Result<CliAction, String> {
    if args.is_empty() {
        return Err("[HATA] --exec-bwrap için json dosya yolu eksik.".into());
    }
    let bwrap_json = PathBuf::from(&args[0]);
    let mut seccomp_bpf = None;
    let mut multi_uid = None;
    let mut idx = 1;
    while idx < args.len() && args[idx] != "--" {
        match args[idx].as_str() {
            "--seccomp-bpf" => {
                idx += 1;
                if idx >= args.len() {
                    return Err("[HATA] --seccomp-bpf yolu eksik.".into());
                }
                seccomp_bpf = Some(PathBuf::from(&args[idx]));
                idx += 1;
            }
            "--multi-uid" => {
                idx += 1;
                if idx >= args.len() {
                    return Err("[HATA] --multi-uid aralığı eksik.".into());
                }
                multi_uid = Some(MultiUidSpec::parse(&args[idx])?);
                idx += 1;
            }
            other => {
                return Err(format!(
                    "[HATA] --exec-bwrap için bilinmeyen seçenek: {other}"
                ));
            }
        }
    }
    if idx >= args.len() || args[idx] != "--" {
        return Err("[HATA] --exec-bwrap için '--' ayırıcısı eksik.".into());
    }
    let tail = &args[idx + 1..];
    let (cmd, fallback_cmd) =
        if let Some(sep_pos) = tail.iter().position(|a| a == FALLBACK_CMD_SENTINEL) {
            let primary = tail[..sep_pos].to_vec();
            let fallback = tail[sep_pos + 1..].to_vec();
            if fallback.is_empty() {
                return Err("[HATA] --exec-bwrap yedek komut eksik.".into());
            }
            (primary, Some(fallback))
        } else {
            (tail.to_vec(), None)
        };
    if cmd.is_empty() {
        return Err("[HATA] --exec-bwrap çalıştırılacak komut eksik.".into());
    }
    Ok(CliAction::ExecBwrap {
        bwrap_json,
        seccomp_bpf,
        multi_uid,
        cmd,
        fallback_cmd,
    })
}

fn parse_status(args: &[String]) -> Result<CliAction, String> {
    let mut json = false;
    let mut rootfs_override: Option<PathBuf> = env::var_os("SAFEBOX_ROOTFS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(CliAction::Help),
            "--rootfs" => {
                i += 1;
                if i >= args.len() || args[i].is_empty() || args[i].starts_with('-') {
                    return Err(
                        "[HATA] --rootfs parametresi için bir dizin yolu gereklidir.".into(),
                    );
                }
                rootfs_override = Some(PathBuf::from(&args[i]));
            }
            s if s.starts_with("--rootfs=") => {
                let val = &s["--rootfs=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --rootfs parametresi boş olamaz.".into());
                }
                rootfs_override = Some(PathBuf::from(val));
            }
            other => {
                return Err(format!(
                    "[HATA] status alt komutu için bilinmeyen argüman: {other}"
                ));
            }
        }
        i += 1;
    }
    Ok(CliAction::Status {
        json,
        rootfs: rootfs_override.unwrap_or_else(|| PathBuf::from(DEFAULT_ROOTFS)),
    })
}

fn parse_rootfs(args: &[String]) -> Result<CliAction, String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(
            "[HATA] rootfs alt komutu gereklidir (info, verify, clean-cache veya rollback).".into(),
        );
    };
    let action = match sub {
        "info" => RootfsAction::Info,
        "verify" => RootfsAction::Verify,
        "clean-cache" => RootfsAction::CleanCache,
        "rollback" => RootfsAction::Rollback,
        "-h" | "--help" => return Ok(CliAction::Help),
        other => {
            return Err(format!(
                "[HATA] Bilinmeyen rootfs alt komutu: {other} (info, verify, clean-cache veya rollback olmalı)"
            ));
        }
    };
    let mut json = false;
    let mut rootfs_override: Option<PathBuf> = env::var_os("SAFEBOX_ROOTFS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "-h" | "--help" => return Ok(CliAction::Help),
            "--rootfs" => {
                i += 1;
                if i >= args.len() || args[i].is_empty() || args[i].starts_with('-') {
                    return Err(
                        "[HATA] --rootfs parametresi için bir dizin yolu gereklidir.".into(),
                    );
                }
                rootfs_override = Some(PathBuf::from(&args[i]));
            }
            s if s.starts_with("--rootfs=") => {
                let val = &s["--rootfs=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --rootfs parametresi boş olamaz.".into());
                }
                rootfs_override = Some(PathBuf::from(val));
            }
            other => {
                return Err(format!(
                    "[HATA] rootfs alt komutu için bilinmeyen argüman: {other}"
                ));
            }
        }
        i += 1;
    }
    Ok(CliAction::Rootfs {
        action,
        json,
        rootfs: rootfs_override.unwrap_or_else(|| PathBuf::from(DEFAULT_ROOTFS)),
    })
}

fn parse_positive_int(s: &str) -> Option<u32> {
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|&n| n >= 1)
}

fn parse_pids_max(s: &str) -> Result<u32, String> {
    let val = parse_positive_int(s).ok_or_else(|| {
        format!(
            "[HATA] Geçersiz --pids-max değeri: {s} ({MIN_PIDS_MAX}-{MAX_PIDS_MAX} arası tam sayı olmalı)"
        )
    })?;
    if !(MIN_PIDS_MAX..=MAX_PIDS_MAX).contains(&val) {
        return Err(format!(
            "[HATA] --pids-max aralığı dışında: {val} ({MIN_PIDS_MAX}-{MAX_PIDS_MAX} arası olmalı)"
        ));
    }
    Ok(val)
}

fn parse_ram_mb(s: &str) -> Result<u32, String> {
    let val = parse_positive_int(s).ok_or_else(|| {
        format!(
            "[HATA] Geçersiz --ram-mb değeri: {s} ({MIN_RAM_MB}-{MAX_RAM_MB} arası tam sayı olmalı)"
        )
    })?;
    if !(MIN_RAM_MB..=MAX_RAM_MB).contains(&val) {
        return Err(format!(
            "[HATA] --ram-mb aralığı dışında: {val} ({MIN_RAM_MB}-{MAX_RAM_MB} arası olmalı)"
        ));
    }
    Ok(val)
}

pub fn parse_memtotal_mb(meminfo: &str) -> Option<u32> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            let mb = kb / 1024;
            if mb == 0 {
                return None;
            }
            return u32::try_from(mb).ok();
        }
    }
    None
}

pub fn host_total_ram_mb() -> Option<u32> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_memtotal_mb(&raw)
}

pub fn clamp_resource_limits(
    requested_cpu: u32,
    requested_ram_mb: u32,
    host_cpus: usize,
    host_ram_mb: Option<u32>,
) -> (u32, u32, bool, bool) {
    let max_cpu = u32::try_from(host_cpus.max(1)).unwrap_or(u32::MAX);
    let clamped_cpu = requested_cpu.clamp(1, max_cpu);
    let cpu_clamped = clamped_cpu != requested_cpu;

    let min_ram = match host_ram_mb {
        Some(total) if total > 0 => MIN_RAM_MB.min(total),
        _ => MIN_RAM_MB,
    };
    let max_ram = host_ram_mb.filter(|&v| v > 0).unwrap_or(MAX_RAM_MB);
    let clamped_ram_mb = requested_ram_mb.clamp(min_ram, max_ram);
    let ram_clamped = clamped_ram_mb != requested_ram_mb;

    (clamped_cpu, clamped_ram_mb, cpu_clamped, ram_clamped)
}

fn is_valid_resolution(s: &str) -> bool {
    let Some((w, h)) = s.split_once('x') else {
        return false;
    };
    !w.is_empty()
        && !h.is_empty()
        && w.bytes().all(|b| b.is_ascii_digit())
        && h.bytes().all(|b| b.is_ascii_digit())
        && w.parse::<u32>()
            .ok()
            .filter(|&v| (320..=16384).contains(&v))
            .is_some()
        && h.parse::<u32>()
            .ok()
            .filter(|&v| (240..=16384).contains(&v))
            .is_some()
}

fn parse_bool_flag(s: &str) -> Result<bool, String> {
    match s {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!(
            "[HATA] Geçersiz boolean parametre değeri: {s} (0 veya 1 olmalı)"
        )),
    }
}

pub fn find_in_path(bin_name: &str) -> Option<PathBuf> {
    if Path::new(bin_name).is_absolute() {
        let candidate = PathBuf::from(bin_name);
        return sys::is_executable_file(&candidate).then_some(candidate);
    }
    if let Some(snap_dir) = env::var_os("SNAP").filter(|v| !v.is_empty()) {
        let snap_root = PathBuf::from(snap_dir);
        for sub in ["usr/bin", "bin"] {
            let candidate = snap_root.join(sub).join(bin_name);
            if sys::is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    let allow_path_override = env::var_os("SAFEBOX_ALLOW_PATH_OVERRIDE").is_some_and(|v| v == "1");
    let search_system = || {
        for dir in [Path::new("/usr/bin"), Path::new("/bin")] {
            let candidate = dir.join(bin_name);
            if sys::is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
        None
    };
    let search_env_path = || {
        let path_var = env::var_os("PATH")?;
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if sys::is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
        None
    };
    if allow_path_override {
        search_env_path().or_else(search_system)
    } else {
        search_system().or_else(search_env_path)
    }
}

pub fn is_squashfs_image(path: &Path) -> bool {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < 96 {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && &magic == b"hsqs"
}

pub fn find_bundled_squashfs(share_dir: &Path) -> Option<PathBuf> {
    let candidate = share_dir.join(SQUASHFS_FILENAME);
    if is_squashfs_image(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

pub fn validate_rootfs_dir(rootfs: &Path) -> bool {
    let complete = rootfs.join(".safebox-rootfs-complete").is_file();
    let has_bash = sys::is_executable_file(&rootfs.join("bin/bash"))
        || sys::is_executable_file(&rootfs.join("usr/bin/bash"));
    let has_xfce = sys::is_executable_file(&rootfs.join("usr/bin/xfce4-session"))
        || sys::is_executable_file(&rootfs.join("usr/bin/startxfce4"));
    complete && has_bash && has_xfce
}

pub fn validate_rootfs(rootfs: &Path) -> bool {
    is_squashfs_image(rootfs) || validate_rootfs_dir(rootfs)
}

pub fn validate_rootfs_with_share(rootfs: &Path, share_dir: &Path) -> bool {
    validate_rootfs(rootfs)
        || (rootfs == Path::new(DEFAULT_ROOTFS) && find_bundled_squashfs(share_dir).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::{env, fs, process};

    fn make_file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn resolves_guest_assets_from_installed_and_checkout_layouts() {
        let tmp = env::temp_dir().join(format!("safebox_share_resolution_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let installed_bin = tmp.join("installed/bin/safebox-core");
        let installed_share = tmp.join("installed/share/safebox");
        make_file(&installed_bin);
        make_file(&installed_share.join("guest-init"));
        assert_eq!(
            resolve_share_dir_from_executable(&installed_bin),
            Some(installed_share)
        );

        let checkout_bin = tmp.join("checkout/target/release/safebox-core");
        let checkout_share = tmp.join("checkout/usr/share/safebox");
        make_file(&checkout_bin);
        make_file(&checkout_share.join("guest-init"));
        assert_eq!(
            resolve_share_dir_from_executable(&checkout_bin),
            Some(checkout_share)
        );

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn parses_defaults_and_flags() {
        let act = parse_args(["--rootfs", "/tmp/custom-rootfs", "--share-dir=/tmp/share"]).unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert_eq!(cfg.ram_gb, 4);
        assert_eq!(cfg.cpu_cores, 4);
        assert_eq!(cfg.resolution, "1366x768");
        assert_eq!(cfg.mode, SandboxMode::Rootfs);
        assert_eq!(cfg.desktop, DesktopEnvironment::Xfce);
        assert!(!cfg.share_folder);
        assert!(!cfg.audio);
        assert!(!cfg.net);
        assert!(cfg.seccomp);
        assert_eq!(cfg.rootfs, PathBuf::from("/tmp/custom-rootfs"));
        assert_eq!(cfg.share_dir, PathBuf::from("/tmp/share"));
    }

    #[test]
    fn parses_mode_and_desktop_options() {
        let act =
            parse_args(["--mode", "rootfs", "--desktop=icewm", "4", "2", "1280x720"]).unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert_eq!(cfg.mode, SandboxMode::Rootfs);
        assert_eq!(cfg.desktop, DesktopEnvironment::Icewm);

        for legacy in [["--desktop", "cinnamon"], ["--desktop=cinnamon2d", "4"]] {
            let CliAction::Run(cfg) = parse_args(legacy).unwrap() else {
                panic!("expected Run");
            };
            assert_eq!(cfg.desktop, DesktopEnvironment::Xfce);
        }
    }

    #[test]
    fn parses_optional_import_file() {
        let act = parse_args(["--import-file", "/tmp/example.txt"]).unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert_eq!(cfg.import_files, vec![PathBuf::from("/tmp/example.txt")]);

        let multi = parse_args([
            "--import-file",
            "/tmp/one.txt",
            "--import-file=/tmp/two.pdf",
        ])
        .unwrap();
        let CliAction::Run(multi_cfg) = multi else {
            panic!("expected Run");
        };
        assert_eq!(
            multi_cfg.import_files,
            vec![PathBuf::from("/tmp/one.txt"), PathBuf::from("/tmp/two.pdf")]
        );

        assert!(parse_args(["--import-file"]).is_err());
        assert!(parse_args(["--import-file="]).is_err());
        assert!(parse_args(["--import-file", "--fullscreen"]).is_err());
        assert!(parse_args(["--rootfs", "--mode", "host"]).is_err());
        assert!(parse_args(["--share-dir", "--landlock"]).is_err());
        assert!(parse_args(["status", "--rootfs", "--json"]).is_err());
    }

    #[test]
    fn parses_stop_action_and_rejects_extra_arguments() {
        assert_eq!(parse_args(["stop"]), Ok(CliAction::Stop));
        assert!(parse_args(["stop", "unexpected"]).is_err());
    }

    #[test]
    fn rejects_invalid_inputs() {
        let cases = [
            vec!["abc", "2", "1366x768", "1", "1", "1", "1"],
            vec!["4", "0", "1366x768", "1", "1", "1", "1"],
            vec!["4", "2", "invalid_res", "1", "1", "1", "1"],
            vec!["4", "2", "0x768", "1", "1", "1", "1"],
            vec!["4", "2", "1366x768", "2", "1", "1", "1"],
            vec!["4", "2", "1366x768", "1", "1", "1", "9"],
            vec!["--mode", "invalid"],
            vec!["--desktop", "unknown"],
            vec!["--unknown-flag"],
        ];
        for args in cases {
            assert!(
                parse_args(args.clone()).is_err(),
                "expected error for {args:?}"
            );
        }
    }

    #[test]
    fn parses_exec_bwrap_bridge() {
        let act = parse_args([
            "--exec-bwrap",
            "/run/user/1000/safebox/bwrap.json",
            "--seccomp-bpf",
            "/run/user/1000/safebox/seccomp.bpf",
            "--",
            "bwrap",
            "--ro-bind",
            "/",
            "/",
        ])
        .unwrap();
        match act {
            CliAction::ExecBwrap {
                bwrap_json,
                seccomp_bpf,
                multi_uid,
                cmd,
                fallback_cmd,
            } => {
                assert_eq!(
                    bwrap_json,
                    PathBuf::from("/run/user/1000/safebox/bwrap.json")
                );
                assert_eq!(
                    seccomp_bpf,
                    Some(PathBuf::from("/run/user/1000/safebox/seccomp.bpf"))
                );
                assert_eq!(multi_uid, None);
                assert_eq!(cmd, vec!["bwrap", "--ro-bind", "/", "/"]);
                assert_eq!(fallback_cmd, None);
            }
            other => panic!("unexpected action: {other:?}"),
        }

        let multi_act = parse_args([
            "--exec-bwrap",
            "/run/user/1000/safebox/bwrap.json",
            "--multi-uid",
            "100000:65536:200000:65536",
            "--",
            "bwrap",
            "--cap-drop",
            "ALL",
            FALLBACK_CMD_SENTINEL,
            "bwrap",
            "--unshare-all",
        ])
        .unwrap();
        match multi_act {
            CliAction::ExecBwrap {
                multi_uid,
                cmd,
                fallback_cmd,
                ..
            } => {
                let spec = multi_uid.expect("expected multi_uid");
                assert_eq!(spec.subuid_start, 100000);
                assert_eq!(spec.subuid_count, 65536);
                assert_eq!(spec.subgid_start, 200000);
                assert_eq!(spec.mapped_count(), 65535);
                assert_eq!(cmd, vec!["bwrap", "--cap-drop", "ALL"]);
                assert_eq!(
                    fallback_cmd,
                    Some(vec!["bwrap".to_string(), "--unshare-all".to_string()])
                );
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }

    #[test]
    fn subid_range_parser_handles_all_valid_and_malformed_cases() {
        // Empty file and comments only
        assert_eq!(parse_subid_range("", Some("alice"), 1000), None);
        assert_eq!(
            parse_subid_range("# comment\n   \n# another\n", Some("alice"), 1000),
            None
        );

        // Normal valid record (username match)
        assert_eq!(
            parse_subid_range("alice:100000:65536\n", Some("alice"), 1000),
            Some(SubIdRange {
                start: 100000,
                count: 65536
            })
        );

        // Numeric UID match
        assert_eq!(
            parse_subid_range("1001:200000:65536\n", Some("bob"), 1001),
            Some(SubIdRange {
                start: 200000,
                count: 65536
            })
        );

        // Malformed lines BEFORE a valid user record must be skipped, not abort parsing
        let mixed = concat!(
            "# header comment\n",
            "corrupted_no_colons\n",
            "missing_count:100000\n",
            "extra:100000:65536:bonus\n",
            "non_numeric_start:abc:65536\n",
            "non_numeric_count:100000:xyz\n",
            "alice:notanumber:65536\n",
            "alice:100000:bad\n",
            "alice:0:65536\n",
            "alice:100000:999\n",
            "alice:4294967000:65536\n",
            "otheruser:300000:65536\n",
            "alice:165536:65536\n",
            "alice:231072:65536\n",
        );
        // First valid matching record is returned when multiple valid records exist
        assert_eq!(
            parse_subid_range(mixed, Some("alice"), 1000),
            Some(SubIdRange {
                start: 165536,
                count: 65536
            })
        );

        // Individual rejection cases
        assert_eq!(
            parse_subid_range("alice:0:65536\n", Some("alice"), 1000),
            None
        );
        assert_eq!(
            parse_subid_range("alice:100000:500\n", Some("alice"), 1000),
            None
        );
        assert_eq!(
            parse_subid_range("alice:4294967200:1000\n", Some("alice"), 1000),
            None
        );
        assert_eq!(
            parse_subid_range("alice:100000:65536:extra\n", Some("alice"), 1000),
            None
        );
        assert_eq!(
            parse_subid_range("alice:100000\n", Some("alice"), 1000),
            None
        );
        assert_eq!(
            parse_subid_range("bob:100000:65536\n", Some("alice"), 1000),
            None
        );
    }

    #[test]
    fn multi_uid_spec_parse_rejects_overflow_zero_and_small_ranges() {
        assert!(MultiUidSpec::parse("0:65536:100000:65536").is_err());
        assert!(MultiUidSpec::parse("100000:100:100000:65536").is_err());
        assert!(MultiUidSpec::parse("4294967000:65536:100000:65536").is_err());
        assert!(MultiUidSpec::parse("100000:65536:4294967000:65536").is_err());
        let ok = MultiUidSpec::parse("100000:65536:200000:65536").unwrap();
        assert_eq!(ok.mapped_count(), 65535);
    }

    #[test]
    fn runtime_paths_resolves_xdg_and_falls_back_cleanly() {
        let tmp = env::temp_dir().join(format!("safebox_core_sec_cfg_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let home = tmp.join("home");
        let xdg = tmp.join("xdg");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();

        let with_xdg = RuntimePaths::from_home_and_xdg(home.clone(), Some(xdg.clone()));
        assert_eq!(with_xdg.log_dir, home.join(".local/share/safebox"));
        assert_eq!(
            with_xdg.engine_log,
            home.join(".local/share/safebox/safebox-engine.log")
        );
        assert_eq!(with_xdg.runtime_dir, xdg.join("safebox"));

        let missing_xdg =
            RuntimePaths::from_home_and_xdg(home.clone(), Some(tmp.join("does_not_exist")));
        assert_eq!(
            missing_xdg.runtime_dir,
            home.join(".local/share/safebox/run")
        );

        let no_xdg = RuntimePaths::from_home_and_xdg(home.clone(), None);
        assert_eq!(no_xdg.runtime_dir, home.join(".local/share/safebox/run"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn find_in_path_prefers_system_usr_bin_unless_override_enabled() {
        let tmp = env::temp_dir().join(format!("safebox_find_path_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fake_dir = tmp.join("fake_bin");
        fs::create_dir_all(&fake_dir).unwrap();
        let fake_env = fake_dir.join("env");
        fs::write(&fake_env, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&fake_env, fs::Permissions::from_mode(0o755)).unwrap();

        let prev_path = env::var_os("PATH");
        let prev_override = env::var_os("SAFEBOX_ALLOW_PATH_OVERRIDE");
        let prev_snap = env::var_os("SNAP");
        env::remove_var("SNAP");
        env::set_var("PATH", &fake_dir);

        env::remove_var("SAFEBOX_ALLOW_PATH_OVERRIDE");
        let resolved_default = find_in_path("env");
        assert!(
            resolved_default.as_deref() == Some(Path::new("/usr/bin/env"))
                || resolved_default.as_deref() == Some(Path::new("/bin/env")),
            "expected system env binary, got {resolved_default:?}"
        );

        env::set_var("SAFEBOX_ALLOW_PATH_OVERRIDE", "1");
        assert_eq!(find_in_path("env"), Some(fake_env));

        match prev_path {
            Some(v) => env::set_var("PATH", v),
            None => env::remove_var("PATH"),
        }
        match prev_override {
            Some(v) => env::set_var("SAFEBOX_ALLOW_PATH_OVERRIDE", v),
            None => env::remove_var("SAFEBOX_ALLOW_PATH_OVERRIDE"),
        }
        match prev_snap {
            Some(v) => env::set_var("SNAP", v),
            None => env::remove_var("SNAP"),
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn experimental_writable_defaults_off_and_rejects_host_mode() {
        let act = parse_args(["--mode", "rootfs", "--share-dir=/tmp/nonexistent"]).unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert!(!cfg.experimental_writable);

        let act = parse_args([
            "--mode",
            "rootfs",
            "--experimental-writable",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert!(cfg.experimental_writable);

        let err = parse_args([
            "--mode",
            "host",
            "--experimental-writable",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap_err();
        assert!(err.contains("--experimental-writable"), "err={err}");

        let act = parse_args([
            "--mode",
            "rootfs",
            "--experimental-sudo",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap();
        let CliAction::Run(cfg) = act else {
            panic!("expected Run");
        };
        assert!(cfg.experimental_sudo);
        assert!(!cfg.experimental_writable);

        let err = parse_args([
            "--mode",
            "host",
            "--experimental-sudo",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap_err();
        assert!(err.contains("--experimental-sudo"), "err={err}");
    }

    #[test]
    fn parses_wave1_hardening_options_with_safe_defaults() {
        let CliAction::Run(def_cfg) = parse_args(["--share-dir=/tmp/nonexistent"]).unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(def_cfg.pids_max, DEFAULT_PIDS_MAX);
        assert!(def_cfg.disable_swap);
        assert!(!def_cfg.strict_seccomp);
        assert!(!def_cfg.identity_mask);
        assert!(!def_cfg.quarantine_export);
        assert!(!def_cfg.landlock);
        assert!(!def_cfg.non_dumpable);

        let CliAction::Run(custom) = parse_args([
            "--pids-max",
            "512",
            "--allow-swap",
            "--strict-seccomp",
            "--identity-mask",
            "--quarantine-export",
            "--landlock",
            "--non-dumpable",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(custom.pids_max, 512);
        assert!(!custom.disable_swap);
        assert!(custom.strict_seccomp);
        assert!(custom.identity_mask);
        assert!(custom.quarantine_export);
        assert!(custom.landlock);
        assert!(custom.non_dumpable);

        let CliAction::Run(eq_cfg) =
            parse_args(["--pids-max=2048", "--disable-swap", "--share-dir=/tmp/x"]).unwrap()
        else {
            panic!("expected Run");
        };
        assert_eq!(eq_cfg.pids_max, 2048);
        assert!(eq_cfg.disable_swap);

        assert!(parse_args(["--pids-max", "10"]).is_err());
        assert!(parse_args(["--pids-max", "999999"]).is_err());
        assert!(parse_args(["--pids-max", "abc"]).is_err());
    }

    #[test]
    fn parses_ram_mb_fullscreen_and_clamps_to_host_limits() {
        let CliAction::Run(cfg) = parse_args([
            "--ram-mb",
            "1536",
            "--fullscreen",
            "--share-dir=/tmp/nonexistent",
        ])
        .unwrap() else {
            panic!("expected Run");
        };
        assert_eq!(cfg.ram_mb, 1536);
        assert_eq!(cfg.ram_gb, 2);
        assert!(cfg.fullscreen);
        assert!(parse_args(["--ram-mb", "128"]).is_err());
        assert!(parse_args(["--ram-mb", "abc"]).is_err());

        let meminfo = "MemTotal:        8192000 kB\nMemFree:         4096000 kB\n";
        assert_eq!(parse_memtotal_mb(meminfo), Some(8000));
        assert_eq!(parse_memtotal_mb("MemFree: 1000 kB\n"), None);

        let (cpu, ram, cpu_clamped, ram_clamped) = clamp_resource_limits(8, 12000, 4, Some(8000));
        assert_eq!(cpu, 4);
        assert_eq!(ram, 8000);
        assert!(cpu_clamped);
        assert!(ram_clamped);

        let (cpu_ok, ram_ok, c2, r2) = clamp_resource_limits(2, 2048, 4, Some(8000));
        assert_eq!(cpu_ok, 2);
        assert_eq!(ram_ok, 2048);
        assert!(!c2);
        assert!(!r2);
    }
}
