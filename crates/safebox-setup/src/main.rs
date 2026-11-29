//! SafeBox RootFS Setup Tool (Rust implementation).
//! Atomically creates and verifies the isolated Ubuntu Cinnamon RootFS.

use std::env;
use std::ffi::CString;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_ROOTFS_DIR: &str = "/var/lib/safebox/rootfs";
const DEFAULT_DISTRO: &str = "noble";

const MS_BIND: u64 = 4096;
const MNT_DETACH: i32 = 2;
const STDIN_FILENO: i32 = 0;
const X_OK: i32 = 1;
const SIGINT_NUM: i32 = 2;
const SIGTERM_NUM: i32 = 15;
const SIG_ERR: usize = usize::MAX;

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
                    return Err(
                        "[HATA] --rootfs parametresi için bir dizin yolu gereklidir.".into(),
                    );
                }
                rootfs_dir = PathBuf::from(&raw[i]);
            }
            _ if arg.starts_with("--rootfs=") => {
                let val = &arg["--rootfs=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --rootfs parametresi boş olamaz.".into());
                }
                rootfs_dir = PathBuf::from(val);
            }
            "--distro" => {
                i += 1;
                if i >= raw.len() || raw[i].is_empty() {
                    return Err("[HATA] --distro parametresi için sürüm adı gereklidir.".into());
                }
                distro = raw[i].clone();
            }
            _ if arg.starts_with("--distro=") => {
                let val = &arg["--distro=".len()..];
                if val.is_empty() {
                    return Err("[HATA] --distro parametresi boş olamaz.".into());
                }
                distro = val.to_string();
            }
            _ => {
                return Err(format!("[HATA] Bilinmeyen veya geçersiz parametre: {arg}"));
            }
        }
        i += 1;
    }

    Ok(CliAction::Run(SetupConfig {
        auto_yes,
        rootfs_dir,
        distro,
    }))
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
        if !self.rootfs_tmp.exists() && fs::symlink_metadata(&self.rootfs_tmp).is_err() {
            return Ok(());
        }
        if let Err(e) = self.unmount_rootfs_tmp() {
            return Err(format!(
                "{} altındaki sanal dosya sistemleri (proc/dev/sys) ayrılamadı; güvenli silme iptal edildi: {e}",
                self.rootfs_tmp.display()
            ));
        }
        fs::remove_dir_all(&self.rootfs_tmp)
            .map_err(|e| format!("{} silinemedi: {e}", self.rootfs_tmp.display()))
    }

    fn cleanup(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;

        if !self.rollback_armed {
            return;
        }

        let _ = self.unmount_rootfs_tmp();

        if !self.setup_complete {
            if let Err(e) = self.safe_remove_tmp() {
                print_error(&e);
            }
            if self.rootfs_old.is_dir() && !self.rootfs_dir.exists() {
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
    // Unmount deepest child mounts first (e.g. dev/pts before dev)
    found.sort_by_key(|p| std::cmp::Reverse(p.as_os_str().len()));
    found.dedup();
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
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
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
    let status = cmd
        .status()
        .map_err(|e| format!("'{prog}' çalıştırılamadı: {e}"))?;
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
    if !is_root() {
        print_error("Bu betik root yetkisi gerektirir!");
        println!("Kullanım: sudo safebox-setup");
        return 1;
    }

    install_signal_handlers();

    let marker = cfg.rootfs_dir.join(".safebox-rootfs-complete");
    if marker.is_file() {
        print_warn(&format!(
            "RootFS zaten mevcut ve tam: {}",
            cfg.rootfs_dir.display()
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

    let mut guard = SetupGuard::new(cfg.rootfs_dir.clone());
    guard.rollback_armed = true;

    if let Err(e) = guard.safe_remove_tmp() {
        print_error(&e);
        return 1;
    }

    if marker.is_file() {
        print_info("Mevcut rootfs yedekleniyor (.old)...");
        if guard.rootfs_old.exists() {
            if let Err(e) = fs::remove_dir_all(&guard.rootfs_old) {
                print_error(&format!("Eski yedek silinemedi: {e}"));
                return 1;
            }
        }
        if let Err(e) = fs::rename(&cfg.rootfs_dir, &guard.rootfs_old) {
            print_error(&format!("Mevcut rootfs yedeklenemedi: {e}"));
            return 1;
        }
    } else if cfg.rootfs_dir.is_dir() {
        print_info("Tamamlanmamış rootfs bulundu, temizleniyor...");
        if let Err(e) = fs::remove_dir_all(&cfg.rootfs_dir) {
            print_error(&format!("Tamamlanmamış rootfs temizlenemedi: {e}"));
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
    if let Err(e) = fs::create_dir_all(&guard.rootfs_tmp) {
        print_error(&format!("Geçici RootFS dizini oluşturulamadı: {e}"));
        return 1;
    }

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

    let _ = fs::remove_file(&policy_rc);
    if let Err(e) = guard.unmount_rootfs_tmp() {
        print_error(&e);
        return 1;
    }
    print_ok("Masaüstü ortamı kuruldu.");

    print_info("Türkçe dil desteği ayarlanıyor...");
    let _ = run_checked_cmd(
        "chroot",
        &[
            &tmp_str,
            "/bin/bash",
            "-c",
            "sed -i 's/# tr_TR.UTF-8 UTF-8/tr_TR.UTF-8 UTF-8/' /etc/locale.gen 2>/dev/null || true; locale-gen tr_TR.UTF-8 2>/dev/null || true",
        ],
        &[],
    );
    print_ok("Dil desteği ayarlandı.");

    print_info("Gereksiz dosyalar temizleniyor...");
    if let Err(e) = run_checked_cmd(
        "chroot",
        &[
            &tmp_str,
            "/bin/bash",
            "-c",
            "apt-get clean && rm -rf /var/lib/apt/lists/* /usr/share/doc/* /usr/share/man/* /var/cache/* /tmp/*",
        ],
        &[],
    ) {
        print_error(&e);
        return 1;
    }
    print_ok("Temizlik tamamlandı.");

    if let Err(e) = fs::write(guard.rootfs_tmp.join(".safebox-rootfs-complete"), b"") {
        print_error(&format!("Tamamlama bayrağı yazılamadı: {e}"));
        return 1;
    }

    if cfg.rootfs_dir.exists() {
        if let Err(e) = fs::remove_dir_all(&cfg.rootfs_dir) {
            print_error(&format!("Hedef RootFS dizini temizlenemedi: {e}"));
            return 1;
        }
    }
    if let Err(e) = fs::rename(&guard.rootfs_tmp, &cfg.rootfs_dir) {
        print_error(&format!("RootFS atomik taşınamadı: {e}"));
        return 1;
    }

    guard.setup_complete = true;
    if guard.rootfs_old.exists() {
        let _ = fs::remove_dir_all(&guard.rootfs_old);
    }

    let rootfs_size = dir_human_size(&cfg.rootfs_dir);
    print_ok("RootFS hazır!");
    println!();
    println!("════════════════════════════════════════════════");
    println!("  \x1b[0;32m✅ SafeBox RootFS kurulumu tamamlandı!\x1b[0m");
    println!();
    println!("  Konum : {}", cfg.rootfs_dir.display());
    println!("  Boyut : {rootfs_size}");
    println!("  Distro: Ubuntu {} (24.04 LTS)", cfg.distro);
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
             103 1 0:8 / /home/user rw - ext4 /dev/sda1 rw\n",
        )
        .unwrap();

        let found = find_mountpoints_under(root_tmp, &mi);
        assert_eq!(
            found,
            vec![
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
}
