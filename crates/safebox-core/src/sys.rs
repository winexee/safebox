//! Minimal POSIX / Linux syscall helpers linked directly against libc
//! so safebox-core builds completely offline with zero external crates.

use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

pub const EXIT_OK: i32 = 0;
pub const EXIT_NO_DISPLAY: i32 = 101;
pub const EXIT_MISSING_TOOL_OR_XEPHYR: i32 = 102;
pub const EXIT_MISSING_SHARE_FILE: i32 = 103;
pub const EXIT_MISSING_GUEST_ETC: i32 = 104;
pub const EXIT_MISSING_ROOTFS: i32 = 105;
pub const EXIT_ALREADY_RUNNING: i32 = 106;
pub const EXIT_CGROUP_POLICY_FAILED: i32 = 107;
pub const EXIT_INVALID_ARGS: i32 = 108;
pub const EXIT_SECCOMP_FAILED: i32 = 109;
pub const EXIT_SIGINT: i32 = 130;
pub const EXIT_SIGTERM: i32 = 143;

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;
const W_OK: i32 = 2;
const X_OK: i32 = 1;
const F_DUPFD: i32 = 0;
const F_GETFD: i32 = 1;
const F_SETFD: i32 = 2;
const F_DUPFD_CLOEXEC: i32 = 1030;
const FD_CLOEXEC: i32 = 1;
const SIGINT_NUM: i32 = 2;
const SIGKILL_NUM: i32 = 9;
const SIGTERM_NUM: i32 = 15;
const PR_SET_PDEATHSIG: i32 = 1;
const RLIMIT_CORE: i32 = 4;
const SIG_ERR: usize = usize::MAX;
pub const O_RDONLY: i32 = 0;
pub const O_WRONLY: i32 = 1;
pub const O_CREAT: i32 = 0o100;
pub const O_EXCL: i32 = 0o200;
pub const O_NONBLOCK: i32 = 0o4000;
pub const O_CLOEXEC: i32 = 0o2000000;
pub const AT_FDCWD: i32 = -100;
pub const AT_REMOVEDIR: i32 = 0x200;
pub const CLONE_NEWUSER: i32 = 0x1000_0000;
#[cfg(target_arch = "aarch64")]
pub const O_DIRECTORY: i32 = 0o40000;
#[cfg(not(target_arch = "aarch64"))]
pub const O_DIRECTORY: i32 = 0o200000;
#[cfg(target_arch = "aarch64")]
pub const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(target_arch = "aarch64"))]
pub const O_NOFOLLOW: i32 = 0o400000;

static RECEIVED_SIGNAL: AtomicI32 = AtomicI32::new(0);

#[repr(C)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: isize,
    tm_zone: *const u8,
}

#[cfg(target_pointer_width = "64")]
#[repr(C)]
struct Statvfs {
    f_bsize: usize,
    f_frsize: usize,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_favail: u64,
    f_fsid: usize,
    f_flag: usize,
    f_namemax: usize,
    __f_spare: [i32; 6],
}

#[repr(C)]
struct Rlimit {
    rlim_cur: u64,
    rlim_max: u64,
}

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
    fn access(pathname: *const u8, mode: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn pipe2(fds: *mut i32, flags: i32) -> i32;
    fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
    fn fork() -> i32;
    fn unshare(flags: i32) -> i32;
    fn setresuid(ruid: u32, euid: u32, suid: u32) -> i32;
    fn setresgid(rgid: u32, egid: u32, sgid: u32) -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
    fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
    #[cfg(test)]
    fn getrlimit(resource: i32, rlim: *mut Rlimit) -> i32;
    fn getppid() -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn time(tloc: *mut isize) -> isize;
    fn localtime_r(timep: *const isize, result: *mut Tm) -> *mut Tm;
    fn gmtime_r(timep: *const isize, result: *mut Tm) -> *mut Tm;
    fn openat(dirfd: i32, pathname: *const u8, flags: i32, ...) -> i32;
    fn mkdirat(dirfd: i32, pathname: *const u8, mode: u32) -> i32;
    fn unlinkat(dirfd: i32, pathname: *const u8, flags: i32) -> i32;
    fn fchmod(fd: i32, mode: u32) -> i32;
    fn fdopendir(fd: i32) -> *mut std::ffi::c_void;
    fn readdir(dirp: *mut std::ffi::c_void) -> *const LinuxDirent;
    fn closedir(dirp: *mut std::ffi::c_void) -> i32;
    #[cfg(target_pointer_width = "64")]
    fn statvfs(path: *const u8, buf: *mut Statvfs) -> i32;
}

/// 64-bit Linux `struct dirent` layout (x86_64 and aarch64 glibc/musl).
#[repr(C)]
struct LinuxDirent {
    d_ino: u64,
    d_off: i64,
    d_reclen: u16,
    d_type: u8,
    d_name: [u8; 256],
}

/// Returns free unprivileged disk space in bytes on the filesystem containing `path`.
#[cfg(target_pointer_width = "64")]
pub fn available_disk_space_bytes(path: &Path) -> io::Result<u64> {
    let cstr = CString::new(path.as_os_str().as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let mut buf = std::mem::MaybeUninit::<Statvfs>::zeroed();
    let rc = unsafe { statvfs(cstr.as_ptr().cast::<u8>(), buf.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let buf = unsafe { buf.assume_init() };
    let block_size = if buf.f_frsize > 0 {
        buf.f_frsize as u64
    } else {
        buf.f_bsize as u64
    };
    Ok(buf.f_bavail.saturating_mul(block_size))
}

extern "C" fn on_c_signal(sig: i32) {
    let _ = RECEIVED_SIGNAL.compare_exchange(0, sig, Ordering::SeqCst, Ordering::SeqCst);
}

pub fn install_signal_handlers() -> io::Result<()> {
    RECEIVED_SIGNAL.store(0, Ordering::SeqCst);
    for sig in [SIGINT_NUM, SIGTERM_NUM] {
        let prev = unsafe { signal(sig, on_c_signal as *const () as usize) };
        if prev == SIG_ERR {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn take_received_signal() -> Option<i32> {
    let sig = RECEIVED_SIGNAL.load(Ordering::SeqCst);
    if sig == 0 {
        None
    } else {
        Some(sig)
    }
}

pub fn signal_exit_code(sig: i32) -> i32 {
    if sig == SIGINT_NUM {
        EXIT_SIGINT
    } else {
        EXIT_SIGTERM
    }
}

pub fn try_flock_exclusive(file: &File) -> io::Result<bool> {
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if rc == 0 {
        Ok(true)
    } else {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock {
            Ok(false)
        } else {
            Err(err)
        }
    }
}

pub fn is_writable_dir(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let Ok(cstr) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { access(cstr.as_ptr().cast::<u8>(), W_OK) == 0 }
}

pub fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(cstr) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { access(cstr.as_ptr().cast::<u8>(), X_OK) == 0 }
}

pub fn is_socket_file(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            !meta.file_type().is_symlink()
                && meta.file_type().is_socket()
                && meta.uid() == current_euid()
        }
        Err(_) => false,
    }
}

pub fn current_uid() -> u32 {
    unsafe { getuid() }
}

pub fn current_euid() -> u32 {
    unsafe { geteuid() }
}

pub fn current_gid() -> u32 {
    unsafe { getgid() }
}

pub fn current_egid() -> u32 {
    unsafe { getegid() }
}

pub(crate) fn username_for_uid_from_passwd(contents: &str, uid: u32) -> Option<String> {
    let uid_str = uid.to_string();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut fields = trimmed.split(':');
        let name = fields.next()?;
        let _pw = fields.next()?;
        let field_uid = fields.next()?;
        if field_uid == uid_str && !name.is_empty() {
            return Some(name.to_string());
        }
    }
    None
}

pub fn current_username() -> Option<String> {
    let uid = current_uid();
    if let Ok(contents) = fs::read_to_string("/etc/passwd") {
        if let Some(name) = username_for_uid_from_passwd(&contents, uid) {
            return Some(name);
        }
    }
    std::env::var("USER").ok().filter(|v| !v.is_empty())
}

pub fn create_cloexec_pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0i32; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((fds[0], fds[1]))
}

pub fn close_fd(fd: RawFd) {
    if fd >= 0 {
        unsafe {
            let _ = close(fd);
        }
    }
}

/// RAII wrapper ensuring raw pipe file descriptors are closed on every exit path.
pub struct OwnedFd {
    fd: RawFd,
}

impl OwnedFd {
    pub fn new(fd: RawFd) -> Self {
        Self { fd }
    }

    pub fn raw(&self) -> RawFd {
        self.fd
    }
}

impl Drop for OwnedFd {
    fn drop(&mut self) {
        if self.fd >= 0 {
            close_fd(self.fd);
            self.fd = -1;
        }
    }
}

pub fn set_pdeathsig_sigkill(expected_ppid: i32) -> io::Result<()> {
    if unsafe { prctl(PR_SET_PDEATHSIG, SIGKILL_NUM as usize, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // Close the race window where the parent already exited before prctl ran.
    if unsafe { getppid() } != expected_ppid {
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "parent exited before PR_SET_PDEATHSIG",
        ));
    }
    Ok(())
}

/// Sets both soft and hard `RLIMIT_CORE` to 0 so sandboxed processes cannot write core dumps.
pub fn disable_core_dumps() -> io::Result<()> {
    let zero = Rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { setrlimit(RLIMIT_CORE, &zero as *const Rlimit) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub fn get_core_dump_limit() -> io::Result<(u64, u64)> {
    let mut lim = Rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    if unsafe { getrlimit(RLIMIT_CORE, &mut lim as *mut Rlimit) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok((lim.rlim_cur, lim.rlim_max))
    }
}

pub fn write_fd_byte(fd: RawFd, byte: u8) -> io::Result<()> {
    loop {
        let n = unsafe { write(fd, (&byte as *const u8).cast::<std::ffi::c_void>(), 1) };
        if n == 1 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

pub fn read_fd_byte(fd: RawFd) -> io::Result<Option<u8>> {
    let mut byte = 0u8;
    loop {
        let n = unsafe { read(fd, (&mut byte as *mut u8).cast::<std::ffi::c_void>(), 1) };
        if n == 1 {
            return Ok(Some(byte));
        }
        if n == 0 {
            return Ok(None);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

pub fn fork_process() -> io::Result<i32> {
    let pid = unsafe { fork() };
    if pid < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(pid)
    }
}

pub fn unshare_userns() -> io::Result<()> {
    if unsafe { unshare(CLONE_NEWUSER) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn set_res_uid_gid_root() -> io::Result<()> {
    if unsafe { setresgid(0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { setresuid(0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn wait_child_exit_code(pid: i32) -> io::Result<i32> {
    let mut status = 0i32;
    loop {
        let rc = unsafe { waitpid(pid, &mut status as *mut i32, 0) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        // POSIX wait status decoding
        let term_sig = status & 0x7f;
        if term_sig == 0 {
            return Ok((status >> 8) & 0xff);
        }
        return Ok(128 + term_sig);
    }
}

/// Ensures `path` exists as a non-symlink directory owned by `current_euid()` with strict `0700` mode.
/// Never modifies permissions or ownership of parent directories.
pub fn ensure_secure_dir(path: &Path) -> Result<(), String> {
    ensure_secure_dir_for_uid(path, current_euid(), 0o700)
}

/// Ensures `path` exists as a non-symlink directory owned by `expected_uid` with strict `mode`.
pub(crate) fn ensure_secure_dir_for_uid(
    path: &Path,
    expected_uid: u32,
    mode: u32,
) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Güvensiz symlink dizin reddedildi: {}",
                    path.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "Dizin beklenirken dizin olmayan hedef bulundu: {}",
                    path.display()
                ));
            }
            if meta.uid() != expected_uid {
                return Err(format!(
                    "Dizin sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
                    path.display(),
                    meta.uid()
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent).map_err(|err| {
                    format!("Üst dizin hazırlanamadı ({}): {err}", parent.display())
                })?;
            }
            match DirBuilder::new().mode(mode).create(path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => {
                    return Err(format!("Dizin oluşturulamadı ({}): {err}", path.display()));
                }
            }
        }
        Err(e) => {
            return Err(format!("Dizin incelenemedi ({}): {e}", path.display()));
        }
    }

    let pre_meta = fs::symlink_metadata(path).map_err(|e| {
        format!(
            "Dizin doğrulama öncesi incelenemedi ({}): {e}",
            path.display()
        )
    })?;
    if pre_meta.file_type().is_symlink() {
        return Err(format!(
            "Güvensiz symlink dizin reddedildi: {}",
            path.display()
        ));
    }
    if !pre_meta.is_dir() {
        return Err(format!(
            "Dizin beklenirken dizin olmayan hedef bulundu: {}",
            path.display()
        ));
    }
    if pre_meta.uid() != expected_uid {
        return Err(format!(
            "Dizin sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            pre_meta.uid()
        ));
    }

    let dir_file = OpenOptions::new()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("Dizin güvenli biçimde açılamadı ({}): {e}", path.display()))?;
    let fd_meta = dir_file
        .metadata()
        .map_err(|e| format!("Açık dizin metadata'sı okunamadı ({}): {e}", path.display()))?;
    if !fd_meta.is_dir() {
        return Err(format!("Açılan hedef dizin değil: {}", path.display()));
    }
    if fd_meta.uid() != expected_uid {
        return Err(format!(
            "Açılan dizin sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            fd_meta.uid()
        ));
    }
    if fd_meta.dev() != pre_meta.dev() || fd_meta.ino() != pre_meta.ino() {
        return Err(format!(
            "Dizin kimliği açılış sırasında değişti (TOCTOU): {}",
            path.display()
        ));
    }

    if (fd_meta.permissions().mode() & 0o7777) != mode {
        dir_file
            .set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| {
                format!(
                    "Dizin izinleri {:04o} olarak ayarlanamadı ({}): {e}",
                    mode,
                    path.display()
                )
            })?;
        let verified = dir_file
            .metadata()
            .map_err(|e| format!("Dizin izinleri doğrulanamadı ({}): {e}", path.display()))?;
        let actual_mode = verified.permissions().mode() & 0o7777;
        if actual_mode != mode {
            return Err(format!(
                "Dizin izinleri beklenen {:04o} değil ({actual_mode:04o}): {}",
                mode,
                path.display()
            ));
        }
    }
    Ok(())
}

/// Validates an existing directory for read-only inspection without creating or modifying permissions.
/// Returns `Ok(false)` when `path` does not exist.
pub(crate) fn validate_existing_dir_for_read_for_uid(
    path: &Path,
    expected_uid: u32,
) -> Result<bool, String> {
    let pre_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Dizin incelenemedi ({}): {e}", path.display())),
    };
    if pre_meta.file_type().is_symlink() {
        return Err(format!(
            "Güvensiz symlink dizin reddedildi: {}",
            path.display()
        ));
    }
    if !pre_meta.is_dir() {
        return Err(format!(
            "Dizin beklenirken dizin olmayan hedef bulundu: {}",
            path.display()
        ));
    }
    if pre_meta.uid() != expected_uid {
        return Err(format!(
            "Dizin sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            pre_meta.uid()
        ));
    }
    let dir_file = OpenOptions::new()
        .read(true)
        .custom_flags(O_DIRECTORY | O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("Dizin açılamadı ({}): {e}", path.display()))?;
    let fd_meta = dir_file
        .metadata()
        .map_err(|e| format!("Dizin metadata'sı okunamadı ({}): {e}", path.display()))?;
    if !fd_meta.is_dir()
        || fd_meta.uid() != expected_uid
        || fd_meta.dev() != pre_meta.dev()
        || fd_meta.ino() != pre_meta.ino()
    {
        return Err(format!("Dizin doğrulaması başarısız: {}", path.display()));
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_secure_file_for_uid(
    path: &Path,
    expected_uid: u32,
    mode: u32,
    read: bool,
    write: bool,
    append: bool,
    truncate: bool,
    create: bool,
) -> Result<File, String> {
    let pre_identity = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Güvensiz symlink dosya reddedildi: {}",
                    path.display()
                ));
            }
            if !meta.is_file() {
                return Err(format!(
                    "Düzenli dosya beklenirken özel dosya/dizin bulundu: {}",
                    path.display()
                ));
            }
            if meta.uid() != expected_uid {
                return Err(format!(
                    "Dosya sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
                    path.display(),
                    meta.uid()
                ));
            }
            Some((meta.dev(), meta.ino()))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !create {
                return Err(format!("Dosya bulunamadı: {}", path.display()));
            }
            None
        }
        Err(e) => {
            return Err(format!("Dosya incelenemedi ({}): {e}", path.display()));
        }
    };

    let mut opts = OpenOptions::new();
    opts.read(read)
        .write(write)
        .append(append)
        .create(create)
        .mode(mode)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK);
    let mut file = opts
        .open(path)
        .map_err(|e| format!("Dosya güvenli biçimde açılamadı ({}): {e}", path.display()))?;

    let fd_meta = file
        .metadata()
        .map_err(|e| format!("Açık dosya metadata'sı okunamadı ({}): {e}", path.display()))?;
    if !fd_meta.is_file() {
        return Err(format!(
            "Açılan hedef düzenli dosya değil: {}",
            path.display()
        ));
    }
    if fd_meta.uid() != expected_uid {
        return Err(format!(
            "Açılan dosya sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            fd_meta.uid()
        ));
    }
    if let Some((pre_dev, pre_ino)) = pre_identity {
        if fd_meta.dev() != pre_dev || fd_meta.ino() != pre_ino {
            return Err(format!(
                "Dosya kimliği açılış sırasında değişti (TOCTOU): {}",
                path.display()
            ));
        }
    }

    if (fd_meta.permissions().mode() & 0o7777) != mode {
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| {
                format!(
                    "Dosya izinleri {:04o} olarak ayarlanamadı ({}): {e}",
                    mode,
                    path.display()
                )
            })?;
        let verified = file
            .metadata()
            .map_err(|e| format!("Dosya izinleri doğrulanamadı ({}): {e}", path.display()))?;
        let actual_mode = verified.permissions().mode() & 0o7777;
        if actual_mode != mode {
            return Err(format!(
                "Dosya izinleri beklenen {:04o} değil ({actual_mode:04o}): {}",
                mode,
                path.display()
            ));
        }
    }

    if truncate {
        file.set_len(0)
            .map_err(|e| format!("Dosya sıfırlanamadı ({}): {e}", path.display()))?;
        file.seek(io::SeekFrom::Start(0))
            .map_err(|e| format!("Dosya konumu başa alınamadı ({}): {e}", path.display()))?;
    }

    Ok(file)
}

pub fn open_secure_append(path: &Path) -> Result<File, String> {
    open_secure_file_for_uid(path, current_euid(), 0o600, false, true, true, false, true)
}

pub fn open_secure_write_truncate(path: &Path) -> Result<File, String> {
    open_secure_file_for_uid(path, current_euid(), 0o600, false, true, false, true, true)
}

pub fn open_secure_lock_file(path: &Path) -> Result<File, String> {
    open_secure_file_for_uid(path, current_euid(), 0o600, true, true, false, false, true)
}

pub fn write_secure_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = open_secure_write_truncate(path)?;
    file.write_all(bytes)
        .and_then(|()| file.flush())
        .map_err(|e| format!("Dosyaya yazılamadı ({}): {e}", path.display()))
}

pub(crate) fn open_secure_read_for_uid(
    path: &Path,
    expected_uid: u32,
    required_mode: Option<u32>,
) -> Result<Option<File>, String> {
    let pre_meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Dosya incelenemedi ({}): {e}", path.display())),
    };
    if pre_meta.file_type().is_symlink() {
        return Err(format!(
            "Güvensiz symlink dosya reddedildi: {}",
            path.display()
        ));
    }
    if !pre_meta.is_file() {
        return Err(format!(
            "Düzenli dosya beklenirken özel dosya/dizin bulundu: {}",
            path.display()
        ));
    }
    if pre_meta.uid() != expected_uid {
        return Err(format!(
            "Dosya sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            pre_meta.uid()
        ));
    }

    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "Dosya güvenli biçimde açılamadı ({}): {e}",
                path.display()
            ));
        }
    };
    let fd_meta = file
        .metadata()
        .map_err(|e| format!("Açık dosya metadata'sı okunamadı ({}): {e}", path.display()))?;
    if !fd_meta.is_file() {
        return Err(format!(
            "Açılan hedef düzenli dosya değil: {}",
            path.display()
        ));
    }
    if fd_meta.uid() != expected_uid {
        return Err(format!(
            "Açılan dosya sahibi uyuşmuyor ({}: uid={}, beklenen={expected_uid})",
            path.display(),
            fd_meta.uid()
        ));
    }
    if fd_meta.dev() != pre_meta.dev() || fd_meta.ino() != pre_meta.ino() {
        return Err(format!(
            "Dosya kimliği açılış sırasında değişti (TOCTOU): {}",
            path.display()
        ));
    }
    if let Some(expected_mode) = required_mode {
        let actual_mode = fd_meta.permissions().mode() & 0o7777;
        if actual_mode != expected_mode {
            return Err(format!(
                "Dosya izinleri beklenen {:04o} değil ({actual_mode:04o}): {}",
                expected_mode,
                path.display()
            ));
        }
    }
    Ok(Some(file))
}

pub fn read_secure_to_string_if_exists(path: &Path) -> Result<Option<String>, String> {
    let Some(mut file) = open_secure_read_for_uid(path, current_euid(), None)? else {
        return Ok(None);
    };
    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .map_err(|e| format!("Dosya okunamadı ({}): {e}", path.display()))?;
    Ok(Some(contents))
}

pub fn remove_file_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn is_owned_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        !meta.file_type().is_symlink() && meta.is_file() && meta.uid() == current_euid()
    })
}

pub fn online_cpu_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
}

pub fn send_sigterm(pid: u32) {
    if let Ok(p) = i32::try_from(pid) {
        if p > 0 {
            unsafe {
                let _ = kill(p, SIGTERM_NUM);
            }
        }
    }
}

pub fn send_sigkill(pid: u32) {
    if let Ok(p) = i32::try_from(pid) {
        if p > 0 {
            unsafe {
                let _ = kill(p, SIGKILL_NUM);
            }
        }
    }
}

/// Duplicates `src_fd` to an intermediate fd >= 10 (to avoid colliding when
/// placing both fd 7 and fd 8) and returns the new fd.
pub fn dup_high_fd(src_fd: RawFd) -> io::Result<RawFd> {
    let new_fd = unsafe { fcntl(src_fd, F_DUPFD, 10) };
    if new_fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(new_fd)
    }
}

/// Moves `high_fd` onto exact `target_fd`, clears `FD_CLOEXEC`, and closes `high_fd`.
pub fn place_inheritable_fd(high_fd: RawFd, target_fd: RawFd) -> io::Result<()> {
    if unsafe { dup2(high_fd, target_fd) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if high_fd != target_fd {
        unsafe {
            let _ = close(high_fd);
        }
    }
    let flags = unsafe { fcntl(target_fd, F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if (flags & FD_CLOEXEC) != 0 && unsafe { fcntl(target_fd, F_SETFD, flags & !FD_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn unix_epoch_secs() -> u64 {
    let t = unsafe { time(std::ptr::null_mut()) };
    if t >= 0 {
        t as u64
    } else {
        0
    }
}

pub fn formatted_timestamp() -> String {
    unsafe {
        let mut now: isize = 0;
        time(&mut now);
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        if localtime_r(&now, &mut tm).is_null() {
            return format!("{now}");
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

pub fn formatted_utc_timestamp_compact() -> String {
    unsafe {
        let mut now: isize = 0;
        time(&mut now);
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        if gmtime_r(&now, &mut tm).is_null() {
            return format!("{now}");
        }
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}Z",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

pub fn openat_file(
    dirfd: RawFd,
    name: &std::ffi::OsStr,
    flags: i32,
    mode: u32,
) -> io::Result<File> {
    use std::os::unix::io::FromRawFd;
    let cstr = CString::new(name.as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let fd = unsafe { openat(dirfd, cstr.as_ptr().cast::<u8>(), flags, mode) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

pub fn mkdirat_dir(dirfd: RawFd, name: &std::ffi::OsStr, mode: u32) -> io::Result<()> {
    let cstr = CString::new(name.as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    if unsafe { mkdirat(dirfd, cstr.as_ptr().cast::<u8>(), mode) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn unlinkat_entry(dirfd: RawFd, name: &std::ffi::OsStr, flags: i32) -> io::Result<()> {
    let cstr = CString::new(name.as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    if unsafe { unlinkat(dirfd, cstr.as_ptr().cast::<u8>(), flags) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn fchmod_fd(fd: RawFd, mode: u32) -> io::Result<()> {
    if unsafe { fchmod(fd, mode) } != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Reads all non-`.`/`..` entry names from an already-opened directory fd without closing `dirfd`.
pub fn list_dir_entries_fd(dirfd: RawFd) -> io::Result<Vec<std::ffi::OsString>> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let dup_fd = unsafe { fcntl(dirfd, F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let dirp = unsafe { fdopendir(dup_fd) };
    if dirp.is_null() {
        let err = io::Error::last_os_error();
        close_fd(dup_fd);
        return Err(err);
    }
    let mut entries = Vec::new();
    loop {
        let ent = unsafe { readdir(dirp) };
        if ent.is_null() {
            break;
        }
        let name_ptr = unsafe { (*ent).d_name.as_ptr() };
        let cstr = unsafe { std::ffi::CStr::from_ptr(name_ptr.cast::<std::ffi::c_char>()) };
        let bytes = cstr.to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        entries.push(OsString::from_vec(bytes.to_vec()));
    }
    unsafe {
        let _ = closedir(dirp);
    }
    Ok(entries)
}

/// Writes a formatted line followed by `\n` and flushes `writer`, silently
/// swallowing `ErrorKind::BrokenPipe` (`EPIPE`) so closing the GUI launcher
/// pipe never panics `safebox-core` background threads or cleanup paths.
pub fn write_line_ignoring_epipe<W: Write>(
    mut writer: W,
    args: std::fmt::Arguments<'_>,
) -> io::Result<()> {
    match writer
        .write_fmt(args)
        .and_then(|()| writer.write_all(b"\n"))
        .and_then(|()| writer.flush())
    {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err),
    }
}

#[macro_export]
macro_rules! safe_println {
    () => {{
        let _ = $crate::sys::write_line_ignoring_epipe(
            ::std::io::stdout().lock(),
            ::std::format_args!(""),
        );
    }};
    ($($arg:tt)*) => {{
        let _ = $crate::sys::write_line_ignoring_epipe(
            ::std::io::stdout().lock(),
            ::std::format_args!($($arg)*),
        );
    }};
}

#[macro_export]
macro_rules! safe_eprintln {
    () => {{
        let _ = $crate::sys::write_line_ignoring_epipe(
            ::std::io::stderr().lock(),
            ::std::format_args!(""),
        );
    }};
    ($($arg:tt)*) => {{
        let _ = $crate::sys::write_line_ignoring_epipe(
            ::std::io::stderr().lock(),
            ::std::format_args!($($arg)*),
        );
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_nonzero_disk_space_for_temp_dir() {
        let free = available_disk_space_bytes(&std::env::temp_dir()).expect("statvfs succeeds");
        assert!(free > 0);
    }

    #[test]
    fn send_signal_ignores_zero_pid() {
        send_sigterm(0);
        send_sigkill(0);
    }

    #[test]
    fn secure_dir_enforces_0700_rejects_symlinks_wrong_owner_and_leaves_parent_untouched() {
        use std::os::unix::fs::symlink;

        let tmp =
            std::env::temp_dir().join(format!("safebox_core_sec_sys_dir_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let parent = tmp.join("parent_xdg");
        fs::create_dir_all(&parent).unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();

        let target = parent.join("safebox");
        ensure_secure_dir(&target).unwrap();
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().permissions().mode() & 0o7777,
            0o700
        );
        // Parent $XDG_RUNTIME_DIR permissions must remain untouched (0755)
        assert_eq!(
            fs::symlink_metadata(&parent).unwrap().permissions().mode() & 0o7777,
            0o755
        );

        // Pre-existing directory with permissive 0755 is tightened to 0700 without deleting contents
        let keep_file = target.join("keep.txt");
        fs::write(&keep_file, b"ok").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        ensure_secure_dir(&target).unwrap();
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().permissions().mode() & 0o7777,
            0o700
        );
        assert_eq!(fs::read(&keep_file).unwrap(), b"ok");

        // Wrong owner fails closed without altering mode
        let wrong_uid = current_euid().wrapping_add(1);
        let err_uid = ensure_secure_dir_for_uid(&target, wrong_uid, 0o700).unwrap_err();
        assert!(err_uid.contains("sahibi uyuşmuyor"), "err={err_uid}");
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().permissions().mode() & 0o7777,
            0o700
        );

        // Symlink directory is rejected
        let real_dir = tmp.join("real_dir");
        fs::create_dir_all(&real_dir).unwrap();
        let sym_dir = tmp.join("sym_dir");
        symlink(&real_dir, &sym_dir).unwrap();
        let err_sym = ensure_secure_dir(&sym_dir).unwrap_err();
        assert!(err_sym.contains("symlink"), "err={err_sym}");

        // Regular file at directory path is rejected
        let file_not_dir = tmp.join("regular_file");
        fs::write(&file_not_dir, b"x").unwrap();
        let err_file = ensure_secure_dir(&file_not_dir).unwrap_err();
        assert!(err_file.contains("dizin olmayan"), "err={err_file}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn secure_file_enforces_0600_rejects_symlinks_fifos_and_wrong_owner() {
        use std::os::unix::fs::symlink;

        let tmp =
            std::env::temp_dir().join(format!("safebox_core_sec_sys_file_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        // New file gets 0600
        let fpath = tmp.join("artifact.dat");
        write_secure_file(&fpath, b"hello").unwrap();
        assert_eq!(
            fs::symlink_metadata(&fpath).unwrap().permissions().mode() & 0o7777,
            0o600
        );

        // Pre-existing 0644 file is tightened to 0600 on open
        fs::set_permissions(&fpath, fs::Permissions::from_mode(0o644)).unwrap();
        write_secure_file(&fpath, b"updated").unwrap();
        assert_eq!(
            fs::symlink_metadata(&fpath).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        assert_eq!(fs::read(&fpath).unwrap(), b"updated");

        // Wrong owner fails BEFORE truncating or changing permissions
        fs::set_permissions(&fpath, fs::Permissions::from_mode(0o644)).unwrap();
        let wrong_uid = current_euid().wrapping_add(1);
        let err_uid =
            open_secure_file_for_uid(&fpath, wrong_uid, 0o600, false, true, false, true, true)
                .unwrap_err();
        assert!(err_uid.contains("sahibi uyuşmuyor"), "err={err_uid}");
        assert_eq!(fs::read(&fpath).unwrap(), b"updated");
        assert_eq!(
            fs::symlink_metadata(&fpath).unwrap().permissions().mode() & 0o7777,
            0o644
        );

        // Symlink target is rejected without touching target contents
        let target = tmp.join("victim.txt");
        fs::write(&target, b"preserve").unwrap();
        let sym = tmp.join("link.txt");
        symlink(&target, &sym).unwrap();
        assert!(write_secure_file(&sym, b"overwrite").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");

        // FIFO target is rejected without blocking
        let fifo = tmp.join("fifo.pipe");
        let st = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());
        assert!(write_secure_file(&fifo, b"nope").is_err());
        assert!(open_secure_read_for_uid(&fifo, current_euid(), None).is_err());

        // Secure read rejects wrong mode when required_mode is Some(0o600)
        assert!(open_secure_read_for_uid(&fpath, current_euid(), Some(0o600)).is_err());
        fs::set_permissions(&fpath, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            open_secure_read_for_uid(&fpath, current_euid(), Some(0o600))
                .unwrap()
                .is_some()
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn disable_core_dumps_zeroes_soft_and_hard_rlimit_core_in_child() {
        let pid = fork_process().expect("fork succeeds");
        if pid == 0 {
            if disable_core_dumps().is_err() {
                std::process::exit(2);
            }
            match get_core_dump_limit() {
                Ok((0, 0)) => std::process::exit(0),
                _ => std::process::exit(3),
            }
        }
        let code = wait_child_exit_code(pid).expect("waitpid succeeds");
        assert_eq!(code, 0, "expected child RLIMIT_CORE soft+hard == (0, 0)");
    }

    #[test]
    fn write_line_ignoring_epipe_swallows_broken_pipe_and_preserves_other_errors() {
        struct BrokenPipeWriter;
        impl Write for BrokenPipeWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed pipe"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed pipe"))
            }
        }

        struct PermDeniedWriter;
        impl Write for PermDeniedWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let mut ok_buf = Vec::new();
        write_line_ignoring_epipe(&mut ok_buf, format_args!("hello {}", 42)).unwrap();
        assert_eq!(ok_buf, b"hello 42\n");

        assert!(
            write_line_ignoring_epipe(BrokenPipeWriter, format_args!("dropped")).is_ok(),
            "BrokenPipe must not return Err or panic"
        );

        let err = write_line_ignoring_epipe(PermDeniedWriter, format_args!("fail")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }
}
