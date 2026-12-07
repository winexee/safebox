//! Minimal POSIX / Linux syscall helpers linked directly against libc
//! so safebox-core builds completely offline with zero external crates.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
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
const FD_CLOEXEC: i32 = 1;
const SIGINT_NUM: i32 = 2;
const SIGKILL_NUM: i32 = 9;
const SIGTERM_NUM: i32 = 15;
const SIG_ERR: usize = usize::MAX;
pub const O_NONBLOCK: i32 = 0o4000;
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

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
    fn access(pathname: *const u8, mode: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn getuid() -> u32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn signal(signum: i32, handler: usize) -> usize;
    fn time(tloc: *mut isize) -> isize;
    fn localtime_r(timep: *const isize, result: *mut Tm) -> *mut Tm;
    #[cfg(target_pointer_width = "64")]
    fn statvfs(path: *const u8, buf: *mut Statvfs) -> i32;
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
    match std::fs::metadata(path) {
        Ok(meta) => meta.file_type().is_socket(),
        Err(_) => false,
    }
}

pub fn current_uid() -> u32 {
    unsafe { getuid() }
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
}
