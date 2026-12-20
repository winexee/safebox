//! SafeBox RootFS Setup Tool (Rust implementation).
//! Atomically creates and verifies the isolated Ubuntu Cinnamon RootFS.

use std::env;
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_ROOTFS_DIR: &str = "/var/lib/safebox/rootfs";
const DEFAULT_DISTRO: &str = "noble";
const COMPLETE_MARKER: &str = ".safebox-rootfs-complete";
const IN_PROGRESS_MARKER: &str = ".safebox-rootfs-in-progress";

const DPKG_NODOC_CONFIG: &str = "\
path-exclude=/usr/share/doc/*
path-include=/usr/share/doc/*/copyright
path-exclude=/usr/share/man/*
path-exclude=/usr/share/info/*
path-exclude=/usr/share/groff/*
path-exclude=/usr/share/lintian/*
path-exclude=/usr/share/locale/*
path-include=/usr/share/locale/locale.alias
path-include=/usr/share/locale/C/*
path-include=/usr/share/locale/en/*
path-include=/usr/share/locale/en_US/*
path-include=/usr/share/locale/en_GB/*
path-include=/usr/share/locale/tr/*
path-include=/usr/share/locale/tr_TR/*
";

const ROOTFS_DESKTOP_PACKAGES: &[&str] = &[
    // Keep policykit-1-gnome explicitly before cinnamon so apt satisfies
    // network-manager-gnome's OR dependency (gnome-shell | policykit-1-gnome)
    // without pulling gnome-shell, libmutter-*, or ubuntu-wallpapers*.
    "policykit-1-gnome",
    "cinnamon",
    "cinnamon-session",
    "cinnamon-control-center",
    "cinnamon-settings-daemon",
    "cinnamon-screensaver",
    "muffin",
    "cinnamon-l10n",
    "dconf-gsettings-backend",
    "librsvg2-common",
    "nemo",
    "gnome-terminal",
    "gnome-system-monitor",
    "gedit",
    "epiphany-browser",
    "adwaita-icon-theme",
    "dmz-cursor-theme",
    "gnome-themes-extra",
    "fonts-liberation",
    "fonts-dejavu-core",
    "dconf-cli",
    "dbus-x11",
    "locales",
    "language-pack-gnome-tr-base",
    "yaru-theme-icon",
    "yaru-theme-gtk",
    "xdg-utils",
    "libgtk-3-0",
    "gvfs",
];

const STAGE2_CLEANUP_SCRIPT: &str = "\
apt-get clean
rm -rf /var/lib/apt/lists/* /var/cache/apt/*.bin /var/cache/apt/archives/*.deb /var/cache/apt/archives/partial/* /usr/share/man/* /usr/share/info/* /usr/share/groff/* /usr/share/lintian/* /tmp/*
if [ -d /usr/share/doc ]; then find /usr/share/doc -mindepth 1 ! -type d ! -name copyright -delete && find /usr/share/doc -mindepth 1 -type d -empty -delete; fi
if [ -d /usr/share/locale ]; then find /usr/share/locale -mindepth 1 -maxdepth 1 ! -name locale.alias ! -name C ! -name en ! -name 'en_*' ! -name tr ! -name 'tr_*' -exec rm -rf {} +; fi
";

fn build_stage2_install_script() -> String {
    let packages = ROOTFS_DESKTOP_PACKAGES.join(" ");
    format!(
        "export DEBIAN_FRONTEND=noninteractive\n\
         apt-get update -qq -o Acquire::Languages=none\n\
         apt-get install -y --no-install-recommends policykit-1-gnome\n\
         apt-get install -y --no-install-recommends {packages}\n"
    )
}

const MS_BIND: u64 = 4096;
const MS_REC: u64 = 16384;
const MS_SLAVE: u64 = 1 << 19;
const MNT_DETACH: i32 = 2;
const STDIN_FILENO: i32 = 0;
const X_OK: i32 = 1;
const SIGHUP_NUM: i32 = 1;
const SIGINT_NUM: i32 = 2;
const SIGTERM_NUM: i32 = 15;
const SIG_ERR: usize = usize::MAX;
const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const LOCK_UN: i32 = 8;
const O_NONBLOCK: i32 = 0o4000;
#[cfg(target_arch = "aarch64")]
const O_DIRECTORY: i32 = 0o40000;
#[cfg(not(target_arch = "aarch64"))]
const O_DIRECTORY: i32 = 0o200000;
#[cfg(target_arch = "aarch64")]
const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(target_arch = "aarch64"))]
const O_NOFOLLOW: i32 = 0o400000;

static RECEIVED_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" {
    fn geteuid() -> u32;
    fn isatty(fd: i32) -> i32;
    fn access(pathname: *const u8, mode: i32) -> i32;
    fn mount(
        source: *const u8,
        target: *const u8,
        filesystemtype: *const u8,
        mountflags: u64,
        data: *const u8,
    ) -> i32;
    fn umount2(target: *const u8, flags: i32) -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn flock(fd: i32, operation: i32) -> i32;
}

extern "C" fn on_c_signal(sig: i32) {
    let _ = RECEIVED_SIGNAL.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
}

fn install_signal_handlers() {
    RECEIVED_SIGNAL.store(0, Ordering::SeqCst);
    for sig in [SIGHUP_NUM, SIGINT_NUM, SIGTERM_NUM] {
        let prev = unsafe { signal(sig, on_c_signal as *const () as usize) };
        if prev == SIG_ERR {
            print_warn(&format!("Sinyal ({sig}) işleyicisi kurulamadı."));
        }
    }
}

fn signal_exit_code(sig: i32) -> i32 {
    match sig {
        SIGHUP_NUM => 129,
        SIGINT_NUM => 130,
        SIGTERM_NUM => 143,
        other if other > 0 => 128 + other,
        _ => 1,
    }
}

/// Platform abstraction allowing security-critical setup paths to be unit-tested without root or debootstrap.
trait SetupPlatform {
    fn current_euid(&self) -> u32;
    fn is_root_user(&self) -> bool;
    fn stdin_is_tty(&self) -> bool;
    fn find_in_path(&self, bin: &str) -> bool;
    fn aborted_signal(&self) -> Option<i32>;
    fn install_signals(&self);
    fn bind_mount(&self, source: &Path, target: &Path) -> io::Result<()>;
    fn mountinfo_path(&self) -> PathBuf;
    fn unmount_target(&self, target: &Path) -> Result<(), String>;
    fn run_command(
        &self,
        prog: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
    ) -> Result<(), String>;
    fn chroot_version_check(&self, rootfs: &str, bin: &str) -> bool;
    fn read_host_resolv_conf(&self) -> io::Result<Vec<u8>>;
    fn dir_human_size(&self, path: &Path) -> String;
}

struct RealPlatform;

static REAL_PLATFORM: RealPlatform = RealPlatform;

impl SetupPlatform for RealPlatform {
    fn current_euid(&self) -> u32 {
        unsafe { geteuid() }
    }

    fn is_root_user(&self) -> bool {
        self.current_euid() == 0
    }

    fn stdin_is_tty(&self) -> bool {
        unsafe { isatty(STDIN_FILENO) == 1 }
    }

    fn find_in_path(&self, bin: &str) -> bool {
        find_in_path(bin)
    }

    fn aborted_signal(&self) -> Option<i32> {
        let sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
        if sig == 0 {
            None
        } else {
            Some(sig)
        }
    }

    fn install_signals(&self) {
        install_signal_handlers();
    }

    fn bind_mount(&self, source: &Path, target: &Path) -> io::Result<()> {
        bind_mount(source, target)
    }

    fn mountinfo_path(&self) -> PathBuf {
        PathBuf::from("/proc/self/mountinfo")
    }

    fn unmount_target(&self, target: &Path) -> Result<(), String> {
        let Ok(cstr) = CString::new(target.as_os_str().as_bytes()) else {
            return Err(format!("Geçersiz mount yolu: {}", target.display()));
        };
        let ptr = cstr.as_ptr().cast::<u8>();
        let rc = unsafe { umount2(ptr, 0) };
        if rc != 0 {
            let lazy_rc = unsafe { umount2(ptr, MNT_DETACH) };
            if lazy_rc != 0 {
                let err = io::Error::last_os_error();
                return Err(format!("umount başarısız ({}): {err}", target.display()));
            }
        }
        Ok(())
    }

    fn run_command(
        &self,
        prog: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
    ) -> Result<(), String> {
        run_checked_cmd_with(prog, args, extra_env, self)
    }

    fn chroot_version_check(&self, rootfs: &str, bin: &str) -> bool {
        let st = Command::new("chroot")
            .args([rootfs, bin, "--version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        matches!(st, Ok(s) if s.success())
    }

    fn read_host_resolv_conf(&self) -> io::Result<Vec<u8>> {
        fs::read("/etc/resolv.conf")
    }

    fn dir_human_size(&self, path: &Path) -> String {
        dir_human_size(path)
    }
}

fn print_info(msg: &str) {
    println!("\x1b[0;34m[BİLGİ]\x1b[0m {msg}");
}

fn print_ok(msg: &str) {
    println!("\x1b[0;32m[  OK ]\x1b[0m {msg}");
}

fn print_warn(msg: &str) {
    println!("\x1b[1;33m[UYARI]\x1b[0m {msg}");
}

fn print_error(msg: &str) {
    eprintln!("\x1b[0;31m[HATA]\x1b[0m {msg}");
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SetupConfig {
    auto_yes: bool,
    rootfs_dir: PathBuf,
    distro: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    Run(SetupConfig),
    Help,
    Version,
}

fn validate_distro(distro: &str) -> Result<(), String> {
    if !distro.is_ascii()
        || distro.chars().any(|ch| ch.is_ascii_control())
        || !matches!(distro, "noble" | "jammy")
    {
        return Err(format!(
            "Desteklenmeyen veya güvenli olmayan dağıtım kod adı: {distro}"
        ));
    }
    Ok(())
}

struct SetupLock {
    _file: File,
}

impl SetupLock {
    #[cfg(test)]
    fn acquire(rootfs_dir: &Path) -> Result<Self, String> {
        Self::acquire_with(rootfs_dir, &REAL_PLATFORM)
    }

    fn acquire_with(rootfs_dir: &Path, platform: &dyn SetupPlatform) -> Result<Self, String> {
        let normalized_rootfs = inspect_path_components_no_symlinks(rootfs_dir)?;
        let Some(parent) = normalized_rootfs.parent() else {
            return Err("RootFS hedefi için geçerli bir üst dizin belirlenemedi.".into());
        };
        if parent.as_os_str().is_empty() {
            return Err("RootFS üst dizini boş olamaz.".into());
        }
        ensure_secure_rootfs_parent_with(parent, platform)?;

        let lock_path = parent.join(".safebox-setup.lock");
        let euid = platform.current_euid();
        let expected_dev_ino = match fs::symlink_metadata(&lock_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink()
                    || !meta.is_file()
                    || meta.uid() != euid
                    || (meta.mode() & 0o022) != 0
                {
                    return Err(format!(
                        "Kurulum kilidi türü, sahibi veya izinleri güvenli değil: {}",
                        lock_path.display()
                    ));
                }
                Some((meta.dev(), meta.ino()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                return Err(format!(
                    "Kurulum kilidi denetlenemedi ({}): {e}",
                    lock_path.display()
                ));
            }
        };

        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(&lock_path)
            .map_err(|e| format!("Kurulum kilidi açılamadı ({}): {e}", lock_path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|e| format!("Kurulum kilidi denetlenemedi: {e}"))?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.uid() != euid
            || (metadata.mode() & 0o022) != 0
        {
            return Err(format!(
                "Kurulum kilidi sahibi veya izinleri güvenli değil: {}",
                lock_path.display()
            ));
        }
        if let Some(expected) = expected_dev_ino {
            if (metadata.dev(), metadata.ino()) != expected {
                return Err(format!(
                    "Kurulum kilidi açılış sırasında değişti (TOCTOU): {}",
                    lock_path.display()
                ));
            }
        }
        if (metadata.mode() & 0o777) != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| {
                    format!(
                        "Kurulum kilidi izinleri (0600) sabitlenemedi ({}): {e}",
                        lock_path.display()
                    )
                })?;
        }
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::WouldBlock {
                return Err(format!(
                    "Başka bir SafeBox RootFS kurulumu devam ediyor (kilit: {})",
                    lock_path.display()
                ));
            }
            return Err(format!("Kurulum kilidi alınamadı: {err}"));
        }
        Ok(Self { _file: file })
    }
}

impl Drop for SetupLock {
    fn drop(&mut self) {
        unsafe {
            let _ = flock(self._file.as_raw_fd(), LOCK_UN);
        }
    }
}

fn parse_args<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut auto_yes = false;
    let mut rootfs_dir = PathBuf::from(DEFAULT_ROOTFS_DIR);
    let mut distro = DEFAULT_DISTRO.to_string();

    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        match arg.as_str() {
            "-y" | "--yes" | "--force" => auto_yes = true,
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--rootfs" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() {
                    return Err("--rootfs parametresi için bir dizin yolu gereklidir.".into());
                }
                rootfs_dir = PathBuf::from(&raw[i]);
            }
            _ if arg.starts_with("--rootfs=") => {
                let val = &arg["--rootfs=".len()..];
                if val.is_empty() {
                    return Err("--rootfs parametresi boş olamaz.".into());
                }
                rootfs_dir = PathBuf::from(val);
            }
            "--distro" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() {
                    return Err("--distro parametresi için sürüm adı gereklidir.".into());
                }
                distro = raw[i].clone();
            }
            _ if arg.starts_with("--distro=") => {
                let val = &arg["--distro=".len()..];
                if val.is_empty() {
                    return Err("--distro parametresi boş olamaz.".into());
                }
                distro = val.to_string();
            }
            _ => {
                return Err(format!("Bilinmeyen veya geçersiz parametre: {arg}"));
            }
        }
        i += 1;
    }

    let normalized_rootfs = validate_safe_rootfs_target(&rootfs_dir)?;
    validate_distro(&distro)?;

    Ok(CliAction::Run(SetupConfig {
        auto_yes,
        rootfs_dir: normalized_rootfs,
        distro,
    }))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                parts.pop();
            }
            Component::Normal(s) => parts.push(s.to_os_string()),
            Component::Prefix(p) => parts.push(p.as_os_str().to_os_string()),
        }
    }
    let mut out = PathBuf::from("/");
    for part in parts {
        out.push(part);
    }
    out
}

fn to_absolute_path(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("--rootfs yolu boş olamaz.".into());
    }
    if path.as_os_str().as_bytes().contains(&0) {
        return Err("Yol geçersiz NUL karakteri içeriyor.".into());
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(env::current_dir()
            .map_err(|e| format!("Geçerli çalışma dizini alınamadı: {e}"))?
            .join(path))
    }
}

fn check_existing_dir_component(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(format!(
                    "RootFS yolundaki sembolik bağlantı reddedildi: {}",
                    path.display()
                ));
            }
            if !metadata.is_dir() {
                return Err(format!(
                    "RootFS yolundaki bileşen bir dizin değil: {}",
                    path.display()
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!(
            "RootFS yol bileşeni denetlenemedi ({}): {e}",
            path.display()
        )),
    }
}

/// Inspects every component of `path` (before and after lexical `..` resolution) and verifies
/// that no existing component is a symlink or non-directory, and that the deepest existing
/// ancestor canonicalizes identically to itself (no hidden symlink bypass).
fn inspect_path_components_no_symlinks(path: &Path) -> Result<PathBuf, String> {
    let abs = to_absolute_path(path)?;
    let mut current = PathBuf::from("/");
    for component in abs.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(name) => {
                current.push(name);
                let _ = check_existing_dir_component(&current)?;
            }
            Component::Prefix(_) => {
                return Err("RootFS yolu geçersiz bir platform öneki içeriyor.".into());
            }
        }
    }

    let lexical = lexical_normalize(&abs);
    let mut prefix = PathBuf::from("/");
    let mut deepest_existing = PathBuf::from("/");
    for component in lexical.components() {
        if let Component::Normal(name) = component {
            prefix.push(name);
            if check_existing_dir_component(&prefix)? {
                deepest_existing = prefix.clone();
            }
        }
    }

    let canonical = fs::canonicalize(&deepest_existing).map_err(|e| {
        format!(
            "RootFS ata dizini doğrulanamadı ({}): {e}",
            deepest_existing.display()
        )
    })?;
    if canonical != deepest_existing {
        return Err(format!(
            "RootFS yolundaki sembolik bağlantı/takma ad reddedildi: {} -> {}",
            deepest_existing.display(),
            canonical.display()
        ));
    }

    Ok(lexical)
}

fn open_dir_nofollow(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW | O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("Dizin güvenle açılamadı ({}): {e}", path.display()))
}

fn verify_parent_metadata(
    metadata: &fs::Metadata,
    path: &Path,
    expected_uid: u32,
) -> Result<(), String> {
    let owner = metadata.uid();
    let mode = metadata.mode();
    let allowed_owner = owner == 0 || owner == expected_uid;
    let writable_by_others = (mode & 0o022) != 0;
    let safe_sticky_dir = owner == 0 && (mode & 0o1000) != 0;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || !allowed_owner
        || (writable_by_others && !safe_sticky_dir)
    {
        return Err(format!(
            "RootFS üst dizinin sahibi veya izinleri güvenli değil: {}",
            path.display()
        ));
    }
    Ok(())
}

fn verify_secure_parent_dir_with(path: &Path, platform: &dyn SetupPlatform) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| format!("RootFS üst dizini denetlenemedi ({}): {e}", path.display()))?;
    verify_parent_metadata(&metadata, path, platform.current_euid())
}

#[cfg(test)]
fn ensure_secure_rootfs_parent(parent: &Path) -> Result<(), String> {
    ensure_secure_rootfs_parent_with(parent, &REAL_PLATFORM)
}

fn ensure_secure_rootfs_parent_with(
    parent: &Path,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    let normalized = inspect_path_components_no_symlinks(parent)?;
    let mut current = PathBuf::from("/");
    for component in normalized.components() {
        if let Component::Normal(name) = component {
            current.push(name);
            match fs::symlink_metadata(&current) {
                Ok(_) => verify_secure_parent_dir_with(&current, platform)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    DirBuilder::new()
                        .mode(0o755)
                        .create(&current)
                        .map_err(|e| {
                            format!(
                                "RootFS üst dizini oluşturulamadı ({}): {e}",
                                current.display()
                            )
                        })?;
                    let dir_fd = open_dir_nofollow(&current)?;
                    dir_fd
                        .set_permissions(fs::Permissions::from_mode(0o755))
                        .map_err(|e| {
                            format!(
                                "RootFS üst dizini izinleri ayarlanamadı ({}): {e}",
                                current.display()
                            )
                        })?;
                    let fd_meta = dir_fd.metadata().map_err(|e| {
                        format!(
                            "RootFS üst dizini denetlenemedi ({}): {e}",
                            current.display()
                        )
                    })?;
                    verify_parent_metadata(&fd_meta, &current, platform.current_euid())?;
                }
                Err(error) => {
                    return Err(format!(
                        "RootFS üst dizini denetlenemedi ({}): {error}",
                        current.display()
                    ));
                }
            }
        }
    }
    Ok(())
}

fn verify_managed_metadata(
    metadata: &fs::Metadata,
    path: &Path,
    expected_uid: u32,
) -> Result<(), String> {
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != expected_uid
        || (metadata.mode() & 0o022) != 0
    {
        return Err(format!(
            "SafeBox dizininin türü, sahibi veya izinleri güvenli değil: {}",
            path.display()
        ));
    }
    Ok(())
}

fn verify_managed_directory_with(
    path: &Path,
    platform: &dyn SetupPlatform,
) -> Result<fs::Metadata, String> {
    let _ = inspect_path_components_no_symlinks(path)?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| format!("SafeBox dizini denetlenemedi ({}): {e}", path.display()))?;
    verify_managed_metadata(&metadata, path, platform.current_euid())?;
    Ok(metadata)
}

fn has_owned_regular_marker_with(dir: &Path, marker: &str, platform: &dyn SetupPlatform) -> bool {
    if inspect_path_components_no_symlinks(dir).is_err() {
        return false;
    }
    fs::symlink_metadata(dir.join(marker))
        .map(|metadata| {
            metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == platform.current_euid()
                && (metadata.mode() & 0o6022) == 0
        })
        .unwrap_or(false)
}

fn write_owned_marker_with(
    dir: &Path,
    marker: &str,
    mode: u32,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    let _ = verify_managed_directory_with(dir, platform)?;
    let marker_path = dir.join(marker);
    let euid = platform.current_euid();
    let expected_dev_ino = match fs::symlink_metadata(&marker_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink()
                || !meta.is_file()
                || meta.uid() != euid
                || (meta.mode() & 0o6022) != 0
            {
                return Err(format!(
                    "SafeBox işaret dosyası güvenli değil: {}",
                    marker_path.display()
                ));
            }
            Some((meta.dev(), meta.ino()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(format!(
                "SafeBox işaret dosyası denetlenemedi ({}): {e}",
                marker_path.display()
            ));
        }
    };

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(mode)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(&marker_path)
        .map_err(|e| {
            format!(
                "SafeBox işaret dosyası yazılamadı ({}): {e}",
                marker_path.display()
            )
        })?;
    let meta = file.metadata().map_err(|e| {
        format!(
            "SafeBox işaret dosyası doğrulanamadı ({}): {e}",
            marker_path.display()
        )
    })?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.uid() != euid {
        return Err(format!(
            "SafeBox işaret dosyası türü veya sahibi güvenli değil: {}",
            marker_path.display()
        ));
    }
    if let Some(expected) = expected_dev_ino {
        if (meta.dev(), meta.ino()) != expected {
            return Err(format!(
                "SafeBox işaret dosyası yazım sırasında değişti: {}",
                marker_path.display()
            ));
        }
    }
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|e| {
            format!(
                "SafeBox işaret dosyası izinleri ayarlanamadı ({}): {e}",
                marker_path.display()
            )
        })?;
    file.write_all(b"").map_err(|e| {
        format!(
            "SafeBox işaret dosyası yazılamadı ({}): {e}",
            marker_path.display()
        )
    })
}

#[cfg(test)]
fn create_private_tmp_dir(path: &Path) -> Result<(), String> {
    create_private_tmp_dir_with(path, &REAL_PLATFORM)
}

fn create_private_tmp_dir_with(path: &Path, platform: &dyn SetupPlatform) -> Result<(), String> {
    let normalized = inspect_path_components_no_symlinks(path)?;
    DirBuilder::new()
        .mode(0o755)
        .create(&normalized)
        .map_err(|e| {
            format!(
                "Geçici RootFS dizini oluşturulamadı ({}): {e}",
                normalized.display()
            )
        })?;
    let dir_fd = open_dir_nofollow(&normalized)?;
    dir_fd
        .set_permissions(fs::Permissions::from_mode(0o755))
        .map_err(|e| {
            format!(
                "Geçici RootFS izinleri ayarlanamadı ({}): {e}",
                normalized.display()
            )
        })?;
    let fd_meta = dir_fd.metadata().map_err(|e| {
        format!(
            "Geçici RootFS denetlenemedi ({}): {e}",
            normalized.display()
        )
    })?;
    verify_managed_metadata(&fd_meta, &normalized, platform.current_euid())
}

fn is_forbidden_system_path(normalized: &Path) -> bool {
    const EXACT_FORBIDDEN: &[&str] = &[
        "/",
        "/home",
        "/lost+found",
        "/mnt",
        "/media",
        "/opt",
        "/run",
        "/snap",
        "/srv",
        "/tmp",
        "/var",
        "/var/backups",
        "/var/cache",
        "/var/lib",
        "/var/log",
        "/var/mail",
        "/var/spool",
        "/var/tmp",
    ];
    const TREE_FORBIDDEN: &[&str] = &[
        "/bin",
        "/boot",
        "/dev",
        "/efi",
        "/etc",
        "/lib",
        "/lib32",
        "/lib64",
        "/libx32",
        "/proc",
        "/root",
        "/sbin",
        "/sys",
        "/usr",
        "/var/lock",
        "/var/run",
    ];

    if EXACT_FORBIDDEN.iter().any(|p| normalized == Path::new(p)) {
        return true;
    }
    TREE_FORBIDDEN
        .iter()
        .any(|p| normalized.starts_with(Path::new(p)))
}

fn validate_safe_rootfs_target(path: &Path) -> Result<PathBuf, String> {
    let normalized = inspect_path_components_no_symlinks(path)?;
    if is_forbidden_system_path(&normalized) {
        return Err(format!(
            "Güvenlik gereği kritik sistem dizini hedef olarak kullanılamaz: {}",
            normalized.display()
        ));
    }
    Ok(normalized)
}

fn ensure_no_mountpoints_under(dir: &Path, mountinfo_path: &Path) -> Result<(), String> {
    let active = try_find_mountpoints_under(dir, mountinfo_path)?;
    if let Some(first) = active.first() {
        return Err(format!(
            "{} altında aktif bağlama noktası (mount) tespit edildi; silme/taşıma iptal edildi: {}",
            dir.display(),
            first.display()
        ));
    }
    Ok(())
}

fn dir_is_safe_to_remove_as_incomplete_with(
    dir: &Path,
    platform: &dyn SetupPlatform,
) -> Result<bool, String> {
    let markers = [COMPLETE_MARKER, IN_PROGRESS_MARKER];
    if markers
        .iter()
        .any(|m| has_owned_regular_marker_with(dir, m, platform))
    {
        return Ok(true);
    }
    let mut entries =
        fs::read_dir(dir).map_err(|e| format!("Hedef dizin okunamadı ({}): {e}", dir.display()))?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(e)) => Err(format!(
            "Hedef dizin içeriği okunamadı ({}): {e}",
            dir.display()
        )),
    }
}

#[cfg(test)]
fn remove_incomplete_target_dir(dir: &Path) -> Result<(), String> {
    remove_incomplete_target_dir_with(dir, &REAL_PLATFORM)
}

fn remove_incomplete_target_dir_with(
    dir: &Path,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    let normalized = inspect_path_components_no_symlinks(dir)?;
    if is_forbidden_system_path(&normalized) {
        return Err(format!(
            "Kritik sistem dizini silinemez: {}",
            normalized.display()
        ));
    }
    let pre_meta = verify_managed_directory_with(&normalized, platform)?;
    ensure_no_mountpoints_under(&normalized, &platform.mountinfo_path())?;
    if !dir_is_safe_to_remove_as_incomplete_with(&normalized, platform)? {
        return Err(format!(
            "Hedef dizin ({}) boş değil ve SafeBox kurulumuna ait bir işaret dosyası içermiyor. Veri kaybını önlemek için silme işlemi iptal edildi.",
            normalized.display()
        ));
    }
    {
        let dir_fd = open_dir_nofollow(&normalized)?;
        let fd_meta = dir_fd
            .metadata()
            .map_err(|e| format!("Hedef dizin doğrulanamadı ({}): {e}", normalized.display()))?;
        verify_managed_metadata(&fd_meta, &normalized, platform.current_euid())?;
        if (fd_meta.dev(), fd_meta.ino()) != (pre_meta.dev(), pre_meta.ino()) {
            return Err(format!(
                "Hedef dizin silme öncesi değişti (TOCTOU): {}",
                normalized.display()
            ));
        }
    }
    fs::remove_dir_all(&normalized).map_err(|e| {
        format!(
            "Tamamlanmamış rootfs temizlenemedi ({}): {e}",
            normalized.display()
        )
    })
}

fn validate_old_rootfs_backup(old_dir: &Path, platform: &dyn SetupPlatform) -> Result<(), String> {
    let normalized = inspect_path_components_no_symlinks(old_dir)?;
    let _ = verify_managed_directory_with(&normalized, platform)?;
    ensure_no_mountpoints_under(&normalized, &platform.mountinfo_path())?;
    match fs::symlink_metadata(normalized.join(IN_PROGRESS_MARKER)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            return Err(format!(
                "Eski RootFS yedeği ({}) yarım kalmış kurulum işareti içeriyor; bozuk yedek geri yüklenmeyecek ve silinmeyecek.",
                normalized.display()
            ));
        }
        Err(e) => {
            return Err(format!(
                "Eski RootFS yedeği denetlenemedi ({}): {e}",
                normalized.display()
            ));
        }
    }
    if !has_owned_regular_marker_with(&normalized, COMPLETE_MARKER, platform) {
        return Err(format!(
            "Mevcut .old dizini ({}) doğrulanmış SafeBox RootFS yedeği değil; kullanıcı verisini korumak için dokunulmadı.",
            normalized.display()
        ));
    }
    Ok(())
}

fn safe_remove_verified_old_backup(
    old_dir: &Path,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    validate_old_rootfs_backup(old_dir, platform)?;
    let pre_meta = verify_managed_directory_with(old_dir, platform)?;
    {
        let dir_fd = open_dir_nofollow(old_dir)?;
        let fd_meta = dir_fd
            .metadata()
            .map_err(|e| format!("Eski yedek doğrulanamadı ({}): {e}", old_dir.display()))?;
        verify_managed_metadata(&fd_meta, old_dir, platform.current_euid())?;
        if (fd_meta.dev(), fd_meta.ino()) != (pre_meta.dev(), pre_meta.ino()) {
            return Err(format!(
                "Eski yedek silme öncesi değişti (TOCTOU): {}",
                old_dir.display()
            ));
        }
    }
    fs::remove_dir_all(old_dir).map_err(|e| format!("Eski yedek silinemedi: {e}"))
}

fn format_distro_label(distro: &str) -> String {
    match distro {
        "noble" => "Ubuntu 24.04 LTS (noble)".to_string(),
        "jammy" => "Ubuntu 22.04 LTS (jammy)".to_string(),
        "focal" => "Ubuntu 20.04 LTS (focal)".to_string(),
        "oracular" => "Ubuntu 24.10 (oracular)".to_string(),
        "plucky" => "Ubuntu 25.04 (plucky)".to_string(),
        "questing" => "Ubuntu 25.10 (questing)".to_string(),
        "resolute" => "Ubuntu 26.04 LTS (resolute)".to_string(),
        other => format!("Ubuntu ({other})"),
    }
}

fn companion_path(rootfs_dir: &Path, suffix: &str) -> PathBuf {
    let normalized = if rootfs_dir.is_absolute() {
        lexical_normalize(rootfs_dir)
    } else {
        rootfs_dir.to_path_buf()
    };
    let mut os = normalized.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

struct SetupGuard<'a> {
    rootfs_dir: PathBuf,
    rootfs_tmp: PathBuf,
    rootfs_old: PathBuf,
    setup_complete: bool,
    rollback_armed: bool,
    cleaned: bool,
    platform: &'a dyn SetupPlatform,
}

#[cfg(test)]
impl SetupGuard<'static> {
    fn new(rootfs_dir: PathBuf) -> Self {
        Self::new_with(rootfs_dir, &REAL_PLATFORM)
    }
}

impl<'a> SetupGuard<'a> {
    fn new_with(rootfs_dir: PathBuf, platform: &'a dyn SetupPlatform) -> Self {
        let normalized_dir = if rootfs_dir.is_absolute() {
            lexical_normalize(&rootfs_dir)
        } else {
            rootfs_dir
        };
        let rootfs_tmp = companion_path(&normalized_dir, ".tmp");
        let rootfs_old = companion_path(&normalized_dir, ".old");
        Self {
            rootfs_dir: normalized_dir,
            rootfs_tmp,
            rootfs_old,
            setup_complete: false,
            rollback_armed: false,
            cleaned: false,
            platform,
        }
    }

    fn unmount_rootfs_tmp(&self) -> Result<(), String> {
        unmount_submounts_under_with(
            &self.rootfs_tmp,
            &self.platform.mountinfo_path(),
            self.platform,
        )
    }

    fn safe_remove_tmp(&self) -> Result<(), String> {
        inspect_path_components_no_symlinks(&self.rootfs_tmp)?;
        match fs::symlink_metadata(&self.rootfs_tmp) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "{} denetlenemedi: {error}",
                    self.rootfs_tmp.display()
                ));
            }
            Ok(_) => {
                let _ = verify_managed_directory_with(&self.rootfs_tmp, self.platform)?;
            }
        }
        if let Err(e) = self.unmount_rootfs_tmp() {
            return Err(format!(
                "{} altındaki sanal dosya sistemleri (proc/dev/sys) ayrılamadı; güvenli silme iptal edildi: {e}",
                self.rootfs_tmp.display()
            ));
        }
        remove_incomplete_target_dir_with(&self.rootfs_tmp, self.platform)
    }

    fn cleanup_report(&mut self) -> Result<(), String> {
        if self.cleaned {
            return Ok(());
        }
        self.cleaned = true;

        if !self.rollback_armed || self.setup_complete {
            return Ok(());
        }

        let mut errors: Vec<String> = Vec::new();
        if let Err(e) = self.safe_remove_tmp() {
            errors.push(e);
        }

        match fs::symlink_metadata(&self.rootfs_old) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                errors.push(format!(
                    "Eski yedek denetlenemedi ({}): {e}",
                    self.rootfs_old.display()
                ));
            }
            Ok(_) => match validate_old_rootfs_backup(&self.rootfs_old, self.platform) {
                Err(e) => errors.push(e),
                Ok(()) => match fs::symlink_metadata(&self.rootfs_dir) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        if let Err(e) = inspect_path_components_no_symlinks(&self.rootfs_dir) {
                            errors.push(e);
                        } else {
                            print_warn("Kurulum başarısız oldu, eski rootfs geri yükleniyor...");
                            if let Err(e) = fs::rename(&self.rootfs_old, &self.rootfs_dir) {
                                errors.push(format!("Eski rootfs geri yüklenemedi: {e}"));
                            }
                        }
                    }
                    Ok(_) => {
                        if has_owned_regular_marker_with(
                            &self.rootfs_dir,
                            COMPLETE_MARKER,
                            self.platform,
                        ) {
                            print_info(&format!(
                                "Mevcut çalışan RootFS korundu ({}); .old yedeğine dokunulmadı.",
                                self.rootfs_dir.display()
                            ));
                        } else {
                            errors.push(format!(
                                "Hedef yol ({}) zaten mevcut olduğundan .old yedeği üzerine taşınmadı ve korundu.",
                                self.rootfs_dir.display()
                            ));
                        }
                    }
                    Err(e) => {
                        errors.push(format!(
                            "Hedef yol denetlenemedi ({}): {e}",
                            self.rootfs_dir.display()
                        ));
                    }
                },
            },
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(" | "))
        }
    }

    fn cleanup(&mut self) {
        if let Err(e) = self.cleanup_report() {
            for part in e.split(" | ") {
                print_error(part);
            }
        }
    }
}

impl Drop for SetupGuard<'_> {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[derive(Debug, Clone)]
struct MountEntry {
    mount_id: u64,
    parent_id: u64,
    path: PathBuf,
    line_index: usize,
}

fn try_find_mountpoints_under(root: &Path, mountinfo_path: &Path) -> Result<Vec<PathBuf>, String> {
    let content = fs::read_to_string(mountinfo_path).map_err(|e| {
        format!(
            "Bağlama tablosu okunamadı ({}); güvenlik nedeniyle işlem durduruldu: {e}",
            mountinfo_path.display()
        )
    })?;
    let normalized_root = if root.is_absolute() {
        lexical_normalize(root)
    } else {
        root.to_path_buf()
    };
    let mut entries: Vec<MountEntry> = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5 {
            let mount_id = parts[0].parse::<u64>().unwrap_or(idx as u64);
            let parent_id = parts[1].parse::<u64>().unwrap_or(0);
            let mp = decode_mountinfo_path(parts[4]);
            let mp_path = PathBuf::from(&mp);
            if mp_path.starts_with(&normalized_root) {
                entries.push(MountEntry {
                    mount_id,
                    parent_id,
                    path: mp_path,
                    line_index: idx,
                });
            }
        }
    }
    // Order deepest path components first (breaking depth ties by length then newest mountinfo entry),
    // and ensure parent_id dependencies are never ordered ahead of their children.
    entries.sort_by_key(|e| {
        (
            std::cmp::Reverse(e.path.components().count()),
            std::cmp::Reverse(e.path.as_os_str().len()),
            std::cmp::Reverse(e.line_index),
        )
    });

    // Topological refinement so a child mount (parent_id -> mount_id) always precedes its parent.
    let mut changed = true;
    let mut passes = 0usize;
    while changed && passes <= entries.len() {
        changed = false;
        passes += 1;
        for i in 0..entries.len() {
            for j in (i + 1)..entries.len() {
                if entries[j].parent_id == entries[i].mount_id
                    && entries[j].mount_id != entries[i].mount_id
                {
                    let child = entries.remove(j);
                    entries.insert(i, child);
                    changed = true;
                    break;
                }
            }
            if changed {
                break;
            }
        }
    }

    Ok(entries.into_iter().map(|e| e.path).collect())
}

#[cfg(test)]
fn find_mountpoints_under(root: &Path, mountinfo_path: &Path) -> Vec<PathBuf> {
    try_find_mountpoints_under(root, mountinfo_path).unwrap_or_default()
}

fn decode_mountinfo_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            match &bytes[i + 1..i + 4] {
                b"040" => {
                    out.push(b' ');
                    i += 4;
                    continue;
                }
                b"011" => {
                    out.push(b'\t');
                    i += 4;
                    continue;
                }
                b"012" => {
                    out.push(b'\n');
                    i += 4;
                    continue;
                }
                b"134" => {
                    out.push(b'\\');
                    i += 4;
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn unmount_submounts_under_with(
    root: &Path,
    mountinfo_path: &Path,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    let targets = try_find_mountpoints_under(root, mountinfo_path)?;
    for target in targets {
        platform.unmount_target(&target)?;
    }
    let remaining = try_find_mountpoints_under(root, mountinfo_path)?;
    if let Some(still_mounted) = remaining.first() {
        return Err(format!(
            "Bağlama noktası ayrıldıktan sonra hâlâ aktif ({}); silme iptal edildi",
            still_mounted.display()
        ));
    }
    Ok(())
}

fn ensure_subdir_no_symlinks(base: &Path, rel: &Path) -> Result<PathBuf, String> {
    inspect_path_components_no_symlinks(base)?;
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                cur.push(seg);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return Err(format!(
                                "Geçici kök dizin içinde sembolik bağlantı/geçersiz yol tespit edildi: {}",
                                cur.display()
                            ));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        DirBuilder::new().mode(0o755).create(&cur).map_err(|err| {
                            format!("Alt dizin oluşturulamadı ({}): {err}", cur.display())
                        })?;
                    }
                    Err(e) => {
                        return Err(format!("Alt dizin denetlenemedi ({}): {e}", cur.display()));
                    }
                }
            }
            _ => {
                return Err(format!(
                    "Geçersiz göreli alt dizin bileşeni: {}",
                    rel.display()
                ));
            }
        }
    }
    Ok(cur)
}

fn ensure_etc_hosts_mountpoint(base: &Path, platform: &dyn SetupPlatform) -> Result<(), String> {
    let etc_dir = ensure_subdir_no_symlinks(base, Path::new("etc"))?;
    let hosts_path = etc_dir.join("hosts");
    match fs::symlink_metadata(&hosts_path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(format!(
            "etc/hosts normal bir dosya değil (symlink veya dizin reddedildi): {}",
            hosts_path.display()
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => write_tmp_regular_file(
            base,
            Path::new("etc/hosts"),
            b"127.0.0.1 localhost\n::1 localhost\n",
            0o644,
            false,
            platform,
        ),
        Err(e) => Err(format!(
            "etc/hosts denetlenemedi ({}): {e}",
            hosts_path.display()
        )),
    }
}

fn write_tmp_regular_file(
    base: &Path,
    rel_file: &Path,
    contents: &[u8],
    mode: u32,
    unlink_existing_leaf: bool,
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    let rel_parent = rel_file.parent().unwrap_or_else(|| Path::new(""));
    let parent_dir = ensure_subdir_no_symlinks(base, rel_parent)?;
    let Some(file_name) = rel_file.file_name() else {
        return Err("Geçersiz dosya yolu.".into());
    };
    let dst = parent_dir.join(file_name);
    if unlink_existing_leaf {
        match fs::symlink_metadata(&dst) {
            Ok(m) => {
                if m.is_dir() {
                    return Err(format!(
                        "Beklenen dosya yolunda dizin bulundu: {}",
                        dst.display()
                    ));
                }
                fs::remove_file(&dst)
                    .map_err(|e| format!("Hedef dosya değiştirilemedi ({}): {e}", dst.display()))?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "Hedef dosya denetlenemedi ({}): {e}",
                    dst.display()
                ));
            }
        }
    }
    let mut options = OpenOptions::new();
    if unlink_existing_leaf {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    let mut file = options
        .write(true)
        .mode(mode)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(&dst)
        .map_err(|e| format!("Dosya yazılamadı ({}): {e}", dst.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("Dosya doğrulanamadı ({}): {e}", dst.display()))?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.uid() != platform.current_euid() {
        return Err(format!(
            "Yazılan dosyanın türü veya sahibi güvenli değil: {}",
            dst.display()
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|e| format!("Dosya izinleri ayarlanamadı ({}): {e}", dst.display()))?;
    file.write_all(contents)
        .map_err(|e| format!("Dosya içeriği yazılamadı ({}): {e}", dst.display()))
}

fn bind_mount(source: &Path, target: &Path) -> io::Result<()> {
    let src_meta = fs::metadata(source)?;
    if !src_meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "mount source is not a directory",
        ));
    }
    inspect_path_components_no_symlinks(target)
        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
    match fs::symlink_metadata(target) {
        Ok(m) => {
            if m.file_type().is_symlink() || !m.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "mount target is symlink or non-directory",
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            DirBuilder::new().mode(0o755).create(target)?;
        }
        Err(e) => return Err(e),
    }
    let src_c = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid source path"))?;
    let dst_c = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid target path"))?;
    let rc = unsafe {
        mount(
            src_c.as_ptr().cast::<u8>(),
            dst_c.as_ptr().cast::<u8>(),
            std::ptr::null(),
            MS_BIND,
            std::ptr::null(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // Isolate submount/umount propagation from the host namespace.
    let slave_rc = unsafe {
        mount(
            std::ptr::null(),
            dst_c.as_ptr().cast::<u8>(),
            std::ptr::null(),
            MS_REC | MS_SLAVE,
            std::ptr::null(),
        )
    };
    if slave_rc == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        let _ = unsafe { umount2(dst_c.as_ptr().cast::<u8>(), MNT_DETACH) };
        Err(err)
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(cstr) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { access(cstr.as_ptr().cast::<u8>(), X_OK) == 0 }
}

fn find_in_path(bin: &str) -> bool {
    let Some(path_var) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path_var).any(|dir| is_executable_file(&dir.join(bin)))
}

#[cfg(test)]
fn is_root() -> bool {
    REAL_PLATFORM.is_root_user()
}

fn check_aborted_signal_with(platform: &dyn SetupPlatform) -> Result<(), i32> {
    if let Some(sig) = platform.aborted_signal() {
        print_warn(&format!("Sinyal alındı ({sig}), temizlik yapılıyor..."));
        return Err(signal_exit_code(sig));
    }
    Ok(())
}

fn run_checked_cmd_with(
    prog: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
    platform: &dyn SetupPlatform,
) -> Result<(), String> {
    check_aborted_signal_with(platform)
        .map_err(|code| format!("İşlem sinyal ile durduruldu (kod {code})"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("'{prog}' çalıştırılamadı: {e}"))?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if let Err(code) = check_aborted_signal_with(platform) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("İşlem sinyal ile durduruldu (kod {code})"));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("'{prog}' beklenemedi: {e}"));
            }
        }
    };
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "'{prog}' başarısız oldu (çıkış kodu: {:?})",
            status.code()
        ))
    }
}

fn dir_human_size(path: &Path) -> String {
    if let Ok(out) = Command::new("du").args(["-x", "-sh"]).arg(path).output() {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .next()
            {
                return first.to_string();
            }
        }
    }
    "bilinmiyor".to_string()
}

fn print_help() {
    println!("Kullanım: sudo safebox-setup [-y|--yes] [--rootfs <YOL>] [--distro <SÜRÜM>]");
}

fn abort_exit_code(platform: &dyn SetupPlatform) -> i32 {
    platform.aborted_signal().map_or(1, signal_exit_code)
}

fn run_setup(cfg: SetupConfig) -> i32 {
    run_setup_with(cfg, &REAL_PLATFORM)
}

fn run_setup_with(cfg: SetupConfig, platform: &dyn SetupPlatform) -> i32 {
    let rootfs_dir = match validate_safe_rootfs_target(&cfg.rootfs_dir) {
        Ok(p) => p,
        Err(e) => {
            print_error(&e);
            return 1;
        }
    };
    if let Err(e) = validate_distro(&cfg.distro) {
        print_error(&e);
        return 1;
    }

    if !platform.is_root_user() {
        print_error("Bu betik root yetkisi gerektirir!");
        println!("Kullanım: sudo safebox-setup");
        return 1;
    }

    platform.install_signals();
    if let Err(code) = check_aborted_signal_with(platform) {
        return code;
    }

    let _setup_lock = match SetupLock::acquire_with(&rootfs_dir, platform) {
        Ok(lock) => lock,
        Err(e) => {
            print_error(&e);
            return 1;
        }
    };
    if let Err(code) = check_aborted_signal_with(platform) {
        return code;
    }

    let mut guard = SetupGuard::new_with(rootfs_dir.clone(), platform);

    // Pre-flight inspection of existing target and .old BEFORE starting destructive or long-running work.
    let rootfs_complete = match fs::symlink_metadata(&rootfs_dir) {
        Ok(_) => {
            if let Err(e) = verify_managed_directory_with(&rootfs_dir, platform) {
                print_error(&e);
                return 1;
            }
            let has_complete =
                has_owned_regular_marker_with(&rootfs_dir, COMPLETE_MARKER, platform);
            let has_in_progress = match fs::symlink_metadata(rootfs_dir.join(IN_PROGRESS_MARKER)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Ok(_) => true,
                Err(e) => {
                    print_error(&format!(
                        "Hedef RootFS işaret dosyası denetlenemedi ({}): {e}",
                        rootfs_dir.display()
                    ));
                    return 1;
                }
            };
            let complete = has_complete && !has_in_progress;
            if !complete {
                if let Err(e) = ensure_no_mountpoints_under(&rootfs_dir, &platform.mountinfo_path())
                {
                    print_error(&e);
                    return 1;
                }
                match dir_is_safe_to_remove_as_incomplete_with(&rootfs_dir, platform) {
                    Ok(true) => {}
                    Ok(false) => {
                        print_error(&format!(
                            "Hedef dizin ({}) boş değil ve SafeBox kurulumuna ait bir işaret dosyası içermiyor. Veri kaybını önlemek için silme işlemi iptal edildi.",
                            rootfs_dir.display()
                        ));
                        return 1;
                    }
                    Err(e) => {
                        print_error(&e);
                        return 1;
                    }
                }
            }
            complete
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => {
            print_error(&format!(
                "Hedef dizin denetlenemedi ({}): {e}",
                rootfs_dir.display()
            ));
            return 1;
        }
    };

    match fs::symlink_metadata(&guard.rootfs_old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            if let Err(e) = validate_old_rootfs_backup(&guard.rootfs_old, platform) {
                print_error(&e);
                return 1;
            }
        }
        Err(e) => {
            print_error(&format!(
                "Eski RootFS yedeği denetlenemedi ({}): {e}",
                guard.rootfs_old.display()
            ));
            return 1;
        }
    }

    if rootfs_complete {
        print_warn(&format!(
            "RootFS zaten mevcut ve tam: {}",
            rootfs_dir.display()
        ));
        if !cfg.auto_yes {
            if platform.stdin_is_tty() {
                print!("Yeniden oluşturmak istiyor musunuz? [e/H]: ");
                let _ = io::stdout().flush();
                let mut input = String::new();
                let stdin = io::stdin();
                let _ = stdin.lock().read_line(&mut input);
                if let Err(code) = check_aborted_signal_with(platform) {
                    return code;
                }
                let trimmed = input.trim();
                if !matches!(trimmed, "e" | "E" | "y" | "Y") {
                    print_info("Kurulum iptal edildi.");
                    return 0;
                }
            } else {
                print_error(
                    "Etkileşimli olmayan ortamda yeniden kurulum için --yes parametresi gereklidir.",
                );
                return 1;
            }
        }
    }

    // Arm rollback only after upfront checks succeed; keep working existing RootFS untouched until swap.
    guard.rollback_armed = true;

    if let Err(e) = guard.safe_remove_tmp() {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }

    if !rootfs_complete {
        match fs::symlink_metadata(&rootfs_dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => {
                print_info("Mevcut eksik hedef dizin temizleniyor...");
                if let Err(e) = remove_incomplete_target_dir_with(&rootfs_dir, platform) {
                    print_error(&e);
                    guard.cleanup();
                    return abort_exit_code(platform);
                }
            }
            Err(e) => {
                print_error(&format!(
                    "Hedef dizin denetlenemedi ({}): {e}",
                    rootfs_dir.display()
                ));
                guard.cleanup();
                return 1;
            }
        }
    }

    // Bağımlılıkları kontrol et
    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }
    print_info("Bağımlılıklar kontrol ediliyor...");
    let mut missing_deps: Vec<&str> = Vec::new();
    if !platform.find_in_path("debootstrap") {
        missing_deps.push("debootstrap");
    }
    if !platform.find_in_path("bwrap") {
        missing_deps.push("bubblewrap");
    }
    if !platform.find_in_path("Xephyr") {
        missing_deps.push("xserver-xephyr");
    }

    if !missing_deps.is_empty() {
        print_info(&format!(
            "Eksik paketler kuruluyor: {}",
            missing_deps.join(" ")
        ));
        if let Err(e) = platform.run_command("apt-get", &["update", "-qq"], &[]) {
            print_error(&e);
            guard.cleanup();
            return abort_exit_code(platform);
        }
        let mut install_args = vec!["install", "-y", "-qq", "--no-install-recommends"];
        install_args.extend(missing_deps.iter().copied());
        if let Err(e) = platform.run_command(
            "apt-get",
            &install_args,
            &[("DEBIAN_FRONTEND", "noninteractive")],
        ) {
            print_error(&e);
            guard.cleanup();
            return abort_exit_code(platform);
        }
    }
    print_ok("Bağımlılıklar hazır.");

    // Aşama 1: Temel sistem (debootstrap)
    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }
    print_info(
        "RootFS oluşturuluyor — Aşama 1: Temel sistem (bu işlem birkaç dakika sürebilir)...",
    );
    if let Err(e) = create_private_tmp_dir_with(&guard.rootfs_tmp, platform) {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }
    if let Err(e) = write_owned_marker_with(&guard.rootfs_tmp, IN_PROGRESS_MARKER, 0o600, platform)
    {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }

    let tmp_str = guard.rootfs_tmp.to_string_lossy().into_owned();
    if let Err(e) = platform.run_command(
        "debootstrap",
        &[
            "--variant=minbase",
            "--components=main",
            &cfg.distro,
            &tmp_str,
            "http://archive.ubuntu.com/ubuntu",
        ],
        &[],
    ) {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }
    print_ok("Temel sistem oluşturuldu.");

    // Aşama 2: Chroot içinde masaüstü ortamı kurulumu
    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }
    print_info("RootFS oluşturuluyor — Aşama 2: Masaüstü ortamı kuruluyor...");

    if let Err(e) = write_tmp_regular_file(
        &guard.rootfs_tmp,
        Path::new("usr/sbin/policy-rc.d"),
        b"#!/bin/sh\nexit 101\n",
        0o755,
        true,
        platform,
    ) {
        print_error(&format!("policy-rc.d yazılamadı: {e}"));
        guard.cleanup();
        return abort_exit_code(platform);
    }

    if let Ok(resolv_bytes) = platform.read_host_resolv_conf() {
        if let Err(e) = write_tmp_regular_file(
            &guard.rootfs_tmp,
            Path::new("etc/resolv.conf"),
            &resolv_bytes,
            0o644,
            true,
            platform,
        ) {
            print_error(&format!("resolv.conf kopyalanamadı: {e}"));
            guard.cleanup();
            return abort_exit_code(platform);
        }
    }

    for sub in ["proc", "dev", "sys"] {
        if let Err(code) = check_aborted_signal_with(platform) {
            guard.cleanup();
            return code;
        }
        let host_dir = PathBuf::from(format!("/{sub}"));
        let target_dir = guard.rootfs_tmp.join(sub);
        if let Err(e) = platform.bind_mount(&host_dir, &target_dir) {
            print_error(&format!(
                "{sub} bind-mount başarısız ({}): {e}",
                target_dir.display()
            ));
            guard.cleanup();
            return abort_exit_code(platform);
        }
    }

    let sources_list = format!(
        "deb http://archive.ubuntu.com/ubuntu {d} main restricted universe multiverse\n\
         deb http://archive.ubuntu.com/ubuntu {d}-updates main restricted universe multiverse\n\
         deb http://security.ubuntu.com/ubuntu {d}-security main restricted universe multiverse\n",
        d = cfg.distro
    );
    if let Err(e) = write_tmp_regular_file(
        &guard.rootfs_tmp,
        Path::new("etc/apt/sources.list"),
        sources_list.as_bytes(),
        0o644,
        true,
        platform,
    ) {
        print_error(&format!("sources.list yazılamadı: {e}"));
        guard.cleanup();
        return abort_exit_code(platform);
    }

    if let Err(e) = write_tmp_regular_file(
        &guard.rootfs_tmp,
        Path::new("etc/dpkg/dpkg.cfg.d/01-safebox-nodoc"),
        DPKG_NODOC_CONFIG.as_bytes(),
        0o644,
        true,
        platform,
    ) {
        print_error(&format!("dpkg nodoc yapılandırması yazılamadı: {e}"));
        guard.cleanup();
        return abort_exit_code(platform);
    }

    let install_script = build_stage2_install_script();

    if let Err(e) = platform.run_command(
        "chroot",
        &[&tmp_str, "/bin/bash", "-c", &install_script],
        &[],
    ) {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }

    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }

    print_info("Cinnamon bileşenleri doğrulanıyor...");
    let required_bins = [
        "cinnamon",
        "cinnamon-session",
        "nemo",
        "gnome-terminal",
        "gnome-system-monitor",
        "gedit",
        "epiphany",
        "dbus-daemon",
        "dbus-run-session",
    ];
    let mut missing_bins = Vec::new();
    for bin in required_bins {
        let usr_bin = guard.rootfs_tmp.join("usr/bin").join(bin);
        let root_bin = guard.rootfs_tmp.join("bin").join(bin);
        if !usr_bin.is_file() && !root_bin.is_file() {
            missing_bins.push(bin);
        }
    }
    if !missing_bins.is_empty() {
        print_error(&format!(
            "Eksik bileşenler tespit edildi: {}",
            missing_bins.join(" ")
        ));
        print_error("Kurulum başarısız oldu!");
        guard.cleanup();
        return 1;
    }

    for ver_bin in ["cinnamon-session", "cinnamon", "nemo"] {
        if !platform.chroot_version_check(&tmp_str, ver_bin) {
            print_warn(&format!(
                "{ver_bin} sürüm sorgusu başarısız (Display eksikliği olabilir)"
            ));
        }
    }
    print_ok("Tüm Cinnamon bileşenleri başarıyla kuruldu ve çalıştırılabilir durumda.");

    print_info("Türkçe dil desteği ayarlanıyor...");
    if let Err(e) = platform.run_command(
        "chroot",
        &[
            &tmp_str,
            "/bin/bash",
            "-c",
            "sed -i 's/# tr_TR.UTF-8 UTF-8/tr_TR.UTF-8 UTF-8/' /etc/locale.gen 2>/dev/null || true; locale-gen tr_TR.UTF-8 2>/dev/null || true",
        ],
        &[],
    ) {
        print_warn(&e);
        if let Err(code) = check_aborted_signal_with(platform) {
            guard.cleanup();
            return code;
        }
    }
    print_ok("Dil desteği ayarlandı.");

    let pre_cleanup_size = platform.dir_human_size(&guard.rootfs_tmp);
    print_info(&format!(
        "Temizlik öncesi RootFS boyutu: {pre_cleanup_size}"
    ));
    print_info("Gereksiz dosyalar temizleniyor...");
    if let Err(e) = platform.run_command(
        "chroot",
        &[&tmp_str, "/bin/bash", "-c", STAGE2_CLEANUP_SCRIPT],
        &[],
    ) {
        print_error(&e);
        guard.cleanup();
        return abort_exit_code(platform);
    }
    let post_cleanup_size = platform.dir_human_size(&guard.rootfs_tmp);
    print_ok(&format!(
        "Temizlik tamamlandı (sonrası: {post_cleanup_size})."
    ));

    let policy_rc = guard.rootfs_tmp.join("usr/sbin/policy-rc.d");
    if let Err(e) = inspect_path_components_no_symlinks(&guard.rootfs_tmp.join("usr/sbin")) {
        print_error(&format!("policy-rc.d dizini güvenli değil: {e}"));
        guard.cleanup();
        return 1;
    }
    if let Err(e) = fs::remove_file(&policy_rc) {
        if e.kind() != io::ErrorKind::NotFound {
            print_error(&format!("policy-rc.d kaldırılamadı: {e}"));
            guard.cleanup();
            return 1;
        }
    }
    if let Err(e) = ensure_etc_hosts_mountpoint(&guard.rootfs_tmp, platform) {
        print_error(&format!("etc/hosts hazırlanamadı: {e}"));
        guard.cleanup();
        return 1;
    }
    if let Err(e) = guard.unmount_rootfs_tmp() {
        print_error(&e);
        guard.cleanup();
        return 1;
    }
    print_ok("Masaüstü ortamı kuruldu.");

    if let Err(e) = verify_managed_directory_with(&guard.rootfs_tmp, platform) {
        print_error(&e);
        guard.cleanup();
        return 1;
    }
    if let Err(e) = write_owned_marker_with(&guard.rootfs_tmp, COMPLETE_MARKER, 0o644, platform) {
        print_error(&format!("Tamamlama bayrağı yazılamadı: {e}"));
        guard.cleanup();
        return 1;
    }
    let in_progress_path = guard.rootfs_tmp.join(IN_PROGRESS_MARKER);
    if let Err(e) = fs::remove_file(&in_progress_path) {
        if e.kind() != io::ErrorKind::NotFound {
            print_error(&format!("Geçici bayrak kaldırılamadı: {e}"));
            guard.cleanup();
            return 1;
        }
    }

    // Re-check signals & security invariants before performing the atomic swap over target.
    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }
    if let Err(e) = validate_safe_rootfs_target(&rootfs_dir) {
        print_error(&e);
        guard.cleanup();
        return 1;
    }
    if let Err(e) = verify_managed_directory_with(&guard.rootfs_tmp, platform) {
        print_error(&e);
        guard.cleanup();
        return 1;
    }

    match fs::symlink_metadata(&rootfs_dir) {
        Ok(_) => {
            if let Err(e) = verify_managed_directory_with(&rootfs_dir, platform) {
                print_error(&e);
                guard.cleanup();
                return 1;
            }
            let in_progress_check = match fs::symlink_metadata(rootfs_dir.join(IN_PROGRESS_MARKER))
            {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                Ok(_) => Ok(true),
                Err(e) => Err(format!(
                    "Hedef RootFS işaret dosyası denetlenemedi ({}): {e}",
                    rootfs_dir.display()
                )),
            };
            let has_in_progress = match in_progress_check {
                Ok(v) => v,
                Err(e) => {
                    print_error(&e);
                    guard.cleanup();
                    return 1;
                }
            };
            if !has_in_progress
                && has_owned_regular_marker_with(&rootfs_dir, COMPLETE_MARKER, platform)
            {
                print_info("Mevcut rootfs yedekleniyor (.old)...");
                match fs::symlink_metadata(&guard.rootfs_old) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Ok(_) => {
                        if let Err(e) = safe_remove_verified_old_backup(&guard.rootfs_old, platform)
                        {
                            print_error(&e);
                            guard.cleanup();
                            return 1;
                        }
                    }
                    Err(e) => {
                        print_error(&format!(
                            "Eski RootFS yedeği denetlenemedi ({}): {e}",
                            guard.rootfs_old.display()
                        ));
                        guard.cleanup();
                        return 1;
                    }
                }
                if let Err(e) = ensure_no_mountpoints_under(&rootfs_dir, &platform.mountinfo_path())
                {
                    print_error(&e);
                    guard.cleanup();
                    return 1;
                }
                if let Err(e) = inspect_path_components_no_symlinks(&guard.rootfs_old) {
                    print_error(&e);
                    guard.cleanup();
                    return 1;
                }
                if let Err(e) = fs::rename(&rootfs_dir, &guard.rootfs_old) {
                    print_error(&format!("Mevcut rootfs yedeklenemedi: {e}"));
                    guard.cleanup();
                    return 1;
                }
            } else if let Err(e) = remove_incomplete_target_dir_with(&rootfs_dir, platform) {
                print_error(&e);
                guard.cleanup();
                return 1;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            print_error(&format!(
                "Hedef dizin denetlenemedi ({}): {e}",
                rootfs_dir.display()
            ));
            guard.cleanup();
            return 1;
        }
    }

    if let Err(code) = check_aborted_signal_with(platform) {
        guard.cleanup();
        return code;
    }

    if let Err(e) = fs::rename(&guard.rootfs_tmp, &rootfs_dir) {
        print_error(&format!("RootFS atomik taşınamadı: {e}"));
        guard.cleanup();
        return 1;
    }

    guard.setup_complete = true;
    match fs::symlink_metadata(&guard.rootfs_old) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Ok(_) => {
            if let Err(e) = safe_remove_verified_old_backup(&guard.rootfs_old, platform) {
                print_warn(&format!(
                    "Yeni RootFS hazır, ancak eski yedek silinemedi ve korunuyor: {e}"
                ));
            }
        }
        Err(e) => {
            print_warn(&format!(
                "Yeni RootFS hazır, ancak eski yedek denetlenemedi ({}): {e}",
                guard.rootfs_old.display()
            ));
        }
    }

    let rootfs_size = platform.dir_human_size(&rootfs_dir);
    let distro_label = format_distro_label(&cfg.distro);
    print_ok("RootFS hazır!");
    println!();
    println!("════════════════════════════════════════════════");
    println!("  \x1b[0;32m✅ SafeBox RootFS kurulumu tamamlandı!\x1b[0m");
    println!();
    println!("  Konum : {}", rootfs_dir.display());
    println!("  Boyut : {rootfs_size}");
    println!("  Distro: {distro_label}");
    println!("  DE    : Cinnamon");
    println!();
    println!("  Artık SafeBox'ı başlatabilirsiniz:");
    println!("    safebox");
    println!("════════════════════════════════════════════════");

    0
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = match parse_args(&args) {
        Ok(CliAction::Help) => {
            print_help();
            0
        }
        Ok(CliAction::Version) => {
            println!("safebox-setup {VERSION}");
            0
        }
        Ok(CliAction::Run(cfg)) => run_setup(cfg),
        Err(msg) => {
            print_error(&msg);
            2
        }
    };
    process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn parses_valid_and_rejects_unknown_flags() {
        assert_eq!(parse_args(["--help"]), Ok(CliAction::Help));
        assert_eq!(parse_args(["--version"]), Ok(CliAction::Version));

        let Ok(CliAction::Run(cfg)) =
            parse_args(["-y", "--rootfs", "/tmp/sb-rf", "--distro=noble"])
        else {
            panic!("expected Run");
        };
        assert!(cfg.auto_yes);
        assert_eq!(cfg.rootfs_dir, PathBuf::from("/tmp/sb-rf"));
        assert_eq!(cfg.distro, "noble");

        assert!(parse_args(["--unknown-flag"]).is_err());
        assert!(parse_args(["extra-positional"]).is_err());
        assert!(parse_args(["--rootfs", ""]).is_err());
        assert!(parse_args(["--distro=trixie"]).is_err());
        assert!(parse_args(["--distro=noble\ndeb evil"]).is_err());
    }

    #[test]
    fn setup_lock_rejects_concurrent_acquisition() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_lock_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();
        let rootfs = tmp.join("rootfs");

        let first = SetupLock::acquire(&rootfs).expect("first lock should be acquired");
        let second = SetupLock::acquire(&rootfs);
        assert!(second.is_err(), "second setup lock must be rejected");

        drop(first);
        SetupLock::acquire(&rootfs).expect("lock should be released");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn setup_lock_rejects_symlink_lock_file() {
        let tmp =
            std::env::temp_dir().join(format!("safebox_setup_symlink_lock_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let rootfs = tmp.join("rootfs");
        let target = tmp.join("target");
        fs::write(&target, b"preserve").unwrap();
        symlink(&target, tmp.join(".safebox-setup.lock")).unwrap();

        assert!(SetupLock::acquire(&rootfs).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn setup_parent_rejects_nonsticky_writable_directory() {
        let tmp =
            std::env::temp_dir().join(format!("safebox_setup_unsafe_parent_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o777)).unwrap();

        assert!(ensure_secure_rootfs_parent(&tmp).is_err());
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rootfs_path_rejects_symlink_components() {
        let tmp =
            std::env::temp_dir().join(format!("safebox_setup_symlink_path_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let outside = tmp.join("outside");
        let alias = tmp.join("alias");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, &alias).unwrap();

        assert!(validate_safe_rootfs_target(&alias.join("rootfs")).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn temporary_rootfs_is_created_private_and_symlink_cleanup_is_refused() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_tmp_safe_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let rootfs = tmp.join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let outside = tmp.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"keep").unwrap();

        create_private_tmp_dir(&rootfs_tmp).unwrap();
        assert_eq!(
            fs::symlink_metadata(&rootfs_tmp).unwrap().mode() & 0o777,
            0o755
        );
        fs::remove_dir(&rootfs_tmp).unwrap();
        symlink(&outside, &rootfs_tmp).unwrap();
        let guard = SetupGuard::new(rootfs);
        assert!(guard.safe_remove_tmp().is_err());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rollback_does_not_follow_symlinked_old_backup() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_old_symlink_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let rootfs = tmp.join("rootfs");
        let rootfs_old = companion_path(&rootfs, ".old");
        let outside = tmp.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join(COMPLETE_MARKER), b"keep").unwrap();
        symlink(&outside, &rootfs_old).unwrap();

        {
            let mut guard = SetupGuard::new(rootfs);
            guard.rollback_armed = true;
        }

        assert_eq!(fs::read(outside.join(COMPLETE_MARKER)).unwrap(), b"keep");
        assert!(fs::symlink_metadata(&rootfs_old)
            .unwrap()
            .file_type()
            .is_symlink());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn mountinfo_parser_orders_deepest_first() {
        let tmp = std::env::temp_dir().join(format!("safebox_mountinfo_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let mi = tmp.join("mountinfo");
        let root_tmp = Path::new("/var/lib/safebox/rootfs.tmp");
        fs::write(
            &mi,
            "100 1 0:5 / /var/lib/safebox/rootfs.tmp/proc rw - proc proc rw\n\
             101 1 0:6 / /var/lib/safebox/rootfs.tmp/dev rw - devtmpfs udev rw\n\
             102 101 0:7 / /var/lib/safebox/rootfs.tmp/dev/pts rw - devpts devpts rw\n\
             104 102 0:9 / /var/lib/safebox/rootfs.tmp/dev/pts rw - devpts stacked rw\n\
             103 1 0:8 / /home/user rw - ext4 /dev/sda1 rw\n",
        )
        .unwrap();

        let found = find_mountpoints_under(root_tmp, &mi);
        assert_eq!(
            found,
            vec![
                PathBuf::from("/var/lib/safebox/rootfs.tmp/dev/pts"),
                PathBuf::from("/var/lib/safebox/rootfs.tmp/dev/pts"),
                PathBuf::from("/var/lib/safebox/rootfs.tmp/proc"),
                PathBuf::from("/var/lib/safebox/rootfs.tmp/dev"),
            ]
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn guard_drop_rolls_back_old_rootfs_and_cleans_tmp() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_rollback_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();

        let rootfs = tmp.join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let rootfs_old = companion_path(&rootfs, ".old");

        // Simulate a failed upgrade after .old backup was taken and .tmp was partially populated
        fs::create_dir_all(&rootfs_old).unwrap();
        fs::set_permissions(&rootfs_old, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(rootfs_old.join(".safebox-rootfs-complete"), b"old-backup").unwrap();
        fs::set_permissions(
            rootfs_old.join(".safebox-rootfs-complete"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        fs::create_dir_all(&rootfs_tmp).unwrap();
        fs::set_permissions(&rootfs_tmp, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(rootfs_tmp.join("partial"), b"incomplete").unwrap();
        fs::write(rootfs_tmp.join(IN_PROGRESS_MARKER), b"").unwrap();
        fs::set_permissions(
            rootfs_tmp.join(IN_PROGRESS_MARKER),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        {
            let mut guard = SetupGuard::new(rootfs.clone());
            guard.rollback_armed = true;
            // Drop without setting setup_complete = true
        }

        assert!(!rootfs_tmp.exists(), ".tmp should be cleaned on failure");
        assert!(!rootfs_old.exists(), ".old should be restored on failure");
        assert!(
            rootfs.join(".safebox-rootfs-complete").is_file(),
            "old rootfs should be restored to target"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn guard_keeps_completed_rootfs_on_success() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_ok_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(&rootfs).unwrap();
        fs::write(rootfs.join(".safebox-rootfs-complete"), b"new").unwrap();

        {
            let mut guard = SetupGuard::new(rootfs.clone());
            guard.rollback_armed = true;
            guard.setup_complete = true;
        }

        assert!(rootfs.join(".safebox-rootfs-complete").is_file());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn nonroot_invocation_returns_error() {
        if is_root() {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("safebox_setup_nonroot_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let rc = run_setup(SetupConfig {
            auto_yes: true,
            rootfs_dir: tmp.join("rootfs"),
            distro: "noble".into(),
        });
        assert_eq!(rc, 1);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_critical_system_paths_as_rootfs() {
        for forbidden in [
            "/",
            "/etc",
            "/etc/safebox",
            "/home",
            "/root",
            "/usr",
            "/usr/local/share",
            "/var",
            "/var/lib",
            "/var/lib/",
            "/tmp",
            "/var/lib/..",
            "/var/../etc",
            "/var/lib/../../etc",
        ] {
            assert!(
                validate_safe_rootfs_target(Path::new(forbidden)).is_err(),
                "expected forbidden system path rejection for {forbidden}"
            );
            assert!(
                parse_args(["--rootfs", forbidden]).is_err(),
                "expected CLI rejection for --rootfs {forbidden}"
            );
        }

        assert!(validate_safe_rootfs_target(Path::new("/var/lib/safebox/rootfs")).is_ok());
        assert!(validate_safe_rootfs_target(Path::new("/tmp/safebox-test-rootfs")).is_ok());
    }

    #[test]
    fn refuses_removing_nonempty_unmarked_target_dir() {
        let tmp = std::env::temp_dir().join(format!("safebox_setup_unmarked_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();

        let target = tmp.join("user_data");
        fs::create_dir_all(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        let keep_file = target.join("important.txt");
        fs::write(&keep_file, b"do not delete").unwrap();

        let err = remove_incomplete_target_dir(&target).unwrap_err();
        assert!(err.contains("işaret dosyası içermiyor"));
        assert!(
            keep_file.is_file(),
            "non-empty unmarked file must remain untouched"
        );

        // Empty directory is safe to remove
        let empty_dir = tmp.join("empty_dir");
        fs::create_dir_all(&empty_dir).unwrap();
        fs::set_permissions(&empty_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(remove_incomplete_target_dir(&empty_dir).is_ok());
        assert!(!empty_dir.exists());

        // Directory with SafeBox in-progress marker is safe to remove
        let marked_dir = tmp.join("marked_dir");
        fs::create_dir_all(&marked_dir).unwrap();
        fs::set_permissions(&marked_dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(marked_dir.join(IN_PROGRESS_MARKER), b"").unwrap();
        fs::set_permissions(
            marked_dir.join(IN_PROGRESS_MARKER),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        fs::write(marked_dir.join("partial"), b"1").unwrap();
        assert!(remove_incomplete_target_dir(&marked_dir).is_ok());
        assert!(!marked_dir.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn formats_distro_labels_dynamically() {
        assert_eq!(format_distro_label("noble"), "Ubuntu 24.04 LTS (noble)");
        assert_eq!(format_distro_label("jammy"), "Ubuntu 22.04 LTS (jammy)");
        assert_eq!(
            format_distro_label("custom-codename"),
            "Ubuntu (custom-codename)"
        );
    }

    use std::cell::RefCell;
    use std::sync::atomic::AtomicU64;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    extern "C" {
        fn mkfifo(pathname: *const u8, mode: u32) -> i32;
    }

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("safebox_setup_sec_{label}_{}_{seq}", process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            if self.path.exists() {
                let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o755));
                if let Ok(entries) = fs::read_dir(&self.path) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if let Ok(m) = fs::symlink_metadata(&p) {
                            if m.is_dir() && !m.file_type().is_symlink() {
                                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                            }
                        }
                    }
                }
                let _ = fs::remove_dir_all(&self.path);
            }
        }
    }

    fn create_dir_0755(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn write_file_0644(path: &Path, data: &[u8]) {
        if let Some(parent) = path.parent() {
            create_dir_0755(parent);
        }
        fs::write(path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }

    struct MockPlatform {
        euid: u32,
        is_root: bool,
        mountinfo: PathBuf,
        signal_flag: AtomicI32,
        signal_on_debootstrap: Option<i32>,
        signal_on_chroot: Option<i32>,
        fail_debootstrap: bool,
        fail_chroot: bool,
        create_cinnamon_bins: bool,
        fail_unmount_path: Option<PathBuf>,
        leave_mount_in_mountinfo: bool,
        unmount_calls: RefCell<Vec<PathBuf>>,
        bind_mount_calls: RefCell<Vec<(PathBuf, PathBuf)>>,
        missing_bins: RefCell<Vec<String>>,
        commands: RefCell<Vec<(String, Vec<String>)>>,
        next_mount_id: RefCell<u64>,
    }

    impl MockPlatform {
        fn new(mountinfo: PathBuf) -> Self {
            write_file_0644(&mountinfo, b"1 0 8:1 / / rw - ext4 /dev/sda1 rw\n");
            Self {
                euid: unsafe { geteuid() },
                is_root: true,
                mountinfo,
                signal_flag: AtomicI32::new(0),
                signal_on_debootstrap: None,
                signal_on_chroot: None,
                fail_debootstrap: false,
                fail_chroot: false,
                create_cinnamon_bins: true,
                fail_unmount_path: None,
                leave_mount_in_mountinfo: false,
                unmount_calls: RefCell::new(Vec::new()),
                bind_mount_calls: RefCell::new(Vec::new()),
                missing_bins: RefCell::new(Vec::new()),
                commands: RefCell::new(Vec::new()),
                next_mount_id: RefCell::new(200),
            }
        }

        fn append_mount_line(&self, parent_id: u64, mount_point: &Path, fstype: &str) -> u64 {
            let mut id_guard = self.next_mount_id.borrow_mut();
            let id = *id_guard;
            *id_guard += 1;
            let mut cur = fs::read_to_string(&self.mountinfo).unwrap_or_default();
            cur.push_str(&format!(
                "{id} {parent_id} 0:{id} / {} rw - {fstype} {fstype} rw\n",
                mount_point.display()
            ));
            fs::write(&self.mountinfo, cur).unwrap();
            id
        }

        fn remove_one_mount_line(&self, target: &Path) {
            let Ok(content) = fs::read_to_string(&self.mountinfo) else {
                return;
            };
            let mut removed = false;
            let mut kept_rev: Vec<&str> = Vec::new();
            for line in content.lines().rev() {
                if !removed {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 5 && Path::new(&decode_mountinfo_path(parts[4])) == target {
                        removed = true;
                        continue;
                    }
                }
                kept_rev.push(line);
            }
            kept_rev.reverse();
            let mut out = kept_rev.join("\n");
            if !out.is_empty() {
                out.push('\n');
            }
            fs::write(&self.mountinfo, out).unwrap();
        }
    }

    impl SetupPlatform for MockPlatform {
        fn current_euid(&self) -> u32 {
            self.euid
        }

        fn is_root_user(&self) -> bool {
            self.is_root
        }

        fn stdin_is_tty(&self) -> bool {
            false
        }

        fn find_in_path(&self, bin: &str) -> bool {
            !self.missing_bins.borrow().iter().any(|item| item == bin)
        }

        fn aborted_signal(&self) -> Option<i32> {
            let sig = self.signal_flag.load(Ordering::SeqCst);
            if sig == 0 {
                None
            } else {
                Some(sig)
            }
        }

        fn install_signals(&self) {}

        fn bind_mount(&self, source: &Path, target: &Path) -> io::Result<()> {
            inspect_path_components_no_symlinks(target)
                .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
            create_dir_0755(target);
            self.bind_mount_calls
                .borrow_mut()
                .push((source.to_path_buf(), target.to_path_buf()));
            self.append_mount_line(1, target, "bind");
            Ok(())
        }

        fn mountinfo_path(&self) -> PathBuf {
            self.mountinfo.clone()
        }

        fn unmount_target(&self, target: &Path) -> Result<(), String> {
            self.unmount_calls.borrow_mut().push(target.to_path_buf());
            if self.fail_unmount_path.as_deref() == Some(target) {
                return Err(format!("mock umount EBUSY on {}", target.display()));
            }
            if !self.leave_mount_in_mountinfo {
                self.remove_one_mount_line(target);
            }
            Ok(())
        }

        fn run_command(
            &self,
            prog: &str,
            args: &[&str],
            _extra_env: &[(&str, &str)],
        ) -> Result<(), String> {
            if let Err(code) = check_aborted_signal_with(self) {
                return Err(format!("İşlem sinyal ile durduruldu (kod {code})"));
            }
            self.commands.borrow_mut().push((
                prog.to_string(),
                args.iter().map(|s| (*s).to_string()).collect(),
            ));
            if prog == "debootstrap" {
                let tmp_dir = Path::new(args[3]);
                create_dir_0755(&tmp_dir.join("usr/sbin"));
                create_dir_0755(&tmp_dir.join("usr/bin"));
                create_dir_0755(&tmp_dir.join("etc/apt"));
                create_dir_0755(&tmp_dir.join("proc"));
                create_dir_0755(&tmp_dir.join("dev"));
                create_dir_0755(&tmp_dir.join("sys"));
                if let Some(sig) = self.signal_on_debootstrap {
                    self.signal_flag.store(sig, Ordering::SeqCst);
                    return Err(format!(
                        "İşlem sinyal ile durduruldu (kod {})",
                        signal_exit_code(sig)
                    ));
                }
                if self.fail_debootstrap {
                    return Err("mock debootstrap failed".into());
                }
            } else if prog == "chroot" {
                let tmp_dir = Path::new(args[0]);
                if let Some(sig) = self.signal_on_chroot {
                    self.signal_flag.store(sig, Ordering::SeqCst);
                    return Err(format!(
                        "İşlem sinyal ile durduruldu (kod {})",
                        signal_exit_code(sig)
                    ));
                }
                if self.fail_chroot {
                    return Err("mock chroot failed".into());
                }
                if self.create_cinnamon_bins {
                    for bin in [
                        "cinnamon",
                        "cinnamon-session",
                        "nemo",
                        "gnome-terminal",
                        "gnome-system-monitor",
                        "gedit",
                        "epiphany",
                        "dbus-daemon",
                        "dbus-run-session",
                    ] {
                        write_file_0644(&tmp_dir.join("usr/bin").join(bin), b"#!/bin/sh\n");
                    }
                }
            }
            Ok(())
        }

        fn chroot_version_check(&self, _rootfs: &str, _bin: &str) -> bool {
            true
        }

        fn read_host_resolv_conf(&self) -> io::Result<Vec<u8>> {
            Ok(b"nameserver 127.0.0.53\n".to_vec())
        }

        fn dir_human_size(&self, _path: &Path) -> String {
            "123M".to_string()
        }
    }

    #[test]
    fn mid_setup_failure_preserves_existing_rootfs_and_cleans_tmp() {
        let tmp = TestTempDir::new("mid_fail_keep_rootfs");
        let rootfs = tmp.path().join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        write_file_0644(&rootfs.join(COMPLETE_MARKER), b"working-v1");
        write_file_0644(&rootfs.join("etc/keep.conf"), b"preserve-me");

        // Failure in stage 1 (debootstrap)
        let mut mock = MockPlatform::new(tmp.path().join("mountinfo"));
        mock.fail_debootstrap = true;
        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 1);
        assert_eq!(
            fs::read(rootfs.join(COMPLETE_MARKER)).unwrap(),
            b"working-v1"
        );
        assert_eq!(
            fs::read(rootfs.join("etc/keep.conf")).unwrap(),
            b"preserve-me"
        );
        assert!(
            !rootfs_tmp.exists(),
            ".tmp must be removed after debootstrap failure"
        );

        // Failure in stage 2 (chroot install) after bind mounts were attached
        let mut mock2 = MockPlatform::new(tmp.path().join("mountinfo2"));
        mock2.fail_chroot = true;
        let rc2 = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock2,
        );
        assert_eq!(rc2, 1);
        assert_eq!(
            fs::read(rootfs.join("etc/keep.conf")).unwrap(),
            b"preserve-me"
        );
        assert!(
            !rootfs_tmp.exists(),
            ".tmp must be unmounted and removed after chroot failure"
        );
        assert_eq!(mock2.unmount_calls.borrow().len(), 3);

        // Failure when required Cinnamon binaries are missing
        let mut mock3 = MockPlatform::new(tmp.path().join("mountinfo3"));
        mock3.create_cinnamon_bins = false;
        let rc3 = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock3,
        );
        assert_eq!(rc3, 1);
        assert_eq!(
            fs::read(rootfs.join("etc/keep.conf")).unwrap(),
            b"preserve-me"
        );
        assert!(!rootfs_tmp.exists());
    }

    #[test]
    fn full_mock_upgrade_succeeds_and_replaces_existing_rootfs_atomically() {
        let tmp = TestTempDir::new("full_upgrade_ok");
        let rootfs = tmp.path().join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let rootfs_old = companion_path(&rootfs, ".old");
        write_file_0644(&rootfs.join(COMPLETE_MARKER), b"v1");
        write_file_0644(&rootfs.join("old_only"), b"old");

        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 0);
        assert!(has_owned_regular_marker_with(
            &rootfs,
            COMPLETE_MARKER,
            &mock
        ));
        assert!(rootfs.join("usr/bin/cinnamon").is_file());
        assert!(!rootfs.join("old_only").exists());
        assert!(!rootfs.join(IN_PROGRESS_MARKER).exists());
        assert!(!rootfs_tmp.exists());
        assert!(!rootfs_old.exists());
        assert_eq!(mock.unmount_calls.borrow().len(), 3);
    }

    #[test]
    fn signal_interruption_triggers_deterministic_cleanup_and_exit_codes() {
        for (sig, expected_code) in [(SIGHUP_NUM, 129), (SIGINT_NUM, 130), (SIGTERM_NUM, 143)] {
            let tmp = TestTempDir::new("sig_cleanup");
            let rootfs = tmp.path().join("rootfs");
            let rootfs_tmp = companion_path(&rootfs, ".tmp");
            write_file_0644(&rootfs.join(COMPLETE_MARKER), b"existing");
            write_file_0644(&rootfs.join("keep"), b"data");

            let mut mock = MockPlatform::new(tmp.path().join("mountinfo"));
            mock.signal_on_chroot = Some(sig);

            let rc = run_setup_with(
                SetupConfig {
                    auto_yes: true,
                    rootfs_dir: rootfs.clone(),
                    distro: "noble".into(),
                },
                &mock,
            );
            assert_eq!(rc, expected_code);
            assert!(!rootfs_tmp.exists(), ".tmp must be cleaned on signal {sig}");
            assert_eq!(fs::read(rootfs.join("keep")).unwrap(), b"data");
            assert_eq!(mock.unmount_calls.borrow().len(), 3);
        }

        // Also verify SIGHUP/SIGINT/SIGTERM exit code mapping and SetupGuard rollback on signal
        assert_eq!(signal_exit_code(SIGHUP_NUM), 129);
        assert_eq!(signal_exit_code(SIGINT_NUM), 130);
        assert_eq!(signal_exit_code(SIGTERM_NUM), 143);

        let tmp = TestTempDir::new("sig_restore_old");
        let rootfs = tmp.path().join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let rootfs_old = companion_path(&rootfs, ".old");
        write_file_0644(&rootfs_old.join(COMPLETE_MARKER), b"backup");
        write_file_0644(&rootfs_old.join("bin/sh"), b"shell");
        create_dir_0755(&rootfs_tmp);
        write_file_0644(&rootfs_tmp.join(IN_PROGRESS_MARKER), b"");

        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        mock.signal_flag.store(SIGTERM_NUM, Ordering::SeqCst);
        let mut guard = SetupGuard::new_with(rootfs.clone(), &mock);
        guard.rollback_armed = true;
        guard.cleanup_report().unwrap();

        assert!(!rootfs_tmp.exists());
        assert!(!rootfs_old.exists());
        assert_eq!(fs::read(rootfs.join("bin/sh")).unwrap(), b"shell");
    }

    #[test]
    fn handles_corrupted_and_incomplete_old_backups_without_deleting_data() {
        // 1. Pre-existing .old missing COMPLETE_MARKER (user data) stops run_setup_with upfront
        let tmp1 = TestTempDir::new("corrupt_old_pre");
        let rootfs1 = tmp1.path().join("rootfs");
        let old1 = companion_path(&rootfs1, ".old");
        write_file_0644(&rootfs1.join(COMPLETE_MARKER), b"working");
        write_file_0644(&old1.join("important_user_file"), b"keep-old");

        let mock1 = MockPlatform::new(tmp1.path().join("mountinfo"));
        let rc1 = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs1.clone(),
                distro: "noble".into(),
            },
            &mock1,
        );
        assert_eq!(rc1, 1);
        assert_eq!(
            fs::read(old1.join("important_user_file")).unwrap(),
            b"keep-old"
        );
        assert_eq!(fs::read(rootfs1.join(COMPLETE_MARKER)).unwrap(), b"working");

        // 2. .old with IN_PROGRESS_MARKER alongside COMPLETE_MARKER is rejected as incomplete
        let tmp2 = TestTempDir::new("corrupt_old_inprog");
        let rootfs2 = tmp2.path().join("rootfs");
        let old2 = companion_path(&rootfs2, ".old");
        write_file_0644(&old2.join(COMPLETE_MARKER), b"old");
        write_file_0644(&old2.join(IN_PROGRESS_MARKER), b"partial");
        write_file_0644(&old2.join("data"), b"keep");

        let mock2 = MockPlatform::new(tmp2.path().join("mountinfo"));
        let mut guard2 = SetupGuard::new_with(rootfs2.clone(), &mock2);
        guard2.rollback_armed = true;
        let err2 = guard2.cleanup_report().unwrap_err();
        assert!(err2.contains("yarım kalmış kurulum işareti"));
        assert!(
            !rootfs2.exists(),
            "corrupted .old must NOT be restored to target"
        );
        assert_eq!(fs::read(old2.join("data")).unwrap(), b"keep");

        // 3. .old with world-writable COMPLETE_MARKER (0666) or symlinked COMPLETE_MARKER is rejected
        let tmp3 = TestTempDir::new("corrupt_old_marker");
        let old3 = tmp3.path().join("rootfs.old");
        write_file_0644(&old3.join(COMPLETE_MARKER), b"");
        fs::set_permissions(
            old3.join(COMPLETE_MARKER),
            fs::Permissions::from_mode(0o666),
        )
        .unwrap();
        let mock3 = MockPlatform::new(tmp3.path().join("mountinfo"));
        assert!(validate_old_rootfs_backup(&old3, &mock3).is_err());

        fs::remove_file(old3.join(COMPLETE_MARKER)).unwrap();
        let outside_marker = tmp3.path().join("outside_marker");
        write_file_0644(&outside_marker, b"");
        symlink(&outside_marker, old3.join(COMPLETE_MARKER)).unwrap();
        assert!(validate_old_rootfs_backup(&old3, &mock3).is_err());

        // 4. Symlinked .old fails cleanup_report loudly without touching target or outside data
        let tmp4 = TestTempDir::new("corrupt_old_symlink");
        let rootfs4 = tmp4.path().join("rootfs");
        let old4 = companion_path(&rootfs4, ".old");
        let outside4 = tmp4.path().join("outside");
        write_file_0644(&outside4.join(COMPLETE_MARKER), b"keep");
        symlink(&outside4, &old4).unwrap();
        let mock4 = MockPlatform::new(tmp4.path().join("mountinfo"));
        let mut guard4 = SetupGuard::new_with(rootfs4.clone(), &mock4);
        guard4.rollback_armed = true;
        assert!(guard4.cleanup_report().is_err());
        assert!(!rootfs4.exists());
        assert_eq!(fs::read(outside4.join(COMPLETE_MARKER)).unwrap(), b"keep");
    }

    #[test]
    fn tmp_symlink_and_internal_symlink_attacks_are_refused() {
        let tmp = TestTempDir::new("tmp_symlinks");
        let rootfs = tmp.path().join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let outside = tmp.path().join("outside");
        write_file_0644(&outside.join("secret"), b"intact");

        // 1. .tmp itself is a symlink
        symlink(&outside, &rootfs_tmp).unwrap();
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        let guard = SetupGuard::new_with(rootfs.clone(), &mock);
        assert!(guard.safe_remove_tmp().is_err());
        assert_eq!(fs::read(outside.join("secret")).unwrap(), b"intact");
        fs::remove_file(&rootfs_tmp).unwrap();

        // 2. .tmp has wrong owner or insecure mode (0777) -> refused without deletion
        create_dir_0755(&rootfs_tmp);
        write_file_0644(&rootfs_tmp.join(IN_PROGRESS_MARKER), b"");
        write_file_0644(&rootfs_tmp.join("file"), b"keep");
        fs::set_permissions(&rootfs_tmp, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(guard.safe_remove_tmp().is_err());
        assert_eq!(fs::read(rootfs_tmp.join("file")).unwrap(), b"keep");
        fs::set_permissions(&rootfs_tmp, fs::Permissions::from_mode(0o755)).unwrap();

        // 3. Parent directory inside .tmp replaced with symlink refuses write_tmp_regular_file
        symlink(&outside, rootfs_tmp.join("usr_alias")).unwrap();
        let err = write_tmp_regular_file(
            &rootfs_tmp,
            Path::new("usr_alias/policy-rc.d"),
            b"evil",
            0o755,
            true,
            &mock,
        )
        .unwrap_err();
        assert!(err.contains("sembolik bağlantı"));
        assert!(!outside.join("policy-rc.d").exists());

        // 4. Leaf symlink inside .tmp (e.g. etc/resolv.conf) is unlinked safely without modifying target
        create_dir_0755(&rootfs_tmp.join("etc"));
        let outside_resolv = tmp.path().join("host_resolv");
        write_file_0644(&outside_resolv, b"original-host");
        symlink(&outside_resolv, rootfs_tmp.join("etc/resolv.conf")).unwrap();
        write_tmp_regular_file(
            &rootfs_tmp,
            Path::new("etc/resolv.conf"),
            b"new-guest",
            0o644,
            true,
            &mock,
        )
        .unwrap();
        assert_eq!(fs::read(&outside_resolv).unwrap(), b"original-host");
        assert_eq!(
            fs::read(rootfs_tmp.join("etc/resolv.conf")).unwrap(),
            b"new-guest"
        );
    }

    #[test]
    fn critical_paths_and_symlink_bypasses_are_rejected() {
        let tmp = TestTempDir::new("crit_paths");
        let link_etc = tmp.path().join("link_etc");
        symlink("/etc", &link_etc).unwrap();

        let dangling = tmp.path().join("dangling_etc");
        symlink("/etc/definitely_nonexistent_safebox_probe", &dangling).unwrap();

        let reg_file = tmp.path().join("regular_file");
        write_file_0644(&reg_file, b"not-a-dir");

        for bad in [
            "/bin/safebox",
            "/sbin/safebox",
            "/lib/safebox",
            "/lib32/safebox",
            "/lib64/safebox",
            "/libx32/safebox",
            "/boot/safebox",
            "/efi/safebox",
            "/dev/safebox",
            "/proc/safebox",
            "/sys/safebox",
            "/root",
            "/root/safebox",
            "/var/run/safebox",
            "/var/lock/safebox",
            "/lost+found",
            "/tmp/foo/../../etc",
            "",
            "/tmp/has\0nul",
        ] {
            assert!(
                validate_safe_rootfs_target(Path::new(bad)).is_err(),
                "expected rejection for {bad:?}"
            );
        }

        // Symlinked critical directories & .. traversal over symlinks
        assert!(validate_safe_rootfs_target(&link_etc).is_err());
        assert!(validate_safe_rootfs_target(&link_etc.join("safebox")).is_err());
        assert!(validate_safe_rootfs_target(&link_etc.join("sub/..")).is_err());
        assert!(validate_safe_rootfs_target(&tmp.path().join("missing/../link_etc/rf")).is_err());
        assert!(validate_safe_rootfs_target(&dangling.join("sub")).is_err());

        // Non-directory component in path or target itself
        assert!(validate_safe_rootfs_target(&reg_file).is_err());
        assert!(validate_safe_rootfs_target(&reg_file.join("rootfs")).is_err());

        // Permission-denied ancestor fails closed when non-root
        if !is_root() {
            let locked = tmp.path().join("locked_dir");
            create_dir_0755(&locked);
            let inner = locked.join("inner");
            create_dir_0755(&inner);
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            assert!(validate_safe_rootfs_target(&inner.join("rootfs")).is_err());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn unmount_failure_prevents_tmp_deletion_and_enforces_reverse_order() {
        let tmp = TestTempDir::new("umount_fail_closed");
        let rootfs = tmp.path().join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        create_dir_0755(&rootfs_tmp.join("proc"));
        create_dir_0755(&rootfs_tmp.join("sys"));
        create_dir_0755(&rootfs_tmp.join("dev/pts"));
        create_dir_0755(&rootfs_tmp.join("dev/shm"));
        write_file_0644(&rootfs_tmp.join(IN_PROGRESS_MARKER), b"");
        let keep_file = rootfs_tmp.join("dev/keep_host_device_safe");
        write_file_0644(&keep_file, b"must-not-be-wiped");

        let mi = tmp.path().join("mountinfo");
        let mut mock = MockPlatform::new(mi.clone());
        let p_proc = rootfs_tmp.join("proc");
        let p_sys = rootfs_tmp.join("sys");
        let p_dev = rootfs_tmp.join("dev");
        let p_pts = rootfs_tmp.join("dev/pts");
        let p_shm = rootfs_tmp.join("dev/shm");
        mock.append_mount_line(1, &p_proc, "proc");
        mock.append_mount_line(1, &p_sys, "sysfs");
        let dev_id = mock.append_mount_line(1, &p_dev, "devtmpfs");
        let pts_id = mock.append_mount_line(dev_id, &p_pts, "devpts");
        mock.append_mount_line(pts_id, &p_pts, "devpts");
        mock.append_mount_line(dev_id, &p_shm, "tmpfs");
        mock.append_mount_line(1, Path::new("/home/user"), "ext4");

        // 1. Failing unmount on /dev (after dev/pts and dev/shm succeed) must fail closed and refuse remove_dir_all
        mock.fail_unmount_path = Some(p_dev.clone());
        let guard = SetupGuard::new_with(rootfs.clone(), &mock);
        let err = guard.safe_remove_tmp().unwrap_err();
        assert!(err.contains("güvenli silme iptal edildi"));
        assert_eq!(fs::read(&keep_file).unwrap(), b"must-not-be-wiped");
        assert!(rootfs_tmp.exists());
        {
            let partial_calls = mock.unmount_calls.borrow();
            let pos_pts = partial_calls.iter().position(|p| p == &p_pts).unwrap();
            let pos_shm = partial_calls.iter().position(|p| p == &p_shm).unwrap();
            let pos_dev = partial_calls.iter().position(|p| p == &p_dev).unwrap();
            assert!(pos_pts < pos_dev && pos_shm < pos_dev);
        }

        // 1b. If .tmp unmount fails while valid .old exists, SetupGuard STILL restores .old AND reports error
        let rootfs_old = companion_path(&rootfs, ".old");
        write_file_0644(&rootfs_old.join(COMPLETE_MARKER), b"working-backup");
        {
            let mut guard_rb = SetupGuard::new_with(rootfs.clone(), &mock);
            guard_rb.rollback_armed = true;
            let rb_err = guard_rb.cleanup_report().unwrap_err();
            assert!(rb_err.contains("güvenli silme iptal edildi"));
        }
        assert!(rootfs.join(COMPLETE_MARKER).is_file());
        assert!(!rootfs_old.exists());
        assert_eq!(fs::read(&keep_file).unwrap(), b"must-not-be-wiped");

        // Reset mountinfo for subsequent checks
        let mi = tmp.path().join("mountinfo_full");
        let mock_ok = MockPlatform::new(mi.clone());
        mock_ok.append_mount_line(1, &p_proc, "proc");
        mock_ok.append_mount_line(1, &p_sys, "sysfs");
        let dev_id = mock_ok.append_mount_line(1, &p_dev, "devtmpfs");
        let pts_id = mock_ok.append_mount_line(dev_id, &p_pts, "devpts");
        mock_ok.append_mount_line(pts_id, &p_pts, "devpts");
        mock_ok.append_mount_line(dev_id, &p_shm, "tmpfs");
        mock_ok.append_mount_line(1, Path::new("/home/user"), "ext4");

        // 2. Unmount claims Ok but leaves active mount in mountinfo -> fails closed!
        let mut mock_stale = MockPlatform::new(tmp.path().join("mountinfo_stale"));
        mock_stale.append_mount_line(1, &p_dev, "devtmpfs");
        mock_stale.leave_mount_in_mountinfo = true;
        let guard_stale = SetupGuard::new_with(rootfs.clone(), &mock_stale);
        assert!(guard_stale.safe_remove_tmp().is_err());
        assert_eq!(fs::read(&keep_file).unwrap(), b"must-not-be-wiped");

        // 3. Unreadable/missing mountinfo -> fails closed and refuses remove_dir_all!
        let mock_missing = MockPlatform::new(tmp.path().join("mountinfo_missing"));
        fs::remove_file(&mock_missing.mountinfo).unwrap();
        let guard_missing = SetupGuard::new_with(rootfs.clone(), &mock_missing);
        assert!(guard_missing.safe_remove_tmp().is_err());
        assert_eq!(fs::read(&keep_file).unwrap(), b"must-not-be-wiped");

        // 4. Successful unmount verifies strict deepest/reverse dependency order and removes .tmp
        let guard_ok = SetupGuard::new_with(rootfs, &mock_ok);
        guard_ok.safe_remove_tmp().unwrap();
        assert!(!rootfs_tmp.exists());
        let calls = mock_ok.unmount_calls.borrow();
        assert_eq!(calls.len(), 6);
        assert!(!calls.contains(&PathBuf::from("/home/user")));
        let idx_pts_first = calls.iter().position(|p| p == &p_pts).unwrap();
        let idx_pts_last = calls.iter().rposition(|p| p == &p_pts).unwrap();
        let idx_shm = calls.iter().position(|p| p == &p_shm).unwrap();
        let idx_dev = calls.iter().position(|p| p == &p_dev).unwrap();
        assert!(idx_pts_first < idx_dev && idx_pts_last < idx_dev);
        assert!(idx_shm < idx_dev);
    }

    #[test]
    fn concurrent_setup_lock_and_lockfile_security_checks() {
        let tmp = TestTempDir::new("lock_security");
        let rootfs = tmp.path().join("rootfs");
        write_file_0644(&rootfs.join(COMPLETE_MARKER), b"working");

        // 1. Held lock causes concurrent run_setup_with to fail cleanly without touching rootfs
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        let held = SetupLock::acquire_with(&rootfs, &mock).unwrap();
        let lock_path = tmp.path().join(".safebox-setup.lock");
        assert_eq!(
            fs::symlink_metadata(&lock_path).unwrap().mode() & 0o777,
            0o600
        );
        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 1);
        assert_eq!(fs::read(rootfs.join(COMPLETE_MARKER)).unwrap(), b"working");
        drop(held);

        // 2. World-writable lockfile rejected
        fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(SetupLock::acquire_with(&rootfs, &mock).is_err());
        fs::remove_file(&lock_path).unwrap();

        // 3. FIFO lockfile rejected without blocking
        let c_fifo = CString::new(lock_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { mkfifo(c_fifo.as_ptr().cast::<u8>(), 0o600) }, 0);
        assert!(SetupLock::acquire_with(&rootfs, &mock).is_err());
        fs::remove_file(&lock_path).unwrap();

        // 4. Wrong-owner lockfile rejected
        write_file_0644(&lock_path, b"");
        let mut wrong_owner_mock = MockPlatform::new(tmp.path().join("mountinfo2"));
        wrong_owner_mock.euid = unsafe { geteuid() }.saturating_add(1);
        assert!(SetupLock::acquire_with(&rootfs, &wrong_owner_mock).is_err());
    }

    #[test]
    fn enforces_ownership_permissions_and_nonempty_target_protection() {
        let tmp = TestTempDir::new("ownership_perms");
        let parent = tmp.path().join("parent");
        create_dir_0755(&parent);
        let rootfs = parent.join("rootfs");
        create_dir_0755(&rootfs);
        write_file_0644(&rootfs.join(COMPLETE_MARKER), b"v1");
        write_file_0644(&rootfs.join("user_data.txt"), b"keep");

        // Root-owned parent directories are allowed regardless of the effective UID.
        let mut wrong_uid_mock = MockPlatform::new(tmp.path().join("mountinfo"));
        wrong_uid_mock.euid = unsafe { geteuid() }.saturating_add(1);
        let parent_result = ensure_secure_rootfs_parent_with(&parent, &wrong_uid_mock);
        if unsafe { geteuid() } == 0 {
            assert!(parent_result.is_ok());
        } else {
            assert!(parent_result.is_err());
        }
        assert!(verify_managed_directory_with(&rootfs, &wrong_uid_mock).is_err());
        assert!(!has_owned_regular_marker_with(
            &rootfs,
            COMPLETE_MARKER,
            &wrong_uid_mock
        ));
        assert!(remove_incomplete_target_dir_with(&rootfs, &wrong_uid_mock).is_err());
        assert_eq!(fs::read(rootfs.join("user_data.txt")).unwrap(), b"keep");

        // Group-writable parent (0775) rejected
        let mock = MockPlatform::new(tmp.path().join("mountinfo2"));
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(ensure_secure_rootfs_parent_with(&parent, &mock).is_err());
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();

        // Non-empty target without SafeBox marker (or with insecure 0666 marker) is preserved by run_setup_with
        let unmarked = parent.join("unmarked_rootfs");
        create_dir_0755(&unmarked);
        write_file_0644(&unmarked.join("important.db"), b"precious");
        write_file_0644(&unmarked.join(COMPLETE_MARKER), b"");
        fs::set_permissions(
            unmarked.join(COMPLETE_MARKER),
            fs::Permissions::from_mode(0o666),
        )
        .unwrap();
        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: unmarked.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 1);
        assert_eq!(
            fs::read(unmarked.join("important.db")).unwrap(),
            b"precious"
        );
    }

    #[test]
    fn rootfs_package_list_uses_minimal_cinnamon_and_preserves_apps_themes_l10n() {
        let polkit_pos = ROOTFS_DESKTOP_PACKAGES
            .iter()
            .position(|&p| p == "policykit-1-gnome")
            .expect("policykit-1-gnome must be explicitly listed");
        let cinnamon_pos = ROOTFS_DESKTOP_PACKAGES
            .iter()
            .position(|&p| p == "cinnamon")
            .expect("cinnamon must be listed");
        assert!(
            polkit_pos < cinnamon_pos,
            "policykit-1-gnome must appear before cinnamon to prevent apt pulling gnome-shell"
        );
        for required in [
            "policykit-1-gnome",
            "cinnamon",
            "cinnamon-session",
            "cinnamon-control-center",
            "cinnamon-settings-daemon",
            "cinnamon-screensaver",
            "muffin",
            "cinnamon-l10n",
            "dconf-gsettings-backend",
            "librsvg2-common",
            "nemo",
            "gnome-terminal",
            "gnome-system-monitor",
            "gedit",
            "epiphany-browser",
            "yaru-theme-icon",
            "yaru-theme-gtk",
            "adwaita-icon-theme",
            "fonts-liberation",
            "fonts-dejavu-core",
            "dbus-x11",
            "locales",
            "language-pack-gnome-tr-base",
        ] {
            assert!(
                ROOTFS_DESKTOP_PACKAGES.contains(&required),
                "missing required RootFS package: {required}"
            );
        }

        for excluded in [
            "cinnamon-core",
            "gnome-shell",
            "lightdm",
            "gdm3",
            "xserver-xorg",
            "tumbler",
            "fonts-noto",
        ] {
            assert!(
                !ROOTFS_DESKTOP_PACKAGES.contains(&excluded),
                "unneeded heavy/meta package should not be in ROOTFS_DESKTOP_PACKAGES: {excluded}"
            );
        }

        for keep_rule in [
            "path-include=/usr/share/locale/locale.alias",
            "path-include=/usr/share/locale/C/*",
            "path-include=/usr/share/locale/en/*",
            "path-include=/usr/share/locale/en_US/*",
            "path-include=/usr/share/locale/en_GB/*",
            "path-include=/usr/share/locale/tr/*",
            "path-include=/usr/share/locale/tr_TR/*",
        ] {
            assert!(
                DPKG_NODOC_CONFIG.contains(keep_rule),
                "missing locale preserve rule: {keep_rule}"
            );
        }
        assert!(!DPKG_NODOC_CONFIG.contains("/usr/share/i18n"));

        let script = build_stage2_install_script();
        assert!(script.contains("--no-install-recommends"));
        assert!(script.contains("-o Acquire::Languages=none"));

        assert!(DPKG_NODOC_CONFIG.contains("path-include=/usr/share/doc/*/copyright"));
        assert!(!STAGE2_CLEANUP_SCRIPT.contains("rm -rf /usr/share/doc/*"));
        assert!(STAGE2_CLEANUP_SCRIPT.contains("! -name copyright"));
        for keep_locale in [
            "! -name locale.alias",
            "! -name C",
            "! -name en",
            "! -name 'en_*'",
            "! -name tr",
            "! -name 'tr_*'",
        ] {
            assert!(
                STAGE2_CLEANUP_SCRIPT.contains(keep_locale),
                "cleanup script missing locale preserve guard: {keep_locale}"
            );
        }
        assert!(!STAGE2_CLEANUP_SCRIPT.contains("/usr/share/i18n"));
        assert!(!STAGE2_CLEANUP_SCRIPT.contains("/usr/share/locale-langpack"));
    }

    #[test]
    fn mock_setup_writes_dpkg_nodoc_config_into_completed_rootfs() {
        let tmp = TestTempDir::new("mock_nodoc_cfg");
        let rootfs = tmp.path().join("rootfs");
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 0);
        let nodoc_path = rootfs.join("etc/dpkg/dpkg.cfg.d/01-safebox-nodoc");
        assert!(nodoc_path.is_file());
        let content = fs::read_to_string(nodoc_path).unwrap();
        assert_eq!(content, DPKG_NODOC_CONFIG);
        assert!(rootfs.join(COMPLETE_MARKER).is_file());
    }

    #[test]
    fn missing_debootstrap_triggers_apt_install_with_no_install_recommends() {
        let tmp = TestTempDir::new("missing_debootstrap");
        let rootfs = tmp.path().join("rootfs");
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        mock.missing_bins.borrow_mut().push("debootstrap".into());

        let rc = run_setup_with(
            SetupConfig {
                auto_yes: true,
                rootfs_dir: rootfs.clone(),
                distro: "noble".into(),
            },
            &mock,
        );
        assert_eq!(rc, 0);

        let commands = mock.commands.borrow();
        let update_pos = commands
            .iter()
            .position(|(prog, args)| prog == "apt-get" && args == &["update", "-qq"])
            .expect("apt-get update should run when debootstrap is missing");
        let install_pos = commands
            .iter()
            .position(|(prog, args)| {
                prog == "apt-get"
                    && args
                        == &[
                            "install",
                            "-y",
                            "-qq",
                            "--no-install-recommends",
                            "debootstrap",
                        ]
            })
            .expect("apt-get install --no-install-recommends debootstrap should run");
        let debootstrap_pos = commands
            .iter()
            .position(|(prog, _)| prog == "debootstrap")
            .expect("stage 1 debootstrap should proceed after install");

        assert!(update_pos < install_pos);
        assert!(install_pos < debootstrap_pos);
    }

    #[test]
    fn ensure_etc_hosts_mountpoint_creates_missing_regular_file() {
        let tmp = TestTempDir::new("hosts_create_missing");
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        ensure_etc_hosts_mountpoint(tmp.path(), &mock).unwrap();
        let hosts = tmp.path().join("etc/hosts");
        let meta = fs::symlink_metadata(&hosts).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o644);
        assert_eq!(
            fs::read_to_string(&hosts).unwrap(),
            "127.0.0.1 localhost\n::1 localhost\n"
        );
    }

    #[test]
    fn ensure_etc_hosts_mountpoint_preserves_existing_file() {
        let tmp = TestTempDir::new("hosts_preserve_existing");
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        fs::create_dir_all(tmp.path().join("etc")).unwrap();
        let hosts = tmp.path().join("etc/hosts");
        fs::write(&hosts, "127.0.0.1 existing-host\n").unwrap();
        ensure_etc_hosts_mountpoint(tmp.path(), &mock).unwrap();
        assert_eq!(
            fs::read_to_string(&hosts).unwrap(),
            "127.0.0.1 existing-host\n"
        );
    }

    #[test]
    fn ensure_etc_hosts_mountpoint_rejects_symlink() {
        let tmp = TestTempDir::new("hosts_reject_symlink");
        let mock = MockPlatform::new(tmp.path().join("mountinfo"));
        fs::create_dir_all(tmp.path().join("etc")).unwrap();
        let target = tmp.path().join("outside");
        fs::write(&target, "secret").unwrap();
        std::os::unix::fs::symlink(&target, tmp.path().join("etc/hosts")).unwrap();
        assert!(ensure_etc_hosts_mountpoint(tmp.path(), &mock).is_err());
    }
}
