//! Mock /proc, /sys, and /etc identity files written on the host and
//! bind-mounted read-only into the sandbox container.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[cfg(test)]
use crate::config::DEFAULT_HOSTNAME;
use crate::config::{RuntimePaths, VERSION};
use crate::sys;

pub(crate) fn ensure_mock_dirs(paths: &RuntimePaths) -> Result<(), String> {
    sys::ensure_secure_dir(&paths.etc_mock_dir)?;
    sys::ensure_secure_dir(&paths.proc_mock_dir)?;
    sys::ensure_secure_dir(&paths.sys_mock_dir)?;
    sys::ensure_secure_dir(&paths.sys_mock_dir.join("devices"))?;
    sys::ensure_secure_dir(&paths.sys_mock_dir.join("devices/system"))?;
    sys::ensure_secure_dir(&paths.sys_mock_dir.join("devices/system/cpu"))?;
    Ok(())
}

pub fn generate_ephemeral_hostname() -> io::Result<String> {
    let id = generate_machine_id()?;
    Ok(format!("safebox-{}", &id[..8]))
}

// Canonical 114-byte RFC 8536 TZif2 binary for UTC (/usr/share/zoneinfo/UTC).
const UTC_TZIF2: &[u8] = &[
    84, 90, 105, 102, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 85, 84, 67, 0, 84, 90, 105, 102,
    50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 85, 84, 67, 0, 10, 85, 84, 67, 48, 10,
];

#[cfg(test)]
pub fn write_mock_environment(
    paths: &RuntimePaths,
    ram_gb: u32,
    effective_cores: usize,
) -> io::Result<()> {
    write_mock_environment_with_ram_mb(paths, ram_gb * 1024, effective_cores, DEFAULT_HOSTNAME)
}

pub fn write_mock_environment_with_ram_mb(
    paths: &RuntimePaths,
    ram_mb: u32,
    effective_cores: usize,
    guest_hostname: &str,
) -> io::Result<()> {
    if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "Desteklenmeyen mimari için sahte donanım bilgisi oluşturulmadı: {}",
                std::env::consts::ARCH
            ),
        ));
    }
    ensure_mock_dirs(paths).map_err(io::Error::other)?;

    let machine_id = generate_machine_id()?;
    sys::write_secure_file(
        &paths.etc_mock_dir.join("machine-id"),
        format!("{machine_id}\n").as_bytes(),
    )
    .map_err(io::Error::other)?;

    let os_release = format!(
        "NAME=\"SafeBox OS\"\n\
         VERSION=\"{VERSION} (Hardened Sandbox)\"\n\
         ID=safebox\n\
         ID_LIKE=debian\n\
         PRETTY_NAME=\"SafeBox Hardened Workspace\"\n"
    );
    sys::write_secure_file(
        &paths.etc_mock_dir.join("os-release"),
        os_release.as_bytes(),
    )
    .map_err(io::Error::other)?;

    sys::write_secure_file(
        &paths.etc_mock_dir.join("hostname"),
        format!("{guest_hostname}\n").as_bytes(),
    )
    .map_err(io::Error::other)?;

    let hosts = format!(
        "127.0.0.1\tlocalhost\n\
         127.0.0.1\t{guest_hostname}\n\
         ::1\tlocalhost ip6-localhost ip6-loopback\n"
    );
    sys::write_secure_file(&paths.etc_mock_dir.join("hosts"), hosts.as_bytes())
        .map_err(io::Error::other)?;
    let localtime_path = paths.etc_mock_dir.join("localtime");
    sys::write_secure_file(&localtime_path, UTC_TZIF2).map_err(io::Error::other)?;
    // Allow non-root UIDs inside Multi-UID namespaces to read /run/safebox/utc.tzif;
    // host isolation is preserved because etc_mock_dir itself is 0700.
    fs::set_permissions(&localtime_path, fs::Permissions::from_mode(0o644))?;
    sys::write_secure_file(&paths.etc_mock_dir.join("timezone"), b"UTC\n")
        .map_err(io::Error::other)?;

    let meminfo = build_meminfo_mb(ram_mb);
    sys::write_secure_file(&paths.proc_mock_dir.join("meminfo"), meminfo.as_bytes())
        .map_err(io::Error::other)?;

    let (cpuinfo, stat) = build_cpu_and_stat(effective_cores, sys::unix_epoch_secs());
    sys::write_secure_file(&paths.proc_mock_dir.join("cpuinfo"), cpuinfo.as_bytes())
        .map_err(io::Error::other)?;
    sys::write_secure_file(&paths.proc_mock_dir.join("stat"), stat.as_bytes())
        .map_err(io::Error::other)?;

    let max_core = effective_cores.saturating_sub(1);
    let cpu_range = format!("0-{max_core}\n");
    let online_path = paths.sys_mock_dir.join("devices/system/cpu/online");
    sys::write_secure_file(&online_path, cpu_range.as_bytes()).map_err(io::Error::other)?;
    let possible_path = paths.sys_mock_dir.join("devices/system/cpu/possible");
    sys::write_secure_file(&possible_path, cpu_range.as_bytes()).map_err(io::Error::other)?;
    Ok(())
}

fn generate_machine_id() -> io::Result<String> {
    if let Ok(raw) = fs::read_to_string("/proc/sys/kernel/random/uuid") {
        let mut stripped = String::with_capacity(32);
        for b in raw.trim().bytes() {
            if b != b'-' && b.is_ascii_hexdigit() {
                stripped.push((b as char).to_ascii_lowercase());
            }
        }
        if stripped.len() == 32 {
            return Ok(stripped);
        }
    }

    if let Ok(mut f) = File::open("/dev/urandom") {
        let mut buf = [0u8; 16];
        if f.read_exact(&mut buf).is_ok() {
            let mut hex = String::with_capacity(32);
            for b in buf {
                let _ = write!(hex, "{b:02x}");
            }
            return Ok(hex);
        }
    }

    let out = Command::new("dbus-uuidgen").output()?;
    if out.status.success() {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(s);
        }
    }

    Err(io::Error::other(
        "could not generate 32-char hex machine-id",
    ))
}

#[cfg(test)]
pub fn build_meminfo(ram_gb: u32) -> String {
    build_meminfo_mb(ram_gb.saturating_mul(1024))
}

pub fn build_meminfo_mb(ram_mb: u32) -> String {
    let total_kb = u64::from(ram_mb.max(256)) * 1024;
    let free_kb = total_kb * 80 / 100;
    let avail_kb = total_kb * 82 / 100;
    format!(
        "MemTotal:       {total_kb} kB\n\
         MemFree:        {free_kb} kB\n\
         MemAvailable:   {avail_kb} kB\n\
         Buffers:           32000 kB\n\
         Cached:           120000 kB\n\
         SwapCached:            0 kB\n\
         Active:           100000 kB\n\
         Inactive:          40000 kB\n\
         SwapTotal:             0 kB\n\
         SwapFree:              0 kB\n"
    )
}

pub fn build_cpu_and_stat(cpu_cores: usize, btime_epoch: u64) -> (String, String) {
    let arch = std::env::consts::ARCH;
    build_cpu_and_stat_for_arch(cpu_cores, btime_epoch, arch)
}

fn build_cpu_and_stat_for_arch(cpu_cores: usize, btime_epoch: u64, arch: &str) -> (String, String) {
    let cores = cpu_cores.max(1);
    let mut cpuinfo = String::new();
    let mut stat = String::from("cpu  2000 0 2000 20000 0 0 0 0 0 0\n");

    for i in 0..cores {
        match arch {
            "x86_64" => {
                let _ = write!(
                    cpuinfo,
                    "processor\t: {i}\n\
                     vendor_id\t: SafeBox\n\
                     cpu family\t: 6\n\
                     model_name\t: SafeBox Synthetic x86_64 Virtual Core\n\
                     stepping\t: 1\n\
                     cpu MHz\t\t: 2500.000\n\
                     cache size\t: 18432 KB\n\
                     physical id\t: 0\n\
                     siblings\t: {cores}\n\
                     core id\t\t: {i}\n\
                     cpu cores\t: {cores}\n\
                     flags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 ht syscall nx lm constant_tsc rep_good nopl xtopology cpuid pni pclmulqdq ssse3 fma cx16 sse4_1 sse4_2 movbe popcnt aes xsave avx f16c rdrand hypervisor\n\n"
                );
            }
            "aarch64" => {
                let _ = write!(
                    cpuinfo,
                    "processor\t: {i}\n\
                     BogoMIPS\t: 100.00\n\
                     Features\t: fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop sha3 sm3 sm4\n\
                     CPU implementer\t: 0x41\n\
                     CPU architecture\t: 8\n\
                     CPU variant\t: 0x0\n\
                     CPU part\t: 0xd0c\n\
                     CPU revision\t: 1\n\
                     model name\t: SafeBox Isolated ARM64 Virtual Core\n\n"
                );
            }
            unsupported => {
                let _ = writeln!(cpuinfo, "unsupported architecture\t: {unsupported}");
            }
        }
        let _ = writeln!(stat, "cpu{i} 1000 0 1000 10000 0 0 0 0 0 0");
    }

    let _ = writeln!(stat, "btime {btime_epoch}");
    stat.push_str("processes 1000\nprocs_running 1\nprocs_blocked 0\n");
    (cpuinfo, stat)
}

#[cfg(test)]
fn parse_cpu_list_count(list: &str) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    let mut count = 0usize;
    for part in list.split(',') {
        let part = part.trim();
        if let Some((start, end)) = part.split_once('-') {
            let a = start.parse::<usize>().ok()?;
            let b = end.parse::<usize>().ok()?;
            if b < a {
                return None;
            }
            count += b - a + 1;
        } else {
            let _ = part.parse::<usize>().ok()?;
            count += 1;
        }
    }
    Some(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_and_cpu_mock_format() {
        let mem = build_meminfo(4);
        assert!(mem.contains("MemTotal:       4194304 kB\n"));
        assert!(mem.contains("SwapTotal:             0 kB\n"));
        assert!(mem.contains("MemAvailable:   3439329 kB\n"));

        let (cpuinfo, stat) = build_cpu_and_stat(2, 1700000000);
        assert_eq!(cpuinfo.matches("processor\t:").count(), 2);
        assert!(stat.contains("cpu0 "));
        assert!(stat.contains("cpu1 "));
        assert!(stat.contains("btime 1700000000\n"));
    }

    #[test]
    fn cpu_online_parser_handles_ranges() {
        assert_eq!(parse_cpu_list_count("0"), Some(1));
        assert_eq!(parse_cpu_list_count("0-7"), Some(8));
        assert_eq!(parse_cpu_list_count("0-1,4-5"), Some(4));
    }

    #[test]
    fn cpu_mock_is_architecture_specific() {
        let (x86_info, x86_stat) = build_cpu_and_stat_for_arch(2, 1700000000, "x86_64");
        assert!(x86_info.contains("SafeBox Synthetic x86_64"));
        assert!(x86_info.contains("vendor_id\t: SafeBox"));
        assert!(!x86_info.contains("GenuineIntel"));
        assert!(!x86_info.contains("CPU implementer"));
        assert_eq!(
            x86_stat
                .lines()
                .filter(|line| line.starts_with("cpu"))
                .count(),
            3
        );

        let (arm_info, arm_stat) = build_cpu_and_stat_for_arch(2, 1700000000, "aarch64");
        assert!(arm_info.contains("CPU implementer"));
        assert!(!arm_info.contains("GenuineIntel"));
        assert_eq!(
            arm_stat
                .lines()
                .filter(|line| line.starts_with("cpu"))
                .count(),
            3
        );
    }

    #[test]
    fn mock_environment_enforces_0700_dirs_0600_files_and_rejects_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp =
            std::env::temp_dir().join(format!("safebox_core_sec_mock_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        write_mock_environment(&paths, 4, 2).unwrap();
        for dir in [
            &paths.etc_mock_dir,
            &paths.proc_mock_dir,
            &paths.sys_mock_dir,
            &paths.sys_mock_dir.join("devices/system/cpu"),
        ] {
            assert_eq!(
                fs::symlink_metadata(dir).unwrap().permissions().mode() & 0o7777,
                0o700
            );
        }
        for file in [
            paths.etc_mock_dir.join("machine-id"),
            paths.etc_mock_dir.join("os-release"),
            paths.proc_mock_dir.join("meminfo"),
            paths.proc_mock_dir.join("cpuinfo"),
            paths.proc_mock_dir.join("stat"),
            paths.sys_mock_dir.join("devices/system/cpu/online"),
            paths.sys_mock_dir.join("devices/system/cpu/possible"),
        ] {
            assert_eq!(
                fs::symlink_metadata(&file).unwrap().permissions().mode() & 0o7777,
                0o600
            );
        }

        assert_eq!(
            fs::symlink_metadata(paths.etc_mock_dir.join("localtime"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o644
        );
        // Symlinked mock dir or mock file fails closed
        let victim = tmp.join("victim.txt");
        fs::write(&victim, b"preserve").unwrap();
        let meminfo = paths.proc_mock_dir.join("meminfo");
        fs::remove_file(&meminfo).unwrap();
        symlink(&victim, &meminfo).unwrap();
        assert!(write_mock_environment(&paths, 4, 2).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"preserve");

        fs::remove_dir_all(&paths.etc_mock_dir).unwrap();
        let real_dir = tmp.join("real_dir");
        fs::create_dir_all(&real_dir).unwrap();
        symlink(&real_dir, &paths.etc_mock_dir).unwrap();
        assert!(write_mock_environment(&paths, 4, 2).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn machine_id_is_32_hex_chars_without_subprocess_failure() {
        let id = generate_machine_id().expect("machine-id generation succeeds");
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
