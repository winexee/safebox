//! Sandbox runtime lifecycle, Xephyr/bwrap execution, watchdog monitor, and emergency stop.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{
    find_in_path, validate_rootfs, RuntimePaths, SandboxConfig, SandboxMode, VERSION,
};
use crate::import_file::{clear_import_files, stage_import_file};
use crate::mock;
use crate::mounts::{build_bwrap_args, resolve_cpu_affinity};
use crate::seccomp;
use crate::sys;
use crate::telemetry::{
    extract_json_string, extract_json_u32, extract_json_u64, file_age_secs,
    process_in_safebox_scope_at, read_proc_starttime, verify_target_identity, write_state_json,
    WATCHDOG_DESKTOP_STALE_SECS,
};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const DESKTOP_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_SIGTERM_WAIT: Duration = Duration::from_secs(3);
const STOP_SIGKILL_WAIT: Duration = Duration::from_secs(1);
const STOP_LOCK_WAIT: Duration = Duration::from_secs(5);

pub(crate) struct EngineLog {
    file: File,
}

impl EngineLog {
    pub(crate) fn open_append(path: &Path) -> Option<Self> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(|file| Self { file })
    }

    fn open_truncate(path: &Path) -> Option<Self> {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .ok()
            .map(|file| Self { file })
    }

    pub(crate) fn line(&mut self, msg: &str) {
        if is_error_message(msg) {
            eprintln!("{msg}");
        }
        let _ = writeln!(self.file, "{msg}");
        let _ = self.file.flush();
    }

    fn try_clone_file(&self) -> Option<File> {
        self.file.try_clone().ok()
    }
}

fn is_error_message(msg: &str) -> bool {
    msg.starts_with("[HATA]") || msg.starts_with("[ERROR]")
}

pub(crate) fn log_early_error(path: &Path, msg: &str) {
    if let Some(mut log) = EngineLog::open_append(path) {
        log.line(msg);
        if !is_error_message(msg) {
            eprintln!("{msg}");
        }
    } else {
        eprintln!("{msg}");
    }
}

fn forward_stderr<R>(
    stderr: R,
    component: &'static str,
    log_file: Option<File>,
) -> thread::JoinHandle<()>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut log_file = log_file;
        for line in BufReader::new(stderr).lines() {
            let diagnostic = match line {
                Ok(line) => format!("[ERROR] {component}: {line}"),
                Err(error) => {
                    eprintln!("[ERROR] {component} stderr could not be read: {error}");
                    break;
                }
            };
            eprintln!("{diagnostic}");
            if let Some(file) = log_file.as_mut() {
                let _ = writeln!(file, "{diagnostic}");
                let _ = file.flush();
            }
        }
    })
}

pub(crate) struct RuntimeGuard {
    paths: RuntimePaths,
    xephyr: Option<Child>,
    xephyr_pid: Option<u32>,
    target_disp: Option<String>,
    xephyr_stderr_reader: Option<thread::JoinHandle<()>>,
    pub(crate) session_started: bool,
    cleaned_up: bool,
    log: Option<EngineLog>,
}

impl RuntimeGuard {
    pub(crate) fn new(paths: RuntimePaths) -> Self {
        Self {
            paths,
            xephyr: None,
            xephyr_pid: None,
            target_disp: None,
            xephyr_stderr_reader: None,
            session_started: false,
            cleaned_up: false,
            log: None,
        }
    }

    fn log_line(&mut self, msg: &str) {
        if let Some(log) = &mut self.log {
            log.line(msg);
        } else if let Some(mut fallback) = EngineLog::open_append(&self.paths.engine_log) {
            fallback.line(msg);
        } else if is_error_message(msg) {
            eprintln!("{msg}");
        }
    }

    pub(crate) fn cleanup(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;

        if self.session_started {
            self.log_line("[BİLGİ] Oturum kapatılıyor...");
            stop_user_scope();
        }

        let xephyr_pid = self.xephyr_pid;
        if let Some(mut child) = self.xephyr.take() {
            let pid = child.id();
            if !matches!(child.try_wait(), Ok(Some(_))) {
                sys::send_sigterm(pid);
                let deadline = Instant::now() + Duration::from_millis(200);
                let mut exited = false;
                while Instant::now() < deadline {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        exited = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                if !exited {
                    sys::send_sigkill(pid);
                    let _ = child.wait();
                }
            }
        }
        if let Some(reader) = self.xephyr_stderr_reader.take() {
            let _ = reader.join();
        }

        if let (Some(disp), Some(pid)) = (&self.target_disp, xephyr_pid) {
            let num = disp.strip_prefix(':').unwrap_or(disp);
            remove_display_files_if_owned(
                &PathBuf::from(format!("/tmp/.X{num}-lock")),
                &PathBuf::from(format!("/tmp/.X11-unix/X{num}")),
                pid,
            );
        }

        if self.session_started {
            cleanup_runtime_artifacts(&self.paths);
            let ts = sys::formatted_timestamp();
            self.log_line(&format!("=== [{ts}] Oturum Kapatıldı ==="));
        }
    }
}

fn cleanup_runtime_artifacts(paths: &RuntimePaths) {
    let state = fs::read_to_string(&paths.state_json).unwrap_or_default();
    if let (Some(disp), Some(pid)) = (
        extract_json_string(&state, "display"),
        extract_json_u32(&state, "xephyr_pid"),
    ) {
        let num = disp.strip_prefix(':').unwrap_or(&disp);
        remove_display_files_if_owned(
            &PathBuf::from(format!("/tmp/.X{num}-lock")),
            &PathBuf::from(format!("/tmp/.X11-unix/X{num}")),
            pid,
        );
    }
    for artifact in [
        &paths.pid_file,
        &paths.bwrap_json,
        &paths.state_json,
        &paths.seccomp_bpf,
        &paths.xephyr_closed_flag,
        &paths.engine_heartbeat,
        &paths.desktop_heartbeat,
        &paths.imported_file,
        &paths.imported_file_tmp,
    ] {
        let _ = fs::remove_file(artifact);
    }
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn stop_user_scope() {
    let _ = Command::new("systemctl")
        .args(["--user", "stop", "safebox-app.scope"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("systemctl")
        .args(["--user", "reset-failed", "safebox-app.scope"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(crate) fn ensure_runtime_dirs(paths: &RuntimePaths) -> std::io::Result<()> {
    fs::create_dir_all(&paths.log_dir)?;
    fs::create_dir_all(&paths.proc_mock_dir)?;
    fs::create_dir_all(paths.sys_mock_dir.join("devices/system/cpu"))?;
    fs::create_dir_all(&paths.etc_mock_dir)?;
    fs::create_dir_all(&paths.runtime_dir)?;
    let _ = fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700));
    Ok(())
}

pub(crate) fn exec_bwrap_bridge(
    bwrap_json: &Path,
    seccomp_bpf: Option<&Path>,
    cmd: &[String],
) -> i32 {
    let json_file = match OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(bwrap_json)
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!(
                "[HATA] bwrap json dosyası açılamadı ({}): {e}",
                bwrap_json.display()
            );
            return 1;
        }
    };

    let high_json = match sys::dup_high_fd(json_file.as_raw_fd()) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("[HATA] FD 8 çoğaltılamadı: {e}");
            return 1;
        }
    };
    drop(json_file);

    let high_seccomp = if let Some(bpf_path) = seccomp_bpf {
        let bpf_file = match File::open(bpf_path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!(
                    "[HATA] Seccomp BPF dosyası açılamadı ({}): {e}",
                    bpf_path.display()
                );
                return 1;
            }
        };
        let fd = match sys::dup_high_fd(bpf_file.as_raw_fd()) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("[HATA] FD 7 çoğaltılamadı: {e}");
                return 1;
            }
        };
        drop(bpf_file);
        Some(fd)
    } else {
        None
    };

    if let Err(e) = sys::place_inheritable_fd(high_json, 8) {
        eprintln!("[HATA] FD 8 yerleştirilemedi: {e}");
        return 1;
    }
    if let Some(fd) = high_seccomp {
        if let Err(e) = sys::place_inheritable_fd(fd, 7) {
            eprintln!("[HATA] FD 7 yerleştirilemedi: {e}");
            return 1;
        }
    }

    let executable = find_in_path(&cmd[0]).unwrap_or_else(|| PathBuf::from(&cmd[0]));
    let err = Command::new(&executable).args(&cmd[1..]).exec();
    eprintln!("[HATA] '{}' çalıştırılamadı: {err}", executable.display());
    1
}

fn find_free_display() -> Option<String> {
    for d in 10..=99 {
        let unix_sock = PathBuf::from(format!("/tmp/.X11-unix/X{d}"));
        let lock = PathBuf::from(format!("/tmp/.X{d}-lock"));
        if fs::symlink_metadata(&unix_sock).is_err() && fs::symlink_metadata(&lock).is_err() {
            return Some(format!(":{d}"));
        }
    }
    None
}

fn remove_display_files_if_owned(lock_path: &Path, socket_path: &Path, pid: u32) {
    let lock_pid = fs::read_to_string(lock_path)
        .ok()
        .and_then(|contents| contents.lines().next()?.trim().parse::<u32>().ok());
    if lock_pid != Some(pid) {
        return;
    }

    let _ = fs::remove_file(lock_path);
    let _ = fs::remove_file(socket_path);
}

fn launch_and_wait_xephyr(guard: &mut RuntimeGuard, disp: &str, resolution: &str) -> bool {
    guard.log_line(&format!("[BİLGİ] Xephyr başlatılıyor: {disp}"));

    let Some(xephyr_bin) = find_in_path("Xephyr") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: Xephyr");
        return false;
    };
    let mut cmd = Command::new(xephyr_bin);
    cmd.args([
        disp,
        "-nolisten",
        "tcp",
        "-screen",
        resolution,
        "-title",
        &format!("SafeBox Secure Workspace ({disp})"),
        "-extension",
        "MIT-SHM",
    ]);

    if let Some(log_file) = guard.log.as_ref().and_then(EngineLog::try_clone_file) {
        cmd.stdout(Stdio::from(log_file));
    }
    cmd.stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            guard.log_line(&format!("[HATA] Xephyr başlatılamadı: {e}"));
            return false;
        }
    };
    guard.xephyr_pid = Some(child.id());
    if let Some(stderr) = child.stderr.take() {
        let log_file = guard.log.as_ref().and_then(EngineLog::try_clone_file);
        guard.xephyr_stderr_reader = Some(forward_stderr(stderr, "Xephyr", log_file));
    }

    let xlsclients = find_in_path("xlsclients");
    let num = disp.strip_prefix(':').unwrap_or(disp);
    let sock_path = PathBuf::from(format!("/tmp/.X11-unix/X{num}"));
    let mut ready = false;

    for i in 1..=100 {
        if let Some(sig) = sys::take_received_signal() {
            guard.log_line(&format!(
                "[BİLGİ] Xephyr başlatılırken kesinti sinyali ({sig}) alındı."
            ));
            let _ = child.kill();
            let _ = child.wait();
            guard.xephyr = None;
            return false;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                guard.log_line(&format!(
                    "[HATA] Xephyr {disp} ekranı için soket hazır olmadan kapandı (durum: {status})."
                ));
                guard.xephyr = None;
                return false;
            }
            Err(error) => {
                guard.log_line(&format!("[HATA] Xephyr {disp} ekranı izlenemedi: {error}"));
                let _ = child.kill();
                let _ = child.wait();
                guard.xephyr = None;
                return false;
            }
            Ok(None) => {}
        }
        if fs::symlink_metadata(&sock_path).is_ok() {
            if let Some(xlsclients) = &xlsclients {
                let probe = Command::new(xlsclients)
                    .env_remove("XAUTHORITY")
                    .env("DISPLAY", disp)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if matches!(probe, Ok(s) if s.success()) {
                    ready = true;
                    guard.log_line(&format!("[BİLGİ] Xephyr hazır (Deneme: {i})"));
                    break;
                }
            } else if i >= 5 {
                ready = true;
                guard.log_line(&format!("[BİLGİ] Xephyr soketi hazır (Deneme: {i})"));
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }

    guard.xephyr = Some(child);
    if !ready {
        guard.log_line(&format!(
            "[HATA] Xephyr {disp} için {} soketi zaman aşımında oluşturulmadı.",
            sock_path.display()
        ));
    }
    ready
}

fn validate_share_and_etc(guard: &mut RuntimeGuard, share_dir: &Path) -> Result<(), i32> {
    let required_entries = [
        "guest-init",
        "safebox-guest-blocker",
        "guest-etc",
        "guest-apps",
    ];
    for entry in required_entries {
        let p = share_dir.join(entry);
        if !p.exists() {
            guard.log_line(&format!(
                "[HATA] Gerekli dosya/dizin bulunamadı: {}",
                p.display()
            ));
            guard.log_line(
                "[UYARI] SafeBox düzgün yüklenmemiş olabilir. Lütfen paketi yeniden kurun.",
            );
            return Err(sys::EXIT_MISSING_SHARE_FILE);
        }
    }

    let guest_etc_files = [
        "passwd",
        "group",
        "shadow",
        "nsswitch.conf",
        "hostname",
        "hosts",
    ];
    for file in guest_etc_files {
        let p = share_dir.join("guest-etc").join(file);
        if !p.is_file() {
            guard.log_line(&format!("[HATA] {} bulunamadı!", p.display()));
            return Err(sys::EXIT_MISSING_GUEST_ETC);
        }
    }
    Ok(())
}

pub(crate) fn run_engine(cfg: SandboxConfig) -> i32 {
    let paths = RuntimePaths::from_env();
    if let Err(e) = ensure_runtime_dirs(&paths) {
        eprintln!("[HATA] Çalışma dizinleri oluşturulamadı: {e}");
        return 1;
    }

    if cfg.mode == SandboxMode::Rootfs && !validate_rootfs(&cfg.rootfs) {
        log_early_error(
            &paths.engine_log,
            &format!(
                "[HATA] RootFS eksik, bozuk veya temel bileşenler eksik: {}",
                cfg.rootfs.display()
            ),
        );
        return sys::EXIT_MISSING_ROOTFS;
    }

    let lock_file = match OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&paths.lock_file)
    {
        Ok(f) => f,
        Err(e) => {
            log_early_error(
                &paths.engine_log,
                &format!("[HATA] Kilit dosyası açılamadı: {e}"),
            );
            return 1;
        }
    };

    match sys::try_flock_exclusive(&lock_file) {
        Ok(true) => {}
        Ok(false) => {
            log_early_error(
                &paths.engine_log,
                "[HATA] SafeBox zaten çalışıyor. Aynı anda birden fazla oturum açılamaz.",
            );
            return sys::EXIT_ALREADY_RUNNING;
        }
        Err(e) => {
            log_early_error(&paths.engine_log, &format!("[HATA] Kilit alınamadı: {e}"));
            return 1;
        }
    }

    stop_user_scope();
    let _ = fs::remove_file(&paths.bwrap_json);
    let _ = fs::remove_file(&paths.state_json);
    let _ = fs::remove_file(&paths.seccomp_bpf);
    let _ = fs::remove_file(&paths.xephyr_closed_flag);

    let mut guard = RuntimeGuard::new(paths.clone());
    guard.session_started = true;
    let _ = fs::write(&paths.pid_file, format!("{}\n", process::id()));

    guard.log = EngineLog::open_truncate(&paths.engine_log);
    let ts = sys::formatted_timestamp();
    guard.log_line(&format!(
        "=== [{ts}] SafeBox Engine v{VERSION} Başlatılıyor ==="
    ));

    if let Err(error) = clear_import_files(&paths) {
        guard.log_line(&format!(
            "[HATA] Önceki dosya aktarım kopyası temizlenemedi: {error}"
        ));
        return 1;
    }
    if let Some(import_file) = cfg.import_file.as_deref() {
        match stage_import_file(import_file, &paths) {
            Ok(_) => guard.log_line(&format!(
                "[BİLGİ] Dosya salt okunur ve geçici olarak aktarıldı: {}",
                import_file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )),
            Err(error) => {
                guard.log_line(&format!("[HATA] Dosya aktarımı başarısız: {error}"));
                return 1;
            }
        }
    }

    if let Err(e) = sys::install_signal_handlers() {
        guard.log_line(&format!("[UYARI] Sinyal işleyici kurulamadı: {e}"));
    }

    if let Err(code) = validate_share_and_etc(&mut guard, &cfg.share_dir) {
        return code;
    }

    for req_bin in ["Xephyr", "bwrap"] {
        if find_in_path(req_bin).is_none() {
            guard.log_line(&format!(
                "[HATA] Gerekli sistem aracı bulunamadı: {req_bin}"
            ));
            return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
        }
    }

    let Some(taskset_bin) = find_in_path("taskset") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: taskset");
        return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
    };
    let Some(systemd_run_bin) = find_in_path("systemd-run") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: systemd-run");
        guard.log_line("[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi.");
        return sys::EXIT_CGROUP_POLICY_FAILED;
    };

    let (effective_cores, cpu_affinity) = resolve_cpu_affinity(
        Path::new("/proc/self/status"),
        cfg.cpu_cores,
        sys::online_cpu_count(),
    );

    if let Err(e) = mock::write_mock_environment(&paths, cfg.ram_gb, effective_cores) {
        guard.log_line(&format!("[HATA] Mock ortam dosyaları yazılamadı: {e}"));
        return 1;
    }

    let Some(disp) = find_free_display() else {
        guard.log_line("[HATA] Boş X11 ekranı bulunamadı!");
        return sys::EXIT_NO_DISPLAY;
    };
    guard.target_disp = Some(disp.clone());

    if cfg.seccomp {
        match seccomp::write_current_arch_bpf(&paths.seccomp_bpf) {
            Ok(()) => guard.log_line("[BİLGİ] Seccomp BPF filtresi etkinleştirildi."),
            Err(e) => {
                guard.log_line(&format!("[HATA] Seccomp BPF filtresi oluşturulamadı: {e}"));
                return sys::EXIT_SECCOMP_FAILED;
            }
        }
    } else {
        guard.log_line("[UYARI] Seccomp BPF filtresi kullanıcı tercihiyle devre dışı bırakıldı.");
    }

    let bwrap_args = match build_bwrap_args(&cfg, &paths, &disp, &mut guard.log) {
        Ok(args) => args,
        Err(error) => {
            guard.log_line(&format!(
                "[HATA] Sandbox mount layout oluşturulamadı: {error}"
            ));
            return 1;
        }
    };

    let self_exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            guard.log_line(&format!("[HATA] Yürütülebilir dosya yolu alınamadı: {e}"));
            return 1;
        }
    };

    if !launch_and_wait_xephyr(&mut guard, &disp, &cfg.resolution) {
        return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
    }

    let cpu_quota_val = effective_cores * 100;

    guard.log_line(&format!(
        "[BİLGİ] CPU affinity: {cpu_affinity} ({effective_cores} çekirdek)"
    ));
    guard.log_line("[BİLGİ] Sandbox başlatılıyor...");
    guard.log_line("[BİLGİ] Çalıştırma zinciri başlatılıyor...");
    guard.log_line("[BİLGİ] systemd-run ile deneniyor...");
    write_state_json(
        &paths.state_json,
        &cfg,
        effective_cores,
        &disp,
        guard.xephyr.as_ref().map(Child::id),
    );

    let mut cmd = Command::new(taskset_bin);
    cmd.args(["-c", &cpu_affinity]);
    cmd.arg(systemd_run_bin);
    cmd.args(["--user", "--scope", "--unit=safebox-app.scope"]);
    cmd.args(["-p", &format!("MemoryMax={}G", cfg.ram_gb)]);
    cmd.args(["-p", &format!("CPUQuota={cpu_quota_val}%")]);
    cmd.arg(&self_exe);
    cmd.arg("--exec-bwrap");
    cmd.arg(&paths.bwrap_json);
    if cfg.seccomp {
        cmd.arg("--seccomp-bpf");
        cmd.arg(&paths.seccomp_bpf);
    }
    cmd.arg("--");
    cmd.arg("bwrap");
    cmd.args(&bwrap_args);

    if let Some(log_file) = guard.log.as_ref().and_then(EngineLog::try_clone_file) {
        cmd.stdout(Stdio::from(log_file));
    }
    cmd.stderr(Stdio::piped());

    let mut systemd_child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            guard.log_line(&format!("[HATA] taskset/systemd-run başlatılamadı: {e}"));
            guard.log_line("[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi.");
            return sys::EXIT_CGROUP_POLICY_FAILED;
        }
    };

    let stderr_thread = systemd_child.stderr.take().map(|stderr| {
        let log_file = guard.log.as_ref().and_then(EngineLog::try_clone_file);
        forward_stderr(stderr, "systemd-run", log_file)
    });

    let exit_code = monitor_sandbox(&mut guard, &mut systemd_child);
    if let Some(reader) = stderr_thread {
        if reader.join().is_err() {
            guard.log_line(
                "[ERROR] systemd-run stderr okuyucu iş parçacığı beklenmedik biçimde durdu.",
            );
        }
    }
    guard.cleanup();
    drop(guard);
    drop(lock_file);
    exit_code
}

fn monitor_sandbox(guard: &mut RuntimeGuard, systemd_child: &mut Child) -> i32 {
    let heartbeat = guard.paths.engine_heartbeat.clone();
    let desktop_heartbeat = guard.paths.desktop_heartbeat.clone();
    let mut last_heartbeat = Instant::now();
    let mut heartbeat_available = match fs::write(&heartbeat, b"alive\n") {
        Ok(()) => true,
        Err(error) => {
            guard.log_line(&format!(
                "[HATA] Watchdog heartbeat oluşturulamadı: {error}"
            ));
            false
        }
    };
    let xlsclients_bin = find_in_path("xlsclients");
    let mut last_desktop_probe = Instant::now() - HEARTBEAT_INTERVAL;
    let mut desktop_probe: Option<(Child, Instant)> = None;
    let mut desktop_responsive_state: Option<bool> = None;

    let abort_probe = |probe: &mut Option<(Child, Instant)>| {
        if let Some((mut child, _)) = probe.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    };

    loop {
        if heartbeat_available && last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            if let Err(error) = fs::write(&heartbeat, b"alive\n") {
                guard.log_line(&format!(
                    "[HATA] Watchdog heartbeat güncellenemedi: {error}"
                ));
                heartbeat_available = false;
            }
            last_heartbeat = Instant::now();
        }

        if let Some((mut probe_child, started_at)) = desktop_probe.take() {
            match probe_child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        let _ = fs::write(&desktop_heartbeat, b"alive\n");
                        if desktop_responsive_state == Some(false) {
                            guard.log_line(
                                "[BİLGİ] Masaüstü oturumu yeniden yanıt vermeye başladı.",
                            );
                        }
                        desktop_responsive_state = Some(true);
                    } else if desktop_responsive_state != Some(false)
                        && file_age_secs(&desktop_heartbeat)
                            .is_some_and(|age| age >= WATCHDOG_DESKTOP_STALE_SECS)
                    {
                        guard.log_line(
                            "[UYARI] Masaüstü oturumu X11 sorgusuna yanıt vermiyor (otomatik kapatma yok).",
                        );
                        desktop_responsive_state = Some(false);
                    }
                    last_desktop_probe = Instant::now();
                }
                Ok(None) if started_at.elapsed() >= DESKTOP_PROBE_TIMEOUT => {
                    let _ = probe_child.kill();
                    let _ = probe_child.wait();
                    if desktop_responsive_state != Some(false) {
                        guard.log_line(
                            "[UYARI] Xephyr/masaüstü sağlık yoklaması zaman aşımına uğradı (otomatik kapatma devre dışı).",
                        );
                        desktop_responsive_state = Some(false);
                    }
                    last_desktop_probe = Instant::now();
                }
                Ok(None) => {
                    desktop_probe = Some((probe_child, started_at));
                }
                Err(_) => {
                    last_desktop_probe = Instant::now();
                }
            }
        } else if last_desktop_probe.elapsed() >= HEARTBEAT_INTERVAL {
            if let (Some(bin), Some(disp)) = (&xlsclients_bin, &guard.target_disp) {
                match Command::new(bin)
                    .env_remove("XAUTHORITY")
                    .env("DISPLAY", disp)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(child) => desktop_probe = Some((child, Instant::now())),
                    Err(_) => last_desktop_probe = Instant::now(),
                }
            } else {
                last_desktop_probe = Instant::now();
            }
        }

        if let Some(sig) = sys::take_received_signal() {
            abort_probe(&mut desktop_probe);
            stop_user_scope();
            let pid = systemd_child.id();
            sys::send_sigterm(pid);
            let _ = wait_child_briefly(systemd_child, Duration::from_secs(2));
            if guard.paths.xephyr_closed_flag.exists() {
                return sys::EXIT_OK;
            }
            return sys::signal_exit_code(sig);
        }

        if let Some(xephyr_status) = guard.xephyr.as_mut().map(Child::try_wait) {
            match xephyr_status {
                Ok(Some(status)) if status.success() => {
                    abort_probe(&mut desktop_probe);
                    guard.xephyr = None;
                    guard.log_line("[BİLGİ] Xephyr kapandı. Sandbox durduruluyor...");
                    let _ = fs::write(&guard.paths.xephyr_closed_flag, b"1\n");
                    stop_sandbox_child(systemd_child);
                    return sys::EXIT_OK;
                }
                Ok(Some(status)) => {
                    abort_probe(&mut desktop_probe);
                    guard.xephyr = None;
                    guard.log_line(&format!(
                        "[HATA] Xephyr beklenmedik biçimde kapandı (durum: {status}, çıkış kodu: {}).",
                        status.code().map_or_else(|| "sinyal".into(), |code| code.to_string())
                    ));
                    stop_sandbox_child(systemd_child);
                    return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
                }
                Err(error) => {
                    abort_probe(&mut desktop_probe);
                    guard.xephyr = None;
                    guard.log_line(&format!("[HATA] Xephyr süreç durumu izlenemedi: {error}"));
                    stop_sandbox_child(systemd_child);
                    return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
                }
                Ok(None) => {}
            }
        }

        match systemd_child.try_wait() {
            Ok(Some(status)) => {
                abort_probe(&mut desktop_probe);
                if status.success() {
                    return sys::EXIT_OK;
                }
                if guard.paths.xephyr_closed_flag.exists() {
                    guard.log_line(
                        "[BİLGİ] Xephyr penceresi kapatıldığı için oturum sonlandırıldı.",
                    );
                    return sys::EXIT_OK;
                }
                let rc = status.code().unwrap_or(1);
                guard.log_line(&format!(
                    "[HATA] systemd-run başarısız oldu (Hata Kodu: {rc})"
                ));
                guard.log_line("[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi.");
                return sys::EXIT_CGROUP_POLICY_FAILED;
            }
            Ok(None) => {}
            Err(e) => {
                abort_probe(&mut desktop_probe);
                guard.log_line(&format!("[HATA] Sandbox süreç durumu izlenemedi: {e}"));
                return sys::EXIT_CGROUP_POLICY_FAILED;
            }
        }

        thread::sleep(Duration::from_millis(50));
    }
}

fn stop_sandbox_child(systemd_child: &mut Child) {
    stop_user_scope();
    if !wait_child_briefly(systemd_child, Duration::from_secs(3)) {
        let pid = systemd_child.id();
        sys::send_sigterm(pid);
        if !wait_child_briefly(systemd_child, Duration::from_secs(1)) {
            sys::send_sigkill(pid);
            let _ = systemd_child.wait();
        }
    }
}

fn wait_child_briefly(child: &mut Child, max_wait: Duration) -> bool {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

struct StopTarget {
    pid: u32,
    executable: &'static str,
    expected_starttime: Option<u64>,
    required_arg: Option<String>,
    forbidden_arg: Option<&'static str>,
    require_scope: bool,
}

impl StopTarget {
    fn is_alive(&self, proc_root: &Path) -> bool {
        verify_target_identity(
            proc_root,
            self.pid,
            self.executable,
            self.expected_starttime,
            self.required_arg.as_deref(),
            self.forbidden_arg,
            self.require_scope,
        )
    }

    fn signal(&self, proc_root: &Path, kill: bool) -> bool {
        if !self.is_alive(proc_root) {
            return false;
        }
        if kill {
            sys::send_sigkill(self.pid);
        } else {
            sys::send_sigterm(self.pid);
        }
        true
    }
}

fn acquire_stop_lock(paths: &RuntimePaths) -> Option<File> {
    fs::create_dir_all(&paths.runtime_dir).ok()?;
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&paths.stop_lock_file)
        .ok()?;
    let deadline = Instant::now() + STOP_LOCK_WAIT;
    while Instant::now() < deadline {
        match sys::try_flock_exclusive(&lock) {
            Ok(true) => return Some(lock),
            Ok(false) => thread::sleep(Duration::from_millis(25)),
            Err(_) => return None,
        }
    }
    None
}

fn wait_targets_exit(proc_root: &Path, targets: &[StopTarget], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if targets.iter().all(|target| !target.is_alive(proc_root)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn kill_sandbox_scope(kill: bool) -> bool {
    let Some(systemctl) = find_in_path("systemctl") else {
        eprintln!(
            "[ERROR] systemctl not found; cannot terminate the SafeBox process scope. / systemctl bulunamadı; SafeBox süreç kapsamı sonlandırılamıyor."
        );
        return false;
    };
    let signal = if kill { "KILL" } else { "TERM" };
    let mut child = match Command::new(systemctl)
        .args([
            "--user",
            "kill",
            &format!("--signal={signal}"),
            "--kill-who=all",
            "safebox-app.scope",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "[ERROR] Could not signal safebox-app.scope with {signal}: {error} / safebox-app.scope {signal} sinyaliyle işaretlenemedi: {error}"
            );
            return false;
        }
    };
    if !wait_child_briefly(&mut child, Duration::from_secs(2)) {
        let _ = child.kill();
        let _ = child.wait();
        eprintln!(
            "[ERROR] Timed out signaling safebox-app.scope with {signal}. / safebox-app.scope {signal} sinyali için zaman aşımı."
        );
        return false;
    }
    child.wait().map(|status| status.success()).unwrap_or(false)
}

pub(crate) fn stop_active_sandbox(paths: &RuntimePaths) -> i32 {
    stop_active_sandbox_with_proc(paths, Path::new("/proc"))
}

fn stop_active_sandbox_with_proc(paths: &RuntimePaths, proc_root: &Path) -> i32 {
    if !paths.runtime_dir.exists() {
        println!("No active SafeBox session. / Aktif SafeBox oturumu yok.");
        return sys::EXIT_OK;
    }
    let Some(_stop_lock) = acquire_stop_lock(paths) else {
        eprintln!(
            "[ERROR] Could not acquire SafeBox emergency stop lock. / SafeBox acil durdurma kilidi alınamadı."
        );
        return 1;
    };

    let state = fs::read_to_string(&paths.state_json).unwrap_or_default();
    let bwrap = fs::read_to_string(&paths.bwrap_json).unwrap_or_default();
    let pid_file_pid = fs::read_to_string(&paths.pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok());
    let core_pid = extract_json_u32(&state, "core_pid").or(pid_file_pid);
    let core_starttime = extract_json_u64(&state, "core_starttime");
    let display = extract_json_string(&state, "display");
    let xephyr_pid = extract_json_u32(&state, "xephyr_pid");
    let xephyr_starttime = extract_json_u64(&state, "xephyr_starttime");
    let bwrap_pid = extract_json_u32(&bwrap, "child-pid");

    let mut targets = Vec::new();
    if let Some(pid) = core_pid.filter(|&p| p != process::id()) {
        targets.push(StopTarget {
            pid,
            executable: "safebox-core",
            expected_starttime: core_starttime,
            required_arg: None,
            forbidden_arg: Some("stop"),
            require_scope: false,
        });
    }
    if let Some(pid) = bwrap_pid {
        let scope_member = process_in_safebox_scope_at(proc_root, pid);
        targets.push(StopTarget {
            pid,
            executable: "bwrap",
            expected_starttime: None,
            required_arg: if scope_member {
                None
            } else {
                Some("safebox-sandbox".into())
            },
            forbidden_arg: None,
            require_scope: scope_member,
        });
    }
    if let Some(pid) = xephyr_pid {
        targets.push(StopTarget {
            pid,
            executable: "Xephyr",
            expected_starttime: xephyr_starttime,
            required_arg: display.clone(),
            forbidden_arg: None,
            require_scope: false,
        });
    }

    let mut live_targets: Vec<StopTarget> = targets
        .into_iter()
        .filter(|target| {
            if !target.is_alive(proc_root) {
                return false;
            }
            if target.executable == "bwrap" {
                if let (Some(core_ts), Some(bwrap_ts)) =
                    (core_starttime, read_proc_starttime(proc_root, target.pid))
                {
                    return bwrap_ts >= core_ts;
                }
            }
            true
        })
        .collect();

    if live_targets.is_empty() {
        let had_stale_files = paths.state_json.exists()
            || paths.bwrap_json.exists()
            || paths.pid_file.exists()
            || paths.imported_file.exists()
            || paths.engine_heartbeat.exists()
            || paths.desktop_heartbeat.exists();
        if had_stale_files {
            eprintln!("[BİLGİ] Eski veya kimliği doğrulanamayan oturum kalıntıları temizleniyor.");
            cleanup_runtime_artifacts(paths);
        }
        println!("No active SafeBox session. / Aktif SafeBox oturumu yok.");
        return sys::EXIT_OK;
    }

    let mut terminated = kill_sandbox_scope(false);
    for target in &live_targets {
        terminated |= target.signal(proc_root, false);
    }

    if !wait_targets_exit(proc_root, &live_targets, STOP_SIGTERM_WAIT) {
        for target in &live_targets {
            if target.is_alive(proc_root) {
                terminated |= target.signal(proc_root, true);
            }
        }
        let _ = kill_sandbox_scope(true);
    }

    let all_stopped = wait_targets_exit(proc_root, &live_targets, STOP_SIGKILL_WAIT);
    live_targets.retain(|target| target.is_alive(proc_root));

    if !all_stopped || !live_targets.is_empty() {
        for survivor in &live_targets {
            eprintln!(
                "[ERROR] Could not terminate {} process {}. / {} süreci {} sonlandırılamadı.",
                survivor.executable, survivor.pid, survivor.executable, survivor.pid
            );
        }
        eprintln!(
            "[ERROR] SafeBox emergency stop did not terminate every process. / SafeBox acil durdurması tüm süreçleri sonlandıramadı."
        );
        return 1;
    }
    if !terminated {
        eprintln!(
            "[ERROR] Active SafeBox processes were found, but termination could not be confirmed. / Etkin SafeBox süreçleri bulundu ancak sonlandırma doğrulanamadı."
        );
        return 1;
    }
    cleanup_runtime_artifacts(paths);
    println!("SafeBox session stopped. / SafeBox oturumu durduruldu.");
    sys::EXIT_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_action_is_safe_when_no_session_is_active() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_stop_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("run")).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        assert_eq!(stop_active_sandbox(&paths), sys::EXIT_OK);
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn display_cleanup_only_removes_files_owned_by_its_xephyr() {
        let tmp = std::env::temp_dir().join(format!("safebox_xdisplay_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let lock = tmp.join("X10-lock");
        let socket = tmp.join("X10");

        fs::write(&lock, "1234\n").unwrap();
        fs::write(&socket, b"socket").unwrap();
        remove_display_files_if_owned(&lock, &socket, 5678);
        assert!(lock.exists());
        assert!(socket.exists());

        remove_display_files_if_owned(&lock, &socket, 1234);
        assert!(!lock.exists());
        assert!(!socket.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn emergency_stop_rejects_pid_reuse_cleans_stale_state_and_handles_concurrent_calls() {
        let tmp = std::env::temp_dir().join(format!("safebox_stop_reuse_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = RuntimePaths::for_test_base(&tmp);
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        let proc_root = tmp.join("proc");

        // Spawn an unrelated benign process that MUST NOT be killed when its PID is forged/reused
        let mut bystander = Command::new("sleep").arg("20").spawn().unwrap();
        let bystander_pid = bystander.id();
        fs::create_dir_all(proc_root.join(bystander_pid.to_string())).unwrap();
        std::os::unix::fs::symlink(
            "/usr/bin/safebox-core",
            proc_root.join(format!("{bystander_pid}/exe")),
        )
        .unwrap();
        let real_start = read_proc_starttime(Path::new("/proc"), bystander_pid).unwrap();
        fs::write(
            proc_root.join(format!("{bystander_pid}/stat")),
            format!(
                "{bystander_pid} (safebox-core) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 20 0 1 0 {real_start} 0 0\n"
            ),
        )
        .unwrap();

        // State points to bystander PID with a DIFFERENT starttime (simulating PID reuse)
        fs::write(
            &paths.state_json,
            format!(
                "{{\"core_pid\": {bystander_pid}, \"core_starttime\": {}}}",
                real_start + 500
            ),
        )
        .unwrap();
        fs::write(&paths.pid_file, format!("{bystander_pid}\n")).unwrap();
        fs::write(&paths.imported_file, b"stale").unwrap();

        // Concurrent duplicate stop calls both succeed cleanly and clean stale files without touching bystander
        let (rc1, rc2) = thread::scope(|s| {
            let h1 = s.spawn(|| stop_active_sandbox_with_proc(&paths, &proc_root));
            let h2 = s.spawn(|| stop_active_sandbox_with_proc(&paths, &proc_root));
            (h1.join().unwrap(), h2.join().unwrap())
        });
        assert_eq!(rc1, sys::EXIT_OK);
        assert_eq!(rc2, sys::EXIT_OK);
        assert!(matches!(bystander.try_wait(), Ok(None)));
        assert!(!paths.state_json.exists());
        assert!(!paths.pid_file.exists());
        assert!(!paths.imported_file.exists());

        let _ = bystander.kill();
        let _ = bystander.wait();
        let _ = fs::remove_dir_all(&tmp);
    }
}
