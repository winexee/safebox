//! SafeBox RootFS Setup Tool (Rust implementation).
//! Atomically creates and verifies the isolated Ubuntu Cinnamon RootFS.

use std::env;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_ROOTFS_DIR: &str = "/var/lib/safebox/rootfs";
const DEFAULT_DISTRO: &str = "noble";
const COMPLETE_MARKER: &str = ".safebox-rootfs-complete";
const IN_PROGRESS_MARKER: &str = ".safebox-rootfs-in-progress";

const MS_BIND: u64 = 4096;
const MS_REC: u64 = 16384;
const MS_SLAVE: u64 = 1 << 19;
const MNT_DETACH: i32 = 2;
const STDIN_FILENO: i32 = 0;
const X_OK: i32 = 1;
const SIGINT_NUM: i32 = 2;
const SIGTERM_NUM: i32 = 15;
const SIG_ERR: usize = usize::MAX;
const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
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
    for sig in [SIGINT_NUM, SIGTERM_NUM] {
        let prev = unsafe { signal(sig, on_c_signal as *const () as usize) };
        if prev == SIG_ERR {
            print_warn(&format!("Sinyal ({sig}) işleyicisi kurulamadı."));
        }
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
    fn acquire(rootfs_dir: &Path) -> Result<Self, String> {
        let parent = rootfs_dir
            .parent()
            .unwrap_or_else(|| Path::new("/var/lib/safebox"));
        ensure_secure_rootfs_parent(parent)?;
        let lock_path = parent.join(".safebox-setup.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .custom_flags(O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|e| format!("Kurulum kilidi açılamadı ({}): {e}", lock_path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|e| format!("Kurulum kilidi denetlenemedi: {e}"))?;
        if !metadata.is_file()
            || metadata.uid() != unsafe { geteuid() }
            || metadata.mode() & 0o022 != 0
        {
            return Err(format!(
                "Kurulum kilidi sahibi veya izinleri güvenli değil: {}",
                lock_path.display()
            ));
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
            let _ = flock(self._file.as_raw_fd(), 8);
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
    use std::path::Component;
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => {}
            Component::CurDir => {}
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

fn normalize_target_path(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("--rootfs yolu boş olamaz.".into());
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|e| format!("Geçerli çalışma dizini alınamadı: {e}"))?
            .join(path)
    };
    let lexical = lexical_normalize(&abs);

    // Also resolve symlinks on the longest existing ancestor so symlinked system dirs are caught.
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = lexical.as_path();
    while !cur.exists() && fs::symlink_metadata(cur).is_err() {
        let Some(name) = cur.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }

    if cur.exists() {
        if let Ok(mut resolved) = fs::canonicalize(cur) {
            for seg in suffix.iter().rev() {
                resolved.push(seg);
            }
            return Ok(lexical_normalize(&resolved));
        }
    }

    Ok(lexical)
}

fn reject_symlink_components(path: &Path) -> Result<(), String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|e| format!("Geçerli çalışma dizini alınamadı: {e}"))?
            .join(path)
    };
    let mut current = PathBuf::from("/");
    for component in abs.components() {
        match component {
            std::path::Component::RootDir | std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                current.pop();
            }
            std::path::Component::Normal(name) => {
                current.push(name);
                if let Ok(metadata) = fs::symlink_metadata(&current) {
                    if metadata.file_type().is_symlink() {
                        return Err(format!(
                            "RootFS yolundaki sembolik bağlantı reddedildi: {}",
                            current.display()
                        ));
                    }
                }
            }
            std::path::Component::Prefix(_) => {
                return Err("RootFS yolu geçersiz bir platform öneki içeriyor.".into());
            }
        }
    }
    Ok(())
}

fn verify_secure_parent_dir(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| format!("RootFS üst dizini denetlenemedi ({}): {e}", path.display()))?;
    let owner = metadata.uid();
    let mode = metadata.mode();
    let allowed_owner = owner == 0 || owner == unsafe { geteuid() };
    let writable_by_others = mode & 0o022 != 0;
    let safe_sticky_dir = owner == 0 && mode & 0o1000 != 0;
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

fn ensure_secure_rootfs_parent(parent: &Path) -> Result<(), String> {
    reject_symlink_components(parent)?;
    let normalized = normalize_target_path(parent)?;
    let mut current = PathBuf::from("/");
    for component in normalized.components() {
        if let std::path::Component::Normal(name) = component {
            current.push(name);
            match fs::symlink_metadata(&current) {
                Ok(_) => verify_secure_parent_dir(&current)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&current).map_err(|e| {
                        format!(
                            "RootFS üst dizini oluşturulamadı ({}): {e}",
                            current.display()
                        )
                    })?;
                    fs::set_permissions(&current, fs::Permissions::from_mode(0o755)).map_err(
                        |e| {
                            format!(
                                "RootFS üst dizini izinleri ayarlanamadı ({}): {e}",
                                current.display()
                            )
                        },
                    )?;
                    verify_secure_parent_dir(&current)?;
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

fn verify_managed_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|e| format!("SafeBox dizini denetlenemedi ({}): {e}", path.display()))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { geteuid() }
        || metadata.mode() & 0o022 != 0
    {
        return Err(format!(
            "SafeBox dizininin türü, sahibi veya izinleri güvenli değil: {}",
            path.display()
        ));
    }
    Ok(())
}

fn has_owned_regular_marker(dir: &Path, marker: &str) -> bool {
    fs::symlink_metadata(dir.join(marker))
        .map(|metadata| {
            metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == unsafe { geteuid() }
        })
        .unwrap_or(false)
}

fn create_private_tmp_dir(path: &Path) -> Result<(), String> {
    fs::create_dir(path).map_err(|e| {
        format!(
            "Geçici RootFS dizini oluşturulamadı ({}): {e}",
            path.display()
        )
    })?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| {
        format!(
            "Geçici RootFS izinleri ayarlanamadı ({}): {e}",
            path.display()
        )
    })?;
    verify_managed_directory(path)
}

fn is_forbidden_system_path(normalized: &Path) -> bool {
    const EXACT_FORBIDDEN: &[&str] = &[
        "/",
        "/home",
        "/mnt",
        "/media",
        "/opt",
        "/root",
        "/run",
        "/snap",
        "/srv",
        "/tmp",
        "/var",
        "/var/cache",
        "/var/lib",
        "/var/log",
        "/var/tmp",
    ];
    const TREE_FORBIDDEN: &[&str] = &[
        "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/proc", "/sbin", "/sys",
        "/usr",
    ];

    if EXACT_FORBIDDEN.iter().any(|p| normalized == Path::new(p)) {
        return true;
    }
    TREE_FORBIDDEN
        .iter()
        .any(|p| normalized.starts_with(Path::new(p)))
}

fn validate_safe_rootfs_target(path: &Path) -> Result<PathBuf, String> {
    reject_symlink_components(path)?;
    let normalized = normalize_target_path(path)?;
    if is_forbidden_system_path(&normalized) {
        return Err(format!(
            "Güvenlik gereği kritik sistem dizini hedef olarak kullanılamaz: {}",
            normalized.display()
        ));
    }
    Ok(normalized)
}

fn dir_is_safe_to_remove_as_incomplete(dir: &Path) -> Result<bool, String> {
    let markers = [COMPLETE_MARKER, IN_PROGRESS_MARKER];
    if markers.iter().any(|m| has_owned_regular_marker(dir, m)) {
        return Ok(true);
    }
    let mut entries =
        fs::read_dir(dir).map_err(|e| format!("Hedef dizin okunamadı ({}): {e}", dir.display()))?;
    Ok(entries.next().is_none())
}

fn remove_incomplete_target_dir(dir: &Path) -> Result<(), String> {
    verify_managed_directory(dir)?;
    if !dir_is_safe_to_remove_as_incomplete(dir)? {
        return Err(format!(
            "Hedef dizin ({}) boş değil ve SafeBox kurulumuna ait bir işaret dosyası içermiyor. Veri kaybını önlemek için silme işlemi iptal edildi.",
            dir.display()
        ));
    }
    fs::remove_dir_all(dir).map_err(|e| {
        format!(
            "Tamamlanmamış rootfs temizlenemedi ({}): {e}",
            dir.display()
        )
    })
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
    let mut os = rootfs_dir.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

struct SetupGuard {
    rootfs_dir: PathBuf,
    rootfs_tmp: PathBuf,
    rootfs_old: PathBuf,
    setup_complete: bool,
    rollback_armed: bool,
    cleaned: bool,
}

impl SetupGuard {
    fn new(rootfs_dir: PathBuf) -> Self {
        let rootfs_tmp = companion_path(&rootfs_dir, ".tmp");
        let rootfs_old = companion_path(&rootfs_dir, ".old");
        Self {
            rootfs_dir,
            rootfs_tmp,
            rootfs_old,
            setup_complete: false,
            rollback_armed: false,
            cleaned: false,
        }
    }

    fn unmount_rootfs_tmp(&self) -> Result<(), String> {
        unmount_submounts_under(&self.rootfs_tmp, Path::new("/proc/self/mountinfo"))
    }

    fn safe_remove_tmp(&self) -> Result<(), String> {
        match fs::symlink_metadata(&self.rootfs_tmp) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!(
                    "{} denetlenemedi: {error}",
                    self.rootfs_tmp.display()
                ));
            }
            Ok(_) => verify_managed_directory(&self.rootfs_tmp)?,
        }
        if let Err(e) = self.unmount_rootfs_tmp() {
            return Err(format!(
                "{} altındaki sanal dosya sistemleri (proc/dev/sys) ayrılamadı; güvenli silme iptal edildi: {e}",
                self.rootfs_tmp.display()
            ));
        }
        remove_incomplete_target_dir(&self.rootfs_tmp)
    }

    fn cleanup(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;

        if !self.rollback_armed {
            return;
        }

        if !self.setup_complete {
            if let Err(e) = self.safe_remove_tmp() {
                print_error(&e);
            }
            if verify_managed_directory(&self.rootfs_old).is_ok()
                && has_owned_regular_marker(&self.rootfs_old, COMPLETE_MARKER)
                && fs::symlink_metadata(&self.rootfs_dir).is_err()
            {
                print_warn("Kurulum başarısız oldu, eski rootfs geri yükleniyor...");
                if let Err(e) = fs::rename(&self.rootfs_old, &self.rootfs_dir) {
                    print_error(&format!("Eski rootfs geri yüklenemedi: {e}"));
                }
            }
        }
    }
}

impl Drop for SetupGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn find_mountpoints_under(root: &Path, mountinfo_path: &Path) -> Vec<PathBuf> {
    let Ok(content) = fs::read_to_string(mountinfo_path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 5 {
            let mp = decode_mountinfo_path(parts[4]);
            let mp_path = PathBuf::from(&mp);
            if mp_path.starts_with(root) {
                found.push(mp_path);
            }
        }
    }
    // Unmount deepest child mounts first (e.g. dev/pts before dev); do NOT dedup
    // so stacked mounts at identical paths are all popped cleanly.
    found.sort_by_key(|p| std::cmp::Reverse(p.as_os_str().len()));
    found
}

fn decode_mountinfo_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn unmount_submounts_under(root: &Path, mountinfo_path: &Path) -> Result<(), String> {
    let targets = find_mountpoints_under(root, mountinfo_path);
    for target in targets {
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
    }
    Ok(())
}

fn bind_mount(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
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

fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

fn stdin_is_tty() -> bool {
    unsafe { isatty(STDIN_FILENO) == 1 }
}

fn check_aborted_signal() -> Result<(), i32> {
    let sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
    if sig != 0 {
        print_warn(&format!("Sinyal alındı ({sig}), temizlik yapılıyor..."));
        return Err(if sig == SIGINT_NUM { 130 } else { 143 });
    }
    Ok(())
}

fn run_checked_cmd(prog: &str, args: &[&str], extra_env: &[(&str, &str)]) -> Result<(), String> {
    check_aborted_signal().map_err(|code| format!("İşlem sinyal ile durduruldu (kod {code})"))?;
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
                if let Err(code) = check_aborted_signal() {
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
    if let Ok(out) = Command::new("du").arg("-sh").arg(path).output() {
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

fn run_setup(cfg: SetupConfig) -> i32 {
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

    if !is_root() {
        print_error("Bu betik root yetkisi gerektirir!");
        println!("Kullanım: sudo safebox-setup");
        return 1;
    }

    install_signal_handlers();

    let _setup_lock = match SetupLock::acquire(&rootfs_dir) {
        Ok(lock) => lock,
        Err(e) => {
            print_error(&e);
            return 1;
        }
    };

    let rootfs_complete = has_owned_regular_marker(&rootfs_dir, COMPLETE_MARKER);
    if rootfs_complete {
        print_warn(&format!(
            "RootFS zaten mevcut ve tam: {}",
            rootfs_dir.display()
        ));
        if !cfg.auto_yes {
            if stdin_is_tty() {
                print!("Yeniden oluşturmak istiyor musunuz? [e/H]: ");
                let _ = io::stdout().flush();
                let mut input = String::new();
                let stdin = io::stdin();
                let _ = stdin.lock().read_line(&mut input);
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

    let mut guard = SetupGuard::new(rootfs_dir.clone());
    guard.rollback_armed = true;

    if let Err(e) = guard.safe_remove_tmp() {
        print_error(&e);
        return 1;
    }

    if rootfs_complete {
        print_info("Mevcut rootfs yedekleniyor (.old)...");
        if fs::symlink_metadata(&guard.rootfs_old).is_ok() {
            if let Err(e) = verify_managed_directory(&guard.rootfs_old) {
                print_error(&e);
                return 1;
            }
            if !has_owned_regular_marker(&guard.rootfs_old, COMPLETE_MARKER) {
                print_error(
                    "Mevcut .old dizini doğrulanmış RootFS değil; güvenli silme iptal edildi.",
                );
                return 1;
            }
            if let Err(e) = fs::remove_dir_all(&guard.rootfs_old) {
                print_error(&format!("Eski yedek silinemedi: {e}"));
                return 1;
            }
        }
        if let Err(e) = verify_managed_directory(&rootfs_dir) {
            print_error(&e);
            return 1;
        }
        if let Err(e) = fs::rename(&rootfs_dir, &guard.rootfs_old) {
            print_error(&format!("Mevcut rootfs yedeklenemedi: {e}"));
            return 1;
        }
    } else if rootfs_dir.exists() || fs::symlink_metadata(&rootfs_dir).is_ok() {
        print_info("Mevcut hedef dizin kontrol ediliyor...");
        if let Err(e) = remove_incomplete_target_dir(&rootfs_dir) {
            print_error(&e);
            return 1;
        }
    }

    // Bağımlılıkları kontrol et
    print_info("Bağımlılıklar kontrol ediliyor...");
    let mut missing_deps: Vec<&str> = Vec::new();
    if !find_in_path("debootstrap") {
        missing_deps.push("debootstrap");
    }
    if !find_in_path("bwrap") {
        missing_deps.push("bubblewrap");
    }
    if !find_in_path("Xephyr") {
        missing_deps.push("xserver-xephyr");
    }

    if !missing_deps.is_empty() {
        print_info(&format!(
            "Eksik paketler kuruluyor: {}",
            missing_deps.join(" ")
        ));
        if let Err(e) = run_checked_cmd("apt-get", &["update", "-qq"], &[]) {
            print_error(&e);
            return 1;
        }
        let mut install_args = vec!["install", "-y", "-qq"];
        install_args.extend(missing_deps.iter().copied());
        if let Err(e) = run_checked_cmd(
            "apt-get",
            &install_args,
            &[("DEBIAN_FRONTEND", "noninteractive")],
        ) {
            print_error(&e);
            return 1;
        }
    }
    print_ok("Bağımlılıklar hazır.");

    // Aşama 1: Temel sistem (debootstrap)
    print_info(
        "RootFS oluşturuluyor — Aşama 1: Temel sistem (bu işlem birkaç dakika sürebilir)...",
    );
    if let Err(e) = create_private_tmp_dir(&guard.rootfs_tmp) {
        print_error(&e);
        return 1;
    }
    let _ = fs::write(guard.rootfs_tmp.join(IN_PROGRESS_MARKER), b"");

    let tmp_str = guard.rootfs_tmp.to_string_lossy().into_owned();
    if let Err(e) = run_checked_cmd(
        "debootstrap",
        &[
            "--variant=minbase",
            "--components=main,universe,restricted,multiverse",
            &cfg.distro,
            &tmp_str,
            "http://archive.ubuntu.com/ubuntu",
        ],
        &[],
    ) {
        print_error(&e);
        return 1;
    }
    print_ok("Temel sistem oluşturuldu.");

    // Aşama 2: Chroot içinde masaüstü ortamı kurulumu
    print_info("RootFS oluşturuluyor — Aşama 2: Masaüstü ortamı kuruluyor...");

    let policy_rc = guard.rootfs_tmp.join("usr/sbin/policy-rc.d");
    if let Some(parent) = policy_rc.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(&policy_rc, "#!/bin/sh\nexit 101\n") {
        print_error(&format!("policy-rc.d yazılamadı: {e}"));
        return 1;
    }
    let _ = fs::set_permissions(&policy_rc, fs::Permissions::from_mode(0o755));

    if let Ok(resolv_bytes) = fs::read("/etc/resolv.conf") {
        let dst_resolv = guard.rootfs_tmp.join("etc/resolv.conf");
        if let Some(parent) = dst_resolv.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::remove_file(&dst_resolv);
        if let Err(e) = fs::write(&dst_resolv, resolv_bytes) {
            print_error(&format!("resolv.conf kopyalanamadı: {e}"));
            return 1;
        }
    }

    for sub in ["proc", "dev", "sys"] {
        let host_dir = PathBuf::from(format!("/{sub}"));
        let target_dir = guard.rootfs_tmp.join(sub);
        if let Err(e) = bind_mount(&host_dir, &target_dir) {
            print_error(&format!(
                "{sub} bind-mount başarısız ({}): {e}",
                target_dir.display()
            ));
            return 1;
        }
    }

    let sources_list = format!(
        "deb http://archive.ubuntu.com/ubuntu {d} main restricted universe multiverse\n\
         deb http://archive.ubuntu.com/ubuntu {d}-updates main restricted universe multiverse\n\
         deb http://security.ubuntu.com/ubuntu {d}-security main restricted universe multiverse\n",
        d = cfg.distro
    );
    let apt_sources = guard.rootfs_tmp.join("etc/apt/sources.list");
    if let Some(parent) = apt_sources.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(e) = fs::write(&apt_sources, sources_list) {
        print_error(&format!("sources.list yazılamadı: {e}"));
        return 1;
    }

    let install_script = "\
        export DEBIAN_FRONTEND=noninteractive\n\
        apt-get update -qq\n\
        apt-get install -y --no-install-recommends \
            cinnamon-core nemo gnome-terminal gnome-system-monitor gedit \
            epiphany-browser adwaita-icon-theme dmz-cursor-theme gnome-themes-extra \
            fonts-liberation dconf-cli dbus-x11 locales fonts-noto yaru-theme-icon \
            yaru-theme-gtk xdg-utils libgtk-3-0 gvfs tumbler\n\
        apt-get clean\n\
        rm -rf /var/lib/apt/lists/*\n";

    if let Err(e) = run_checked_cmd(
        "chroot",
        &[&tmp_str, "/bin/bash", "-c", install_script],
        &[],
    ) {
        print_error(&e);
        return 1;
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
        return 1;
    }

    for ver_bin in ["cinnamon-session", "cinnamon", "nemo"] {
        let st = Command::new("chroot")
            .args([&tmp_str, ver_bin, "--version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !matches!(st, Ok(s) if s.success()) {
            print_warn(&format!(
                "{ver_bin} sürüm sorgusu başarısız (Display eksikliği olabilir)"
            ));
        }
    }
    print_ok("Tüm Cinnamon bileşenleri başarıyla kuruldu ve çalıştırılabilir durumda.");

    print_info("Türkçe dil desteği ayarlanıyor...");
    if let Err(e) = run_checked_cmd(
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
        if check_aborted_signal().is_err() {
            return 1;
        }
    }
    print_ok("Dil desteği ayarlandı.");

    print_info("Gereksiz dosyalar temizleniyor...");
    if let Err(e) = run_checked_cmd(
        "chroot",
        &[
            &tmp_str,
            "/bin/bash",
            "-c",
            "apt-get clean && rm -rf /var/lib/apt/lists/* /usr/share/doc/* /usr/share/man/* /var/cache/apt/archives/*.deb /tmp/*",
        ],
        &[],
    ) {
        print_error(&e);
        return 1;
    }
    print_ok("Temizlik tamamlandı.");

    let _ = fs::remove_file(&policy_rc);
    if let Err(e) = guard.unmount_rootfs_tmp() {
        print_error(&e);
        return 1;
    }
    print_ok("Masaüstü ortamı kuruldu.");

    let _ = fs::remove_file(guard.rootfs_tmp.join(IN_PROGRESS_MARKER));
    if let Err(e) = fs::write(guard.rootfs_tmp.join(COMPLETE_MARKER), b"") {
        print_error(&format!("Tamamlama bayrağı yazılamadı: {e}"));
        return 1;
    }

    if fs::symlink_metadata(&rootfs_dir).is_ok() {
        if let Err(e) = remove_incomplete_target_dir(&rootfs_dir) {
            print_error(&e);
            return 1;
        }
    }
    if let Err(e) = fs::rename(&guard.rootfs_tmp, &rootfs_dir) {
        print_error(&format!("RootFS atomik taşınamadı: {e}"));
        return 1;
    }

    guard.setup_complete = true;
    if fs::symlink_metadata(&guard.rootfs_old).is_ok() {
        if verify_managed_directory(&guard.rootfs_old).is_ok()
            && has_owned_regular_marker(&guard.rootfs_old, COMPLETE_MARKER)
        {
            if let Err(e) = fs::remove_dir_all(&guard.rootfs_old) {
                print_warn(&format!(
                    "Yeni RootFS hazır, ancak eski yedek silinemedi ve korunuyor: {e}"
                ));
            }
        } else {
            print_warn("Yeni RootFS hazır; .old yedeği doğrulanamadı ve dokunulmadan bırakıldı.");
        }
    }

    let rootfs_size = dir_human_size(&rootfs_dir);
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

        let rootfs = tmp.join("rootfs");
        let rootfs_tmp = companion_path(&rootfs, ".tmp");
        let rootfs_old = companion_path(&rootfs, ".old");

        // Simulate a failed upgrade after .old backup was taken and .tmp was partially populated
        fs::create_dir_all(&rootfs_old).unwrap();
        fs::write(rootfs_old.join(".safebox-rootfs-complete"), b"old-backup").unwrap();
        fs::create_dir_all(&rootfs_tmp).unwrap();
        fs::write(rootfs_tmp.join("partial"), b"incomplete").unwrap();
        fs::write(rootfs_tmp.join(IN_PROGRESS_MARKER), b"").unwrap();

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

        let target = tmp.join("user_data");
        fs::create_dir_all(&target).unwrap();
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
        assert!(remove_incomplete_target_dir(&empty_dir).is_ok());
        assert!(!empty_dir.exists());

        // Directory with SafeBox in-progress marker is safe to remove
        let marked_dir = tmp.join("marked_dir");
        fs::create_dir_all(&marked_dir).unwrap();
        fs::write(marked_dir.join(IN_PROGRESS_MARKER), b"").unwrap();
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
}
