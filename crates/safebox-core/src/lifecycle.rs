//! Sandbox runtime lifecycle, Xephyr/bwrap execution, watchdog monitor, and emergency stop.

use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{
    detect_multi_uid_support, find_bundled_squashfs, find_in_path, is_squashfs_image,
    validate_rootfs_dir, validate_rootfs_with_share, MultiUidSpec, RuntimePaths, SandboxConfig,
    SandboxMode, DEFAULT_HOSTNAME, FALLBACK_CMD_SENTINEL, VERSION,
};
use crate::display;
use crate::import_file::{clear_import_files, stage_import_files};
use crate::mock;
use crate::mounts::{build_bwrap_args_with_options, resolve_cpu_affinity, BwrapFeatures};
use crate::quarantine;
use crate::rootfs_mgmt;
use crate::seccomp;
use crate::sys;
use crate::telemetry::{
    extract_json_string, extract_json_u32, extract_json_u64, file_age_secs,
    process_in_safebox_scope_at, read_proc_starttime, verify_target_identity, write_state_json,
    WATCHDOG_DESKTOP_STALE_SECS,
};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const DESKTOP_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const STOP_SIGTERM_WAIT: Duration = Duration::from_secs(3);
const STOP_SIGKILL_WAIT: Duration = Duration::from_secs(1);
// Must exceed worst-case single stop duration (SIGTERM wait + SIGKILL wait + systemctl bounds)
// so concurrent emergency stop calls never time out waiting for the stop lock.
const STOP_LOCK_WAIT: Duration = Duration::from_secs(10);

pub(crate) struct EngineLog {
    file: File,
    write_error_reported: bool,
}

impl EngineLog {
    pub(crate) fn open_append(path: &Path) -> Result<Self, String> {
        Self::open_with(path, true)
    }

    pub(crate) fn open_truncate(path: &Path) -> Result<Self, String> {
        Self::open_with(path, false)
    }

    fn open_with(path: &Path, append: bool) -> Result<Self, String> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                format!(
                    "Günlük dosyası geçerli bir üst dizin içermelidir: {}",
                    path.display()
                )
            })?;
        sys::ensure_secure_dir(parent)?;
        let file = if append {
            sys::open_secure_append(path)?
        } else {
            sys::open_secure_write_truncate(path)?
        };
        Ok(Self {
            file,
            write_error_reported: false,
        })
    }

    pub(crate) fn line(&mut self, msg: &str) {
        if is_error_message(msg) {
            crate::safe_eprintln!("{msg}");
        }
        if let Err(err) = writeln!(self.file, "{msg}").and_then(|()| self.file.flush()) {
            if !self.write_error_reported {
                crate::safe_eprintln!("[HATA] Günlük dosyasına yazılamadı: {err}");
                self.write_error_reported = true;
            }
        }
    }

    fn try_clone_file(&self) -> Option<File> {
        self.file.try_clone().ok()
    }
}

fn is_error_message(msg: &str) -> bool {
    msg.starts_with("[HATA]") || msg.starts_with("[ERROR]")
}

pub(crate) fn log_early_error(path: &Path, msg: &str) {
    match EngineLog::open_append(path) {
        Ok(mut log) => {
            log.line(msg);
            if !is_error_message(msg) {
                crate::safe_eprintln!("{msg}");
            }
        }
        Err(err) => {
            crate::safe_eprintln!("{msg}");
            crate::safe_eprintln!(
                "[HATA] Günlük dosyası güvenli biçimde açılamadı ({}): {err}",
                path.display()
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StderrLevel {
    Info,
    Warn,
    Guest,
    Error,
}

impl StderrLevel {
    fn tag(self) -> &'static str {
        match self {
            Self::Info => "[INFO]",
            Self::Warn => "[WARN]",
            Self::Guest => "[MİSAFİR]",
            Self::Error => "[HATA]",
        }
    }
}

fn is_nested_userns_blocked_line(trimmed: &str) -> bool {
    trimmed.contains("CanCreateUserNamespace()") && trimmed.contains("EPERM")
}

fn is_core_engine_failure_line(trimmed: &str) -> bool {
    [
        "bwrap:",
        "systemd-run:",
        "Failed to start transient scope",
        "Failed to connect to bus",
        "setting up uid map:",
        "Failed to set up uid map",
        "newuidmap",
        "newgidmap",
        "[HATA]",
        "[ERROR]",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
        || [
            "Required D-Bus tool is missing:",
            "Gerekli D-Bus aracı bulunamadı:",
            "Gerekli sistem aracı bulunamadı:",
            "No X11 desktop environment",
        ]
        .iter()
        .any(|needle| trimmed.contains(needle))
}

#[derive(Debug, Default)]
struct StderrCapture {
    missing_tool: Option<String>,
    had_fatal_xephyr_error: bool,
    apparmor_userns_denied: bool,
    bwrap_error_line: Option<String>,
    scope_started: bool,
}

fn format_sandbox_failure_report(
    rc: i32,
    bwrap_error: Option<&str>,
    apparmor_denied: bool,
    scope_started: bool,
) -> (i32, Vec<String>) {
    let mut lines = Vec::new();
    let code = if rc > 0 { rc } else { 1 };
    if apparmor_denied {
        lines.push(
            "[HATA] Bubblewrap kullanıcı ad alanı oluşturulamadı (muhtemelen Ubuntu 24.04+ AppArmor apparmor_restrict_unprivileged_userns=1 kısıtı). Çözüm: sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict"
                .to_string(),
        );
    }
    if let Some(err_line) = bwrap_error {
        lines.push(format!(
            "[HATA] Bubblewrap (bwrap) oturumu başlatamadı (Çıkış kodu: {rc}): {err_line}"
        ));
        lines.push(
            "[BİLGİ] Bu hata Cgroup v2 / systemd-run kaynaklı değildir; yukarıdaki Bubblewrap hata satırını inceleyin."
                .to_string(),
        );
        return (code, lines);
    }
    if apparmor_denied {
        lines.push(
            "[BİLGİ] Bu hata Cgroup v2 / systemd-run kaynaklı değildir; yukarıdaki AppArmor / kullanıcı ad alanı satırını inceleyin."
                .to_string(),
        );
        return (code, lines);
    }
    if scope_started {
        lines.push(format!(
            "[HATA] Sanal alan oturumu beklenmedik biçimde sonlandı (Çıkış kodu: {rc})."
        ));
        lines.push(
            "[BİLGİ] Bu hata Cgroup v2 / systemd-run kaynaklı değildir; yukarıdaki oturum günlük satırlarını inceleyin."
                .to_string(),
        );
        return (code, lines);
    }
    lines.push(format!(
        "[HATA] systemd-run başarısız oldu (Hata Kodu: {rc})"
    ));
    lines.push(
        "[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi."
            .to_string(),
    );
    (sys::EXIT_CGROUP_POLICY_FAILED, lines)
}

fn strip_known_log_tag(line: &str) -> &str {
    let trimmed = line.trim_start();
    for prefix in [
        "[INFO]",
        "[BİLGİ]",
        "[WARN]",
        "[UYARI]",
        "[ERROR]",
        "[HATA]",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim_start();
        }
    }
    trimmed
}

fn strip_ansi_sequences(line: &str) -> String {
    let mut cleaned = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            cleaned.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for code in chars.by_ref() {
                    if ('@'..='~').contains(&code) {
                        break;
                    }
                }
            }
            Some(_) => {}
            None => break,
        }
    }
    cleaned
}

fn contains_error_marker(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "error",
        "fatal",
        "failed",
        "failure",
        "segfault",
        "abort",
        "cannot",
        "couldn't",
        "unable to",
        "permission denied",
        "no such file or directory",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn classify_stderr_line(
    component: &str,
    raw_line: &str,
    in_xkbcomp_block: &mut bool,
) -> StderrLevel {
    let cleaned = strip_ansi_sequences(raw_line);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return StderrLevel::Info;
    }

    if trimmed.starts_with("The XKEYBOARD keymap compiler (xkbcomp) reports:") {
        *in_xkbcomp_block = true;
        return StderrLevel::Warn;
    }
    if trimmed.starts_with("Errors from xkbcomp are not fatal to the X server") {
        *in_xkbcomp_block = false;
        return StderrLevel::Info;
    }
    if *in_xkbcomp_block {
        if trimmed.starts_with('>') {
            return StderrLevel::Warn;
        }
        *in_xkbcomp_block = false;
    }

    let tagged_line = strip_known_log_tag(trimmed);
    let tint2_line = tagged_line.strip_prefix("tint2:").map(str::trim_start);
    if let Some(tint2_body) = tint2_line {
        let lower = tint2_body.to_ascii_lowercase();
        let noise_phrase = "pixmap background detection failed";
        let without_noise = lower.replacen(noise_phrase, "", 1);
        if contains_error_marker(&without_noise) {
            return StderrLevel::Error;
        }
        if lower.contains("warning") {
            return StderrLevel::Warn;
        }
        if lower == noise_phrase || lower.starts_with(&format!("{noise_phrase}:")) {
            return StderrLevel::Info;
        }
        if contains_error_marker(&lower) {
            return StderrLevel::Error;
        }
        return StderrLevel::Info;
    }

    for prefix in ["Openbox-Message:", "Openbox-Warning:"] {
        if let Some(message) = tagged_line.strip_prefix(prefix) {
            return if contains_error_marker(message) {
                StderrLevel::Error
            } else {
                StderrLevel::Warn
            };
        }
    }

    if trimmed.starts_with("X connection to ") && trimmed.contains(" broken") {
        return StderrLevel::Info;
    }
    if component == "systemd-run"
        && (trimmed.starts_with("XIO:")
            || (trimmed.starts_with("after ")
                && trimmed.contains("requests")
                && trimmed.contains("known processed")))
    {
        return StderrLevel::Info;
    }

    if component == "systemd-run" && is_nested_userns_blocked_line(trimmed) {
        return StderrLevel::Guest;
    }

    if trimmed.starts_with("[ERROR]") || trimmed.starts_with("[HATA]") {
        return StderrLevel::Error;
    }
    if trimmed.starts_with("[WARN]") || trimmed.starts_with("[UYARI]") {
        return StderrLevel::Warn;
    }
    if trimmed.starts_with("[INFO]") || trimmed.starts_with("[BİLGİ]") {
        return StderrLevel::Info;
    }
    if trimmed.starts_with("[MİSAFİR]") {
        return StderrLevel::Guest;
    }

    if component == "systemd-run" {
        if is_core_engine_failure_line(trimmed) {
            return StderrLevel::Error;
        }
        if [
            "Running as unit:",
            "Running scope as unit:",
            "Finished with result:",
            "Main processes terminated with:",
            "Service runtime:",
            "CPU time consumed:",
            "Memory peak:",
        ]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
        {
            return StderrLevel::Info;
        }
        if trimmed.starts_with("Gjs-Message:")
            || (trimmed.starts_with("dbus-daemon[")
                && (trimmed.contains("Activating service name=")
                    || trimmed.contains("Successfully activated service")))
        {
            return StderrLevel::Info;
        }
        if trimmed.starts_with("Xlib:  extension \"DPMS\" missing")
            || ((trimmed.contains("WARNING **:") || trimmed.contains("-WARNING **:"))
                && !trimmed.contains("CRITICAL")
                && !trimmed.contains("Fatal")
                && !trimmed.contains("ERROR"))
        {
            return StderrLevel::Warn;
        }
        return StderrLevel::Guest;
    }

    if contains_error_marker(tagged_line) {
        return StderrLevel::Error;
    }

    if [
        "_XSERVTransmkdir:",
        "Warning:",
        "WARNING:",
        "(WW)",
        "> Warning:",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
    {
        return StderrLevel::Warn;
    }

    if (trimmed.contains("Warning:") || trimmed.contains("warning: setlocale:"))
        && !trimmed.contains("Fatal")
        && !trimmed.contains("ERROR")
    {
        return StderrLevel::Warn;
    }

    StderrLevel::Error
}

fn clean_extracted_tool(raw: &str) -> Option<String> {
    let token = raw
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| matches!(c, '.' | ':' | ',' | ';' | '(' | ')' | '\'' | '"'));
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn extract_missing_tool(raw_line: &str) -> Option<String> {
    for marker in [
        "Required D-Bus tool is missing:",
        "Gerekli D-Bus aracı bulunamadı:",
        "Gerekli sistem aracı bulunamadı:",
    ] {
        if let Some(idx) = raw_line.find(marker) {
            let rest = raw_line[idx + marker.len()..].trim();
            if let Some(tool) = clean_extracted_tool(rest) {
                return Some(tool);
            }
        }
    }

    if let Some(idx) = raw_line.find(": command not found") {
        let prefix = raw_line[..idx].trim();
        let candidate = prefix.rsplit(':').next().unwrap_or(prefix).trim();
        if let Some(tool) = clean_extracted_tool(candidate.split_whitespace().last().unwrap_or(""))
        {
            return Some(tool);
        }
    }

    if let Some(start) = raw_line.find("execvp ") {
        let rest = &raw_line[start + "execvp ".len()..];
        if let Some(end) = rest.find(": No such file or directory") {
            if let Some(tool) = clean_extracted_tool(rest[..end].trim()) {
                return Some(tool);
            }
        }
    }

    None
}

fn is_fatal_xephyr_stderr(raw_line: &str, level: StderrLevel) -> bool {
    if level != StderrLevel::Error {
        return false;
    }
    let lower = strip_ansi_sequences(raw_line).to_ascii_lowercase();
    [
        "fatal server error",
        "(ee)",
        "fatal io error",
        "segmentation fault",
        "aborted",
        "cannot open host display",
        "crash",
        "failure",
        "failed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn is_normal_xephyr_user_close(status: ExitStatus, had_fatal_error: bool) -> bool {
    status.success() || (status.code() == Some(1) && !had_fatal_error)
}

fn forward_stderr<R>(
    stderr: R,
    component: &'static str,
    log_file: Option<File>,
    capture: Arc<Mutex<StderrCapture>>,
) -> thread::JoinHandle<()>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut log_file = log_file;
        let mut in_xkbcomp_block = false;
        let mut nested_userns_explained = false;
        for line in BufReader::new(stderr).lines() {
            let line = match line {
                Ok(line) => line,
                Err(error) => {
                    let msg = format!("[HATA] {component} stderr could not be read: {error}");
                    crate::safe_eprintln!("{msg}");
                    if let Some(file) = log_file.as_mut() {
                        let _ = writeln!(file, "{msg}");
                        let _ = file.flush();
                    }
                    break;
                }
            };
            let level = classify_stderr_line(component, &line, &mut in_xkbcomp_block);
            if let Ok(mut state) = capture.lock() {
                if state.missing_tool.is_none() {
                    state.missing_tool = extract_missing_tool(&line);
                }
                if component == "Xephyr" && is_fatal_xephyr_stderr(&line, level) {
                    state.had_fatal_xephyr_error = true;
                }
                if component == "systemd-run"
                    && (line.contains("setting up uid map: Permission denied")
                        || line.contains("Failed to set up uid map"))
                {
                    state.apparmor_userns_denied = true;
                }
                if component == "systemd-run" {
                    let trimmed = strip_ansi_sequences(&line);
                    let trimmed = trimmed.trim();
                    if trimmed.starts_with("Running scope as unit:")
                        || trimmed.starts_with("Running as unit:")
                    {
                        state.scope_started = true;
                    }
                    if state.bwrap_error_line.is_none() && trimmed.starts_with("bwrap:") {
                        state.bwrap_error_line = Some(trimmed.to_string());
                    }
                }
            }
            let body = strip_known_log_tag(&line);
            let diagnostic = if component == "systemd-run" && level == StderrLevel::Guest {
                format!("{} {body}", level.tag())
            } else {
                format!("{} {component}: {body}", level.tag())
            };
            if level == StderrLevel::Error {
                crate::safe_eprintln!("{diagnostic}");
            } else {
                crate::safe_println!("{diagnostic}");
            }
            if let Some(file) = log_file.as_mut() {
                let _ = writeln!(file, "{diagnostic}");
                let _ = file.flush();
            }
            if component == "systemd-run"
                && !nested_userns_explained
                && is_nested_userns_blocked_line(&line)
            {
                nested_userns_explained = true;
                let note =
                    "[BİLGİ] Güvenlik gereği içerideki uygulamanın iç içe ad alanı açması engellendi.";
                crate::safe_println!("{note}");
                if let Some(file) = log_file.as_mut() {
                    let _ = writeln!(file, "{note}");
                    let _ = file.flush();
                }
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
    xephyr_stderr_capture: Arc<Mutex<StderrCapture>>,
    squashfuse_mount: Option<PathBuf>,
    overlay_dir: Option<PathBuf>,
    fuse_overlay_mounts: Vec<PathBuf>,
    quarantine_export_enabled: bool,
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
            xephyr_stderr_capture: Arc::new(Mutex::new(StderrCapture::default())),
            squashfuse_mount: None,
            overlay_dir: None,
            fuse_overlay_mounts: Vec::new(),
            quarantine_export_enabled: false,
            session_started: false,
            cleaned_up: false,
            log: None,
        }
    }

    fn log_line(&mut self, msg: &str) {
        if let Some(log) = &mut self.log {
            log.line(msg);
        } else {
            match EngineLog::open_append(&self.paths.engine_log) {
                Ok(mut fallback) => fallback.line(msg),
                Err(err) => {
                    if is_error_message(msg) {
                        crate::safe_eprintln!("{msg}");
                    }
                    crate::safe_eprintln!(
                        "[HATA] Günlük dosyası güvenli biçimde açılamadı ({}): {err}",
                        self.paths.engine_log.display()
                    );
                }
            }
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
        let mut failed_fuse_unmounts = Vec::new();
        if !self.fuse_overlay_mounts.is_empty() {
            let mounts = std::mem::take(&mut self.fuse_overlay_mounts);
            failed_fuse_unmounts = unmount_all_fuse_overlays(&mounts);
            for stuck in &failed_fuse_unmounts {
                self.log_line(&format!(
                    "[UYARI] fuse-overlayfs bağlaması ayrılamadı ({}); güvenlik nedeniyle geçici overlay dizini silinmedi.",
                    stuck.display()
                ));
            }
        }
        if let Some(overlay_dir) = self.overlay_dir.take() {
            if failed_fuse_unmounts.is_empty() {
                cleanup_overlay_dir(&overlay_dir);
            }
        }
        if let Some(mount_dir) = self.squashfuse_mount.take() {
            unmount_squashfuse_dir(&mount_dir);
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

        if self.quarantine_export_enabled {
            self.quarantine_export_enabled = false;
            let home = env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            let dest_root = home.join("SafeBox-Karantina");
            match quarantine::export_quarantine(&self.paths.quarantine_staging_dir, &dest_root) {
                Ok(summary) => {
                    if summary.exported_files > 0 {
                        let dest_display = summary
                            .destination_dir
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| dest_root.display().to_string());
                        let msg = format!(
                            "[BİLGİ] Karantina aktarımı tamamlandı: {} dosya ({} B, 0600/non-exec) -> {dest_display}",
                            summary.exported_files, summary.exported_bytes
                        );
                        crate::safe_println!("{msg}");
                        self.log_line(&msg);
                    }
                    if summary.rejections.total() > 0 {
                        let msg = format!(
                            "[WATCHDOG] Karantina aktarımında {} öğe reddedildi ({}).",
                            summary.rejections.total(),
                            summary.rejections.summary_str()
                        );
                        crate::safe_eprintln!("{msg}");
                        self.log_line(&msg);
                    }
                    if summary.cleanup_warnings > 0 {
                        self.log_line(&format!(
                            "[UYARI] Karantina geçici dizin temizliğinde {} öğe silinemedi.",
                            summary.cleanup_warnings
                        ));
                    }
                }
                Err(err) => {
                    self.log_line(&format!("[HATA] Karantina aktarımı başarısız: {err}"));
                }
            }
        }

        if self.session_started {
            cleanup_runtime_artifacts(&self.paths);
            let ts = sys::formatted_timestamp();
            self.log_line(&format!("=== [{ts}] Oturum Kapatıldı ==="));
        }
    }
}

fn cleanup_runtime_artifacts(paths: &RuntimePaths) {
    let state = sys::read_secure_to_string_if_exists(&paths.state_json)
        .ok()
        .flatten()
        .unwrap_or_default();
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
    let persisted_fuse_mounts = read_persisted_fuse_mounts(&paths.fuse_overlay_mounts_file);
    let stuck_fuse_mounts = unmount_all_fuse_overlays(&persisted_fuse_mounts);
    for artifact in [
        &paths.pid_file,
        &paths.bwrap_json,
        &paths.state_json,
        &paths.seccomp_bpf,
        &paths.xauthority,
        &paths.xephyr_closed_flag,
        &paths.engine_heartbeat,
        &paths.desktop_heartbeat,
        &paths.imported_file,
        &paths.imported_file_tmp,
    ] {
        let _ = fs::remove_file(artifact);
    }
    if stuck_fuse_mounts.is_empty() {
        let _ = fs::remove_file(&paths.fuse_overlay_mounts_file);
        cleanup_overlay_dir(&paths.overlay_dir);
    } else {
        let _ = write_persisted_fuse_mounts(&paths.fuse_overlay_mounts_file, &stuck_fuse_mounts);
    }
    quarantine::cleanup_quarantine_staging_dir(&paths.imported_files_dir);
    quarantine::cleanup_quarantine_staging_dir(&paths.quarantine_staging_dir);
    unmount_squashfuse_dir(&paths.runtime_dir.join("rootfs-mnt"));
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

const MIN_UNSQUASHFS_FREE_BYTES: u64 = 2_362_232_012; // ~2.2 GiB

fn run_systemctl_bounded(args: &[&str]) {
    let Some(systemctl) = find_in_path("systemctl") else {
        return;
    };
    let Ok(mut child) = Command::new(systemctl)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if !wait_child_briefly(&mut child, Duration::from_secs(3)) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn stop_user_scope() {
    run_systemctl_bounded(&["--user", "stop", "safebox-app.scope"]);
    run_systemctl_bounded(&["--user", "reset-failed", "safebox-app.scope"]);
}

pub(crate) fn ensure_runtime_dirs(paths: &RuntimePaths) -> Result<(), String> {
    sys::ensure_secure_dir(&paths.log_dir)?;
    mock::ensure_mock_dirs(paths)?;
    sys::ensure_secure_dir(&paths.runtime_dir)?;
    Ok(())
}

fn exec_bwrap_direct(bwrap_json: &Path, seccomp_bpf: Option<&Path>, cmd: &[String]) -> i32 {
    if let Some(parent) = bwrap_json.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = sys::ensure_secure_dir(parent) {
            crate::safe_eprintln!(
                "[HATA] bwrap çalışma zamanı dizini güvenli değil ({}): {e}",
                parent.display()
            );
            return 1;
        }
    }
    let json_file = match sys::open_secure_write_truncate(bwrap_json) {
        Ok(f) => f,
        Err(e) => {
            crate::safe_eprintln!(
                "[HATA] bwrap json dosyası açılamadı ({}): {e}",
                bwrap_json.display()
            );
            return 1;
        }
    };

    let high_json = match sys::dup_high_fd(json_file.as_raw_fd()) {
        Ok(fd) => fd,
        Err(e) => {
            crate::safe_eprintln!("[HATA] FD 8 çoğaltılamadı: {e}");
            return 1;
        }
    };
    drop(json_file);

    let high_seccomp = if let Some(bpf_path) = seccomp_bpf {
        if let Some(parent) = bpf_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Err(e) = sys::validate_existing_dir_for_read_for_uid(parent, sys::current_euid())
            {
                crate::safe_eprintln!(
                    "[HATA] Seccomp dizini güvenli değil ({}): {e}",
                    parent.display()
                );
                return 1;
            }
        }
        let bpf_file =
            match sys::open_secure_read_for_uid(bpf_path, sys::current_euid(), Some(0o600)) {
                Ok(Some(f)) => f,
                Ok(None) => {
                    crate::safe_eprintln!(
                        "[HATA] Seccomp BPF dosyası bulunamadı ({})",
                        bpf_path.display()
                    );
                    return 1;
                }
                Err(e) => {
                    crate::safe_eprintln!(
                        "[HATA] Seccomp BPF dosyası güvenli biçimde açılamadı ({}): {e}",
                        bpf_path.display()
                    );
                    return 1;
                }
            };
        let fd = match sys::dup_high_fd(bpf_file.as_raw_fd()) {
            Ok(fd) => fd,
            Err(e) => {
                crate::safe_eprintln!("[HATA] FD 7 çoğaltılamadı: {e}");
                return 1;
            }
        };
        drop(bpf_file);
        Some(fd)
    } else {
        None
    };

    if let Err(e) = sys::place_inheritable_fd(high_json, 8) {
        crate::safe_eprintln!("[HATA] FD 8 yerleştirilemedi: {e}");
        return 1;
    }
    if let Some(fd) = high_seccomp {
        if let Err(e) = sys::place_inheritable_fd(fd, 7) {
            crate::safe_eprintln!("[HATA] FD 7 yerleştirilemedi: {e}");
            return 1;
        }
    }

    if let Err(e) = sys::disable_core_dumps() {
        crate::safe_eprintln!("[UYARI] RLIMIT_CORE=0 ayarlanamadı: {e}");
    }

    let executable = find_in_path(&cmd[0]).unwrap_or_else(|| PathBuf::from(&cmd[0]));
    let err = Command::new(&executable).args(&cmd[1..]).exec();
    crate::safe_eprintln!("[HATA] '{}' çalıştırılamadı: {err}", executable.display());
    1
}

const IDMAP_HELPER_TIMEOUT: Duration = Duration::from_secs(5);

enum MultiUidExecError {
    /// Setup-phase failure (missing uidmap, AppArmor userns denial, newuidmap/newgidmap
    /// failure/timeout, or setresuid/setresgid failure) where falling back to single-UID is safe.
    SetupFallback(String),
    /// Security/runtime validation failure (e.g. symlinked bwrap_json or loose seccomp_bpf)
    /// that must fail closed and never silently fall back.
    FatalNoFallback(String),
}

fn validate_bridge_inputs(bwrap_json: &Path, seccomp_bpf: Option<&Path>) -> Result<(), String> {
    if let Some(parent) = bwrap_json.parent().filter(|p| !p.as_os_str().is_empty()) {
        sys::ensure_secure_dir(parent).map_err(|e| {
            format!(
                "bwrap çalışma zamanı dizini güvenli değil ({}): {e}",
                parent.display()
            )
        })?;
    }
    let _json_check = sys::open_secure_write_truncate(bwrap_json).map_err(|e| {
        format!(
            "bwrap json dosyası açılamadı ({}): {e}",
            bwrap_json.display()
        )
    })?;
    if let Some(bpf_path) = seccomp_bpf {
        if let Some(parent) = bpf_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            sys::validate_existing_dir_for_read_for_uid(parent, sys::current_euid())
                .map_err(|e| format!("Seccomp dizini güvenli değil ({}): {e}", parent.display()))?;
        }
        match sys::open_secure_read_for_uid(bpf_path, sys::current_euid(), Some(0o600)) {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(format!(
                    "Seccomp BPF dosyası bulunamadı ({})",
                    bpf_path.display()
                ));
            }
            Err(e) => {
                return Err(format!(
                    "Seccomp BPF dosyası güvenli biçimde açılamadı ({}): {e}",
                    bpf_path.display()
                ));
            }
        }
    }
    Ok(())
}

fn run_idmap_helper(
    tool: &Path,
    child_pid: i32,
    host_id: u32,
    sub_start: u32,
    count: u32,
) -> Result<(), String> {
    run_idmap_helper_with_timeout(
        tool,
        child_pid,
        host_id,
        sub_start,
        count,
        IDMAP_HELPER_TIMEOUT,
    )
}

fn run_idmap_helper_with_timeout(
    tool: &Path,
    child_pid: i32,
    host_id: u32,
    sub_start: u32,
    count: u32,
    timeout: Duration,
) -> Result<(), String> {
    let mut child = Command::new(tool)
        .args([
            child_pid.to_string(),
            "0".to_string(),
            host_id.to_string(),
            "1".to_string(),
            "1".to_string(),
            sub_start.to_string(),
            count.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{} çalıştırılamadı: {e}", tool.display()))?;

    if !wait_child_briefly(&mut child, timeout) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "{} zaman aşımına uğradı ({}ms)",
            tool.display(),
            timeout.as_millis()
        ));
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("{} sonucu okunamadı: {e}", tool.display()))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "{} başarısız ({}): {}",
            tool.display(),
            out.status,
            stderr.trim()
        ))
    }
}

fn terminate_and_reap_child(pid: i32) {
    if pid > 0 {
        sys::send_sigkill(pid as u32);
        let _ = sys::wait_child_exit_code(pid);
    }
}

fn try_exec_multi_uid_bwrap(
    spec: MultiUidSpec,
    bwrap_json: &Path,
    seccomp_bpf: Option<&Path>,
    cmd: &[String],
) -> Result<i32, MultiUidExecError> {
    // Fail closed on symlink/FIFO/permission tampering BEFORE attempting multi-UID or fallback.
    validate_bridge_inputs(bwrap_json, seccomp_bpf).map_err(MultiUidExecError::FatalNoFallback)?;

    let newuidmap = find_in_path("newuidmap")
        .ok_or_else(|| MultiUidExecError::SetupFallback("newuidmap ikilisi bulunamadı".into()))?;
    let newgidmap = find_in_path("newgidmap")
        .ok_or_else(|| MultiUidExecError::SetupFallback("newgidmap ikilisi bulunamadı".into()))?;
    let count = spec.mapped_count();
    let host_uid = sys::current_uid();
    let host_gid = sys::current_gid();
    let parent_pid = process::id() as i32;

    let (ready_r_raw, ready_w_raw) = sys::create_cloexec_pipe()
        .map_err(|e| MultiUidExecError::SetupFallback(format!("ready pipe oluşturulamadı: {e}")))?;
    let ready_r = sys::OwnedFd::new(ready_r_raw);
    let ready_w = sys::OwnedFd::new(ready_w_raw);

    let (done_r_raw, done_w_raw) = sys::create_cloexec_pipe()
        .map_err(|e| MultiUidExecError::SetupFallback(format!("done pipe oluşturulamadı: {e}")))?;
    let done_r = sys::OwnedFd::new(done_r_raw);
    let done_w = sys::OwnedFd::new(done_w_raw);

    let (post_r_raw, post_w_raw) = sys::create_cloexec_pipe()
        .map_err(|e| MultiUidExecError::SetupFallback(format!("post pipe oluşturulamadı: {e}")))?;
    let post_r = sys::OwnedFd::new(post_r_raw);
    let post_w = sys::OwnedFd::new(post_w_raw);

    let pid = sys::fork_process()
        .map_err(|e| MultiUidExecError::SetupFallback(format!("fork başarısız: {e}")))?;

    if pid == 0 {
        drop(ready_r);
        drop(done_w);
        drop(post_r);
        if sys::set_pdeathsig_sigkill(parent_pid).is_err() {
            process::exit(1);
        }
        if sys::unshare_userns().is_err() {
            let _ = sys::write_fd_byte(ready_w.raw(), b'E');
            drop(ready_w);
            drop(done_r);
            drop(post_w);
            process::exit(1);
        }
        if sys::write_fd_byte(ready_w.raw(), b'R').is_err() {
            drop(ready_w);
            drop(done_r);
            drop(post_w);
            process::exit(1);
        }
        drop(ready_w);
        let ack = sys::read_fd_byte(done_r.raw()).ok().flatten();
        drop(done_r);
        if ack != Some(b'O') {
            drop(post_w);
            process::exit(1);
        }
        if sys::set_res_uid_gid_root().is_err() {
            let _ = sys::write_fd_byte(post_w.raw(), b'U');
            drop(post_w);
            process::exit(1);
        }
        let _ = sys::write_fd_byte(post_w.raw(), b'K');
        drop(post_w);
        let code = exec_bwrap_direct(bwrap_json, seccomp_bpf, cmd);
        process::exit(code);
    }

    drop(ready_w);
    drop(done_r);
    drop(post_w);

    let ready = sys::read_fd_byte(ready_r.raw()).ok().flatten();
    drop(ready_r);

    if ready != Some(b'R') {
        let _ = sys::write_fd_byte(done_w.raw(), b'F');
        drop(done_w);
        drop(post_r);
        terminate_and_reap_child(pid);
        return Err(MultiUidExecError::SetupFallback(
            "unshare(CLONE_NEWUSER) reddedildi (AppArmor userns kısıtı olabilir)".to_string(),
        ));
    }

    if let Err(err) = run_idmap_helper(&newuidmap, pid, host_uid, spec.subuid_start, count)
        .and_then(|()| run_idmap_helper(&newgidmap, pid, host_gid, spec.subgid_start, count))
    {
        let _ = sys::write_fd_byte(done_w.raw(), b'F');
        drop(done_w);
        drop(post_r);
        terminate_and_reap_child(pid);
        return Err(MultiUidExecError::SetupFallback(err));
    }

    if let Err(e) = sys::write_fd_byte(done_w.raw(), b'O') {
        drop(done_w);
        drop(post_r);
        terminate_and_reap_child(pid);
        return Err(MultiUidExecError::SetupFallback(format!(
            "multi-UID senkronizasyon sinyali gönderilemedi: {e}"
        )));
    }
    drop(done_w);

    let post = sys::read_fd_byte(post_r.raw()).ok().flatten();
    drop(post_r);
    if post != Some(b'K') {
        terminate_and_reap_child(pid);
        return Err(MultiUidExecError::SetupFallback(
            "multi-UID userns içinde setresuid/setresgid(0) başarısız oldu".to_string(),
        ));
    }

    crate::safe_eprintln!(
        "[BİLGİ] Multi-UID kullanıcı ad alanı etkinleştirildi (uid/gid 0 -> host, 1..{count} -> subuid/subgid)."
    );

    // Past this point bwrap is running inside the configured multi-UID userns;
    // any non-zero exit code is a real sandbox/mount/app failure and must NOT trigger fallback.
    sys::wait_child_exit_code(pid).map_err(|e| {
        MultiUidExecError::FatalNoFallback(format!("multi-UID çocuk süreç beklenemedi: {e}"))
    })
}

fn ensure_fallback_overlay_dirs_for_cmd(cmd: &[String]) -> Result<(), String> {
    for window in cmd.windows(3) {
        if window[0] == "--overlay" {
            let upper = Path::new(&window[1]);
            if let Some(overlay_dir) = upper.parent().filter(|p| !p.as_os_str().is_empty()) {
                prepare_overlay_dirs(overlay_dir)?;
            }
            break;
        }
    }
    Ok(())
}

pub(crate) fn exec_bwrap_bridge(
    bwrap_json: &Path,
    seccomp_bpf: Option<&Path>,
    multi_uid: Option<MultiUidSpec>,
    cmd: &[String],
    fallback_cmd: Option<&[String]>,
) -> i32 {
    if let Some(spec) = multi_uid {
        match try_exec_multi_uid_bwrap(spec, bwrap_json, seccomp_bpf, cmd) {
            Ok(code) => return code,
            Err(MultiUidExecError::SetupFallback(reason)) => {
                if let Some(fb) = fallback_cmd {
                    crate::safe_eprintln!(
                        "[UYARI] Multi-UID kurulumu başarısız ({reason}); güvenli tek-UID sarmalayıcısına düşülüyor."
                    );
                    if let Err(err) = ensure_fallback_overlay_dirs_for_cmd(fb) {
                        crate::safe_eprintln!(
                            "[HATA] Yedek tek-UID OverlayFS dizinleri hazırlanamadı: {err}"
                        );
                        return 1;
                    }
                    return exec_bwrap_direct(bwrap_json, seccomp_bpf, fb);
                }
                crate::safe_eprintln!("[HATA] Multi-UID kurulumu başarısız ({reason}).");
                return 1;
            }
            Err(MultiUidExecError::FatalNoFallback(reason)) => {
                crate::safe_eprintln!("[HATA] {reason}");
                return 1;
            }
        }
    }
    exec_bwrap_direct(bwrap_json, seccomp_bpf, cmd)
}

const XAUTH_FAMILY_LOCAL: u16 = 256;
const XAUTH_FAMILY_WILD: u16 = 65535;
const XAUTH_PROTO_NAME: &[u8] = b"MIT-MAGIC-COOKIE-1";

fn append_xauth_counted(buf: &mut Vec<u8>, bytes: &[u8]) {
    let len = u16::try_from(bytes.len()).unwrap_or(0);
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(&bytes[..usize::from(len)]);
}

fn append_xauth_record(
    buf: &mut Vec<u8>,
    family: u16,
    addr: &[u8],
    disp_num: &[u8],
    cookie: &[u8; 16],
) {
    buf.extend_from_slice(&family.to_be_bytes());
    append_xauth_counted(buf, addr);
    append_xauth_counted(buf, disp_num);
    append_xauth_counted(buf, XAUTH_PROTO_NAME);
    append_xauth_counted(buf, cookie);
}

fn build_xauthority_bytes_for_host(disp: &str, cookie: &[u8; 16], guest_hostname: &str) -> Vec<u8> {
    let disp_num = disp.strip_prefix(':').unwrap_or(disp).as_bytes();
    let mut buf = Vec::with_capacity(128);
    // Never embed the real host hostname in the guest-readable Xauthority file;
    // FamilyWild covers host-side probes (xlsclients) while FamilyLocal covers the guest hostname.
    append_xauth_record(
        &mut buf,
        XAUTH_FAMILY_LOCAL,
        guest_hostname.as_bytes(),
        disp_num,
        cookie,
    );
    append_xauth_record(&mut buf, XAUTH_FAMILY_WILD, b"", disp_num, cookie);
    buf
}

#[cfg_attr(not(test), allow(dead_code))]
fn write_session_xauthority(path: &Path, disp: &str) -> Result<(), String> {
    write_session_xauthority_for_host(path, disp, DEFAULT_HOSTNAME)
}

fn write_session_xauthority_for_host(
    path: &Path,
    disp: &str,
    guest_hostname: &str,
) -> Result<(), String> {
    let mut cookie = [0u8; 16];
    let mut urandom =
        File::open("/dev/urandom").map_err(|e| format!("/dev/urandom açılamadı: {e}"))?;
    urandom
        .read_exact(&mut cookie)
        .map_err(|e| format!("/dev/urandom okunamadı: {e}"))?;
    let bytes = build_xauthority_bytes_for_host(disp, &cookie, guest_hostname);
    sys::write_secure_file(path, &bytes)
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
    let lock_pid = sys::read_secure_to_string_if_exists(lock_path)
        .ok()
        .flatten()
        .and_then(|contents| contents.lines().next()?.trim().parse::<u32>().ok());
    if lock_pid != Some(pid) {
        return;
    }

    let _ = fs::remove_file(lock_path);
    if fs::symlink_metadata(socket_path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.uid() == sys::current_euid())
    {
        let _ = fs::remove_file(socket_path);
    }
}

fn xephyr_supports_flag_with_timeout(xephyr_bin: &Path, flag: &str, timeout: Duration) -> bool {
    let Ok(mut child) = Command::new(xephyr_bin)
        .arg("-help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return false;
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
        }
        buf
    });
    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = std::io::Read::read_to_end(&mut pipe, &mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut finished = false;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => {
                finished = true;
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => break,
        }
    }
    if !finished {
        let _ = child.kill();
        let _ = child.wait();
        let _ = stdout_reader.join();
        let _ = stderr_reader.join();
        return false;
    }

    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    stdout.contains(flag) || stderr.contains(flag)
}

fn xephyr_supports_flag(xephyr_bin: &Path, flag: &str) -> bool {
    xephyr_supports_flag_with_timeout(xephyr_bin, flag, Duration::from_secs(2))
}

fn build_xephyr_args_with_options(
    disp: &str,
    xauthority: &Path,
    resolution: &str,
    fullscreen: bool,
    resizeable_supported: bool,
    name_supported: bool,
    window_title: &str,
) -> Vec<String> {
    let mut args = vec![
        disp.to_string(),
        "-auth".to_string(),
        xauthority.to_string_lossy().into_owned(),
        "-nolisten".to_string(),
        "tcp".to_string(),
        "-noreset".to_string(),
        "-tst".to_string(),
    ];
    if fullscreen {
        args.push("-fullscreen".to_string());
    } else {
        if resizeable_supported {
            args.push("-resizeable".to_string());
        }
        args.push("-screen".to_string());
        args.push(resolution.to_string());
    }
    if name_supported {
        args.push("-name".to_string());
        args.push(display::XEPHYR_WM_CLASS_NAME.to_string());
    }
    args.extend([
        "-title".to_string(),
        window_title.to_string(),
        "-extension".to_string(),
        "MIT-SHM".to_string(),
    ]);
    args
}

#[cfg(test)]
fn build_xephyr_args(
    disp: &str,
    xauthority: &Path,
    resolution: &str,
    fullscreen: bool,
    resizeable_supported: bool,
) -> Vec<String> {
    let title = display::xephyr_ascii_fallback_title(disp);
    build_xephyr_args_with_options(
        disp,
        xauthority,
        resolution,
        fullscreen,
        resizeable_supported,
        true,
        &title,
    )
}

fn launch_and_wait_xephyr(
    guard: &mut RuntimeGuard,
    disp: &str,
    resolution: &str,
    fullscreen: bool,
) -> bool {
    guard.log_line(&format!("[BİLGİ] Xephyr başlatılıyor: {disp}"));

    let Some(xephyr_bin) = find_in_path("Xephyr") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: Xephyr");
        return false;
    };
    let resizeable_supported = if fullscreen {
        false
    } else {
        xephyr_supports_flag(&xephyr_bin, "-resizeable")
    };
    let name_supported = xephyr_supports_flag(&xephyr_bin, "-name");
    let ascii_fallback_title = display::xephyr_ascii_fallback_title(disp);
    let utf8_window_title = display::resolve_xephyr_utf8_window_title(disp);
    if fullscreen {
        guard.log_line("[BİLGİ] Xephyr tam ekran (-fullscreen) modunda başlatılıyor.");
    } else if !resizeable_supported {
        guard.log_line(
            "[BİLGİ] Sistemdeki Xephyr -resizeable parametresini desteklemiyor; dinamik pencere boyutlandırma devre dışı.",
        );
    }
    let mut cmd = Command::new(&xephyr_bin);
    cmd.args(build_xephyr_args_with_options(
        disp,
        &guard.paths.xauthority,
        resolution,
        fullscreen,
        resizeable_supported,
        name_supported,
        &ascii_fallback_title,
    ));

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
    guard.xephyr_stderr_capture = Arc::new(Mutex::new(StderrCapture::default()));
    if let Some(stderr) = child.stderr.take() {
        let log_file = guard.log.as_ref().and_then(EngineLog::try_clone_file);
        guard.xephyr_stderr_reader = Some(forward_stderr(
            stderr,
            "Xephyr",
            log_file,
            Arc::clone(&guard.xephyr_stderr_capture),
        ));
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
                let mut cmd = Command::new(xlsclients);
                cmd.env("XAUTHORITY", &guard.paths.xauthority)
                    .env("DISPLAY", disp)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let probe = run_command_status_bounded(&mut cmd, Duration::from_secs(3));
                if matches!(probe, Some(s) if s.success()) {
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

    let xephyr_pid = child.id();
    guard.xephyr = Some(child);
    if !ready {
        guard.log_line(&format!(
            "[HATA] Xephyr {disp} için {} soketi zaman aşımında oluşturulmadı.",
            sock_path.display()
        ));
    } else if display::apply_xephyr_utf8_window_title(
        xephyr_pid,
        &ascii_fallback_title,
        &utf8_window_title,
    ) {
        guard.log_line(&format!(
            "[BİLGİ] Xephyr pencere başlığı UTF-8 (_NET_WM_NAME) olarak ayarlandı: {utf8_window_title}"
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

fn unmount_squashfuse_dir(mount_dir: &Path) {
    match fs::symlink_metadata(mount_dir) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(_) => {}
    }
    let run_unmount = |tool: &str, args: &[&str]| -> bool {
        let Some(bin) = find_in_path(tool) else {
            return false;
        };
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .arg(mount_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run_command_status_bounded(&mut cmd, Duration::from_secs(3)).is_some_and(|s| s.success())
    };
    let mut unmounted = false;
    for (tool, args) in [("fusermount3", &["-u"][..]), ("fusermount", &["-u"][..])] {
        if run_unmount(tool, args) {
            unmounted = true;
            break;
        }
    }
    if !unmounted {
        thread::sleep(Duration::from_millis(150));
        for (tool, args) in [
            ("fusermount3", &["-u", "-z"][..]),
            ("fusermount", &["-u", "-z"][..]),
            ("umount", &["-l"][..]),
        ] {
            if run_unmount(tool, args) {
                break;
            }
        }
    }
    let _ = fs::remove_dir(mount_dir);
}

fn parse_bwrap_version(output: &str) -> Option<(u32, u32, u32)> {
    let ver_token = output
        .split_whitespace()
        .find(|tok| tok.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = ver_token
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty());
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor, patch))
}

fn bwrap_help_supports_overlay(help_output: &str) -> bool {
    help_output.contains("--overlay-src") && help_output.contains("--overlay ")
}

fn bwrap_help_features(help_output: &str) -> BwrapFeatures {
    BwrapFeatures {
        disable_userns: help_output.contains("--disable-userns"),
        assert_userns_disabled: help_output.contains("--assert-userns-disabled"),
        tmp_overlay: help_output.contains("--overlay-src") && help_output.contains("--tmp-overlay"),
        multi_uid: false,
    }
}

fn read_bwrap_help(bwrap_bin: &Path) -> String {
    let Ok(out) = Command::new(bwrap_bin).arg("--help").output() else {
        return String::new();
    };
    let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
    combined.push_str(&String::from_utf8_lossy(&out.stderr));
    combined
}

fn bwrap_supports_overlay(bwrap_bin: &Path) -> bool {
    bwrap_help_supports_overlay(&read_bwrap_help(bwrap_bin))
}

fn probe_bwrap_features(bwrap_bin: &Path) -> BwrapFeatures {
    bwrap_help_features(&read_bwrap_help(bwrap_bin))
}

fn make_overlay_dirs_removable(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if meta.file_type().is_symlink()
        || !meta.file_type().is_dir()
        || meta.uid() != sys::current_euid()
    {
        return;
    }
    if (meta.mode() & 0o700) != 0o700 {
        let _ = fs::set_permissions(
            dir,
            fs::Permissions::from_mode((meta.mode() & 0o777) | 0o700),
        );
    }
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
            match fs::read_dir(dir) {
                Ok(rd) => rd,
                Err(_) => return,
            }
        }
    };
    for entry in entries.flatten() {
        let child = entry.path();
        if let Ok(child_meta) = fs::symlink_metadata(&child) {
            if !child_meta.file_type().is_symlink() && child_meta.file_type().is_dir() {
                make_overlay_dirs_removable(&child);
            }
        }
    }
}

fn remove_overlay_dir_checked_with_mountinfo(
    overlay_dir: &Path,
    mountinfo: Option<&str>,
) -> Result<(), String> {
    if let Some(raw) = mountinfo {
        if has_active_mount_under_in_mountinfo(raw, overlay_dir) {
            return Err(format!(
                "Aktif FUSE bağlaması bulunduğu için geçici OverlayFS dizini silinmedi: {}",
                overlay_dir.display()
            ));
        }
    }
    match fs::symlink_metadata(overlay_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink()
                || !meta.file_type().is_dir()
                || meta.uid() != sys::current_euid()
            {
                return Err(format!(
                    "Güvensiz geçici OverlayFS dizini reddedildi: {}",
                    overlay_dir.display()
                ));
            }
            make_overlay_dirs_removable(overlay_dir);
            fs::remove_dir_all(overlay_dir).map_err(|e| {
                format!(
                    "Önceki geçici OverlayFS dizini temizlenemedi ({}): {e}",
                    overlay_dir.display()
                )
            })
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Geçici OverlayFS dizini incelenemedi ({}): {err}",
            overlay_dir.display()
        )),
    }
}

fn remove_overlay_dir_checked(overlay_dir: &Path) -> Result<(), String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok();
    remove_overlay_dir_checked_with_mountinfo(overlay_dir, mountinfo.as_deref())
}

fn cleanup_overlay_dir(overlay_dir: &Path) {
    let _ = remove_overlay_dir_checked(overlay_dir);
}

fn prepare_overlay_dirs(overlay_dir: &Path) -> Result<(), String> {
    validate_cache_dir_no_symlink(overlay_dir, "overlay-session")?;
    remove_overlay_dir_checked(overlay_dir)?;
    sys::ensure_secure_dir(overlay_dir)?;
    sys::ensure_secure_dir(&overlay_dir.join("upper"))?;
    sys::ensure_secure_dir(&overlay_dir.join("work"))?;
    Ok(())
}

fn merge_etc_account_lines(base_raw: &str, guest_raw: &str, normalize_root_shell: bool) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = String::with_capacity(base_raw.len() + guest_raw.len() + 64);
    for raw_line in base_raw.lines().chain(guest_raw.lines()) {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            out.push_str(trimmed);
            out.push('\n');
            continue;
        }
        let key = trimmed.split(':').next().unwrap_or("");
        if key.is_empty() || !seen.insert(key.to_string()) {
            continue;
        }
        if normalize_root_shell
            && key == "root"
            && (trimmed.ends_with(":/usr/sbin/nologin") || trimmed.ends_with(":/sbin/nologin"))
        {
            if let Some((prefix, _)) = trimmed.rsplit_once(':') {
                out.push_str(prefix);
                out.push_str(":/bin/bash\n");
                continue;
            }
        }
        out.push_str(trimmed);
        out.push('\n');
    }
    out
}

fn seed_writable_overlay_etc(
    rootfs: &Path,
    share_dir: &Path,
    etc_upper: &Path,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    validate_cache_dir_no_symlink(etc_upper, "overlay-etc-upper")?;
    fs::create_dir_all(etc_upper)
        .map_err(|e| format!("Geçici /etc overlay dizini oluşturulamadı: {e}"))?;
    fs::set_permissions(etc_upper, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Geçici /etc overlay izinleri ayarlanamadı: {e}"))?;

    for (name, mode) in [
        ("passwd", 0o644u32),
        ("group", 0o644u32),
        ("shadow", 0o600u32),
    ] {
        let guest_src = share_dir.join("guest-etc").join(name);
        let guest_raw = fs::read_to_string(&guest_src).unwrap_or_default();
        let rootfs_src = rootfs.join("etc").join(name);
        let base_raw = match fs::symlink_metadata(&rootfs_src) {
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
                fs::read_to_string(&rootfs_src).unwrap_or_default()
            }
            _ => String::new(),
        };
        if base_raw.is_empty() && guest_raw.is_empty() {
            continue;
        }
        let merged = merge_etc_account_lines(&base_raw, &guest_raw, name == "passwd");
        let dst = etc_upper.join(name);
        if fs::symlink_metadata(&dst).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!(
                "Güvensiz symlink /etc overlay hedefi reddedildi: {}",
                dst.display()
            ));
        }
        fs::write(&dst, merged.as_bytes())
            .map_err(|e| format!("Geçici /etc/{name} yazılamadı: {e}"))?;
        fs::set_permissions(&dst, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("Geçici /etc/{name} izni ayarlanamadı: {e}"))?;
    }
    Ok(())
}

const FUSE_OVERLAY_CANDIDATE_DIRS: &[&str] = &[
    "etc", "usr", "var", "opt", "root", "bin", "sbin", "lib", "lib64",
];

/// Returns real (non-symlink), host-readable directories inside `rootfs` to expose via `fuse-overlayfs`.
/// Symlinks such as `/bin -> usr/bin` are skipped so they resolve through `/usr`, and `0700`
/// root-owned directories unreadable by host `euid` (such as `/root`) are skipped so they can
/// be masked cleanly inside `bwrap` without failing `fuse-overlayfs` mount startup.
fn collect_fuse_overlay_targets(rootfs: &Path) -> Vec<&'static str> {
    FUSE_OVERLAY_CANDIDATE_DIRS
        .iter()
        .copied()
        .filter(|name| {
            let dir = rootfs.join(name);
            fs::symlink_metadata(&dir)
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
                && fs::read_dir(&dir).is_ok()
        })
        .collect()
}

fn escape_fuse_overlay_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | ',' | ':') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn build_fuse_overlay_mount_option_with_squash(
    lower: &Path,
    upper: &Path,
    work: &Path,
    squash_ids: Option<(u32, u32)>,
) -> String {
    let mut opt = format!(
        "lowerdir={},upperdir={},workdir={}",
        escape_fuse_overlay_path(lower),
        escape_fuse_overlay_path(upper),
        escape_fuse_overlay_path(work),
    );
    if let Some((uid, gid)) = squash_ids {
        opt.push_str(&format!(",squash_to_uid={uid},squash_to_gid={gid}"));
    }
    opt
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_fuse_overlay_mount_option(lower: &Path, upper: &Path, work: &Path) -> String {
    build_fuse_overlay_mount_option_with_squash(lower, upper, work, None)
}

fn rootfs_has_unmapped_owner(rootfs: &Path, expected_uid: u32, expected_gid: u32) -> bool {
    let candidates = [
        "",
        "etc",
        "usr",
        "var",
        "var/lib",
        "var/lib/apt/lists",
        "opt",
    ];
    for rel in candidates {
        let target = if rel.is_empty() {
            rootfs.to_path_buf()
        } else {
            rootfs.join(rel)
        };
        let Ok(meta) = fs::symlink_metadata(&target) else {
            continue;
        };
        if !meta.file_type().is_symlink()
            && meta.is_dir()
            && (meta.uid() != expected_uid || meta.gid() != expected_gid)
        {
            return true;
        }
    }
    false
}

/// Decodes Linux `/proc/self/mountinfo` octal escapes (`\040`, `\011`, `\012`, `\134`, etc.).
fn unescape_mountinfo_field(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|&b| (b'0'..=b'7').contains(&b))
        {
            let val =
                ((bytes[i + 1] - b'0') << 6) | ((bytes[i + 2] - b'0') << 3) | (bytes[i + 3] - b'0');
            out.push(val);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_path_mounted_in_mountinfo(mountinfo: &str, target: &Path) -> bool {
    mountinfo.lines().any(|line| {
        line.split_whitespace()
            .nth(4)
            .is_some_and(|mp| Path::new(&unescape_mountinfo_field(mp)) == target)
    })
}

pub(crate) fn has_active_mount_under_in_mountinfo(mountinfo: &str, dir: &Path) -> bool {
    mountinfo.lines().any(|line| {
        line.split_whitespace()
            .nth(4)
            .is_some_and(|mp| Path::new(&unescape_mountinfo_field(mp)).starts_with(dir))
    })
}

fn is_path_currently_mounted(target: &Path) -> bool {
    fs::read_to_string("/proc/self/mountinfo")
        .map(|raw| is_path_mounted_in_mountinfo(&raw, target))
        .unwrap_or(false)
}

/// Unmounts a single `fuse-overlayfs` mountpoint and verifies it is no longer mounted.
fn unmount_fuse_overlay_dir(mount_dir: &Path) -> bool {
    match fs::symlink_metadata(mount_dir) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => {}
    }
    if !is_path_currently_mounted(mount_dir) {
        return true;
    }
    let run_unmount = |tool: &str, args: &[&str]| -> bool {
        let Some(bin) = find_in_path(tool) else {
            return false;
        };
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .arg(mount_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run_command_status_bounded(&mut cmd, Duration::from_secs(3)).is_some_and(|s| s.success())
    };
    for (tool, args) in [("fusermount3", &["-u"][..]), ("fusermount", &["-u"][..])] {
        if run_unmount(tool, args) && !is_path_currently_mounted(mount_dir) {
            return true;
        }
    }
    thread::sleep(Duration::from_millis(150));
    for (tool, args) in [
        ("fusermount3", &["-u", "-z"][..]),
        ("fusermount", &["-u", "-z"][..]),
        ("umount", &["-l"][..]),
    ] {
        if run_unmount(tool, args) && !is_path_currently_mounted(mount_dir) {
            return true;
        }
    }
    !is_path_currently_mounted(mount_dir)
}

/// Unmounts all `fuse-overlayfs` mountpoints in reverse order and returns any that remain mounted.
pub(crate) fn unmount_all_fuse_overlays(mounts: &[PathBuf]) -> Vec<PathBuf> {
    let mut stuck = Vec::new();
    for mnt in mounts.iter().rev() {
        if !unmount_fuse_overlay_dir(mnt) {
            stuck.push(mnt.clone());
        }
    }
    stuck
}

pub(crate) fn read_persisted_fuse_mounts(path: &Path) -> Vec<PathBuf> {
    sys::read_secure_to_string_if_exists(path)
        .ok()
        .flatten()
        .map(|raw| {
            raw.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn write_persisted_fuse_mounts(path: &Path, mounts: &[PathBuf]) -> Result<(), String> {
    let mut buf = String::new();
    for mnt in mounts {
        buf.push_str(&mnt.to_string_lossy());
        buf.push('\n');
    }
    sys::write_secure_file(path, buf.as_bytes())
}

#[cfg_attr(not(test), allow(dead_code))]
fn prepare_fuse_overlay_mounts(
    rootfs: &Path,
    overlay_dir: &Path,
    fuse_overlayfs_bin: &Path,
    persisted_mounts_file: Option<&Path>,
) -> Result<Vec<(PathBuf, String)>, String> {
    prepare_fuse_overlay_mounts_with_share(
        rootfs,
        None,
        overlay_dir,
        fuse_overlayfs_bin,
        persisted_mounts_file,
    )
}

fn prepare_fuse_overlay_mounts_with_share(
    rootfs: &Path,
    share_dir: Option<&Path>,
    overlay_dir: &Path,
    fuse_overlayfs_bin: &Path,
    persisted_mounts_file: Option<&Path>,
) -> Result<Vec<(PathBuf, String)>, String> {
    let targets = collect_fuse_overlay_targets(rootfs);
    if targets.is_empty() {
        return Err("RootFS içinde yazılabilir yapılacak geçerli sistem dizini bulunamadı.".into());
    }
    validate_cache_dir_no_symlink(overlay_dir, "overlay-session")?;
    remove_overlay_dir_checked(overlay_dir)?;
    sys::ensure_secure_dir(overlay_dir)?;

    let rollback_mounts = |mounted: &[(PathBuf, String)]| {
        let mnt_paths: Vec<PathBuf> = mounted.iter().map(|(p, _)| p.clone()).collect();
        let stuck = unmount_all_fuse_overlays(&mnt_paths);
        if let Some(mf) = persisted_mounts_file {
            if stuck.is_empty() {
                let _ = fs::remove_file(mf);
            } else {
                let _ = write_persisted_fuse_mounts(mf, &stuck);
            }
        }
    };

    let mut mounted: Vec<(PathBuf, String)> = Vec::new();
    for name in targets {
        let lower = rootfs.join(name);
        let base = overlay_dir.join(name);
        let upper = base.join("upper");
        let work = base.join("work");
        let merged = base.join("merged");
        if let Err(err) = sys::ensure_secure_dir(&base)
            .and_then(|()| sys::ensure_secure_dir(&upper))
            .and_then(|()| sys::ensure_secure_dir(&work))
            .and_then(|()| sys::ensure_secure_dir(&merged))
        {
            rollback_mounts(&mounted);
            return Err(format!(
                "fuse-overlayfs dizini hazırlanamadı ({name}): {err}"
            ));
        }
        if name == "etc" {
            if let Some(sd) = share_dir {
                if let Err(err) = seed_writable_overlay_etc(rootfs, sd, &upper) {
                    rollback_mounts(&mounted);
                    return Err(err);
                }
            }
        }
        let opt = build_fuse_overlay_mount_option_with_squash(
            &lower,
            &upper,
            &work,
            Some((sys::current_euid(), sys::current_egid())),
        );
        let mut child = match Command::new(fuse_overlayfs_bin)
            .args(["-o", &opt])
            .arg(&merged)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                rollback_mounts(&mounted);
                return Err(format!("fuse-overlayfs çalıştırılamadı (/{name}): {err}"));
            }
        };
        let stderr_reader = child.stderr.take().map(|mut pipe| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                String::from_utf8_lossy(&buf).trim().to_string()
            })
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        match status {
            Some(st) if st.success() => {
                mounted.push((merged, format!("/{name}")));
                if let Some(mf) = persisted_mounts_file {
                    let mnt_paths: Vec<PathBuf> = mounted.iter().map(|(p, _)| p.clone()).collect();
                    let _ = write_persisted_fuse_mounts(mf, &mnt_paths);
                }
            }
            Some(st) => {
                let detail = stderr_reader
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                rollback_mounts(&mounted);
                return Err(format!(
                    "fuse-overlayfs bağlama başarısız (/{name}): {}",
                    if detail.is_empty() {
                        st.to_string()
                    } else {
                        detail
                    }
                ));
            }
            None => {
                rollback_mounts(&mounted);
                return Err(format!(
                    "fuse-overlayfs bağlama zaman aşımına uğradı (/{name}, 10s)."
                ));
            }
        }
    }
    Ok(mounted)
}

fn validate_bwrap_binary(bwrap_bin: &Path, guard: &mut RuntimeGuard) -> Result<(), i32> {
    if let Ok(sym_meta) = fs::symlink_metadata(bwrap_bin) {
        if (sym_meta.mode() & 0o4000) != 0 {
            guard.log_line(&format!(
                "[HATA] Güvenlik nedeniyle setuid-root bwrap ikilisi reddedildi: {}",
                bwrap_bin.display()
            ));
            return Err(1);
        }
    }
    let meta = match fs::metadata(bwrap_bin) {
        Ok(m) => m,
        Err(err) => {
            guard.log_line(&format!(
                "[HATA] bwrap ikilisi incelenemedi ({}): {err}",
                bwrap_bin.display()
            ));
            return Err(sys::EXIT_MISSING_TOOL_OR_XEPHYR);
        }
    };
    if (meta.mode() & 0o4000) != 0 {
        guard.log_line(&format!(
            "[HATA] Güvenlik nedeniyle setuid-root bwrap ikilisi reddedildi: {}",
            bwrap_bin.display()
        ));
        return Err(1);
    }
    if let Ok(out) = Command::new(bwrap_bin).arg("--version").output() {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if let Some(ver) = parse_bwrap_version(&stdout) {
                if ver < (0, 12, 0) {
                    guard.log_line(&format!(
                        "[UYARI] Eski Bubblewrap sürümü algılandı ({}.{}.{} < 0.12.0). Güvenlik yamaları için Bubblewrap >= 0.12.0 önerilir.",
                        ver.0, ver.1, ver.2
                    ));
                }
            }
        }
    }
    Ok(())
}

fn validate_cache_dir_no_symlink(dir: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "Güvensiz symlink önbellek dizini reddedildi ({label}): {}",
                    dir.display()
                ));
            }
            if !meta.is_dir() {
                return Err(format!(
                    "Önbellek yolu bir dizin değil ({label}): {}",
                    dir.display()
                ));
            }
            if meta.uid() != sys::current_euid() {
                return Err(format!(
                    "Önbellek dizini sahibi uyuşmuyor ({label}: uid={}): {}",
                    meta.uid(),
                    dir.display()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "Önbellek dizini incelenemedi ({label}, {}): {err}",
            dir.display()
        )),
    }
}

fn build_squashfuse_args(
    squashfs_path: &Path,
    mount_dir: &Path,
    writable_rootfs: bool,
    euid: u32,
    egid: u32,
) -> Vec<std::ffi::OsString> {
    let mut args = Vec::with_capacity(4);
    if writable_rootfs {
        args.push(std::ffi::OsString::from("-o"));
        args.push(std::ffi::OsString::from(format!("uid={euid},gid={egid}")));
    }
    args.push(squashfs_path.as_os_str().to_os_string());
    args.push(mount_dir.as_os_str().to_os_string());
    args
}

fn prepare_squashfs_rootfs(
    squashfs_path: &Path,
    writable_rootfs: bool,
    guard: &mut RuntimeGuard,
) -> Result<PathBuf, i32> {
    let fuse_available = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/fuse")
        .is_ok();
    if fuse_available {
        if let Some(squashfuse_bin) = find_in_path("squashfuse") {
            let mount_dir = guard.paths.runtime_dir.join("rootfs-mnt");
            unmount_squashfuse_dir(&mount_dir);
            if sys::ensure_secure_dir(&mount_dir).is_ok() {
                let mut cmd = Command::new(&squashfuse_bin);
                cmd.args(build_squashfuse_args(
                    squashfs_path,
                    &mount_dir,
                    writable_rootfs,
                    sys::current_euid(),
                    sys::current_egid(),
                ))
                .stdout(Stdio::null())
                .stderr(Stdio::null());
                let status = run_command_status_bounded(&mut cmd, Duration::from_secs(10));
                if matches!(status, Some(s) if s.success()) && validate_rootfs_dir(&mount_dir) {
                    guard.squashfuse_mount = Some(mount_dir.clone());
                    guard.log_line(&format!(
                        "[BİLGİ] Gömülü SquashFS RootFS bağlandı (squashfuse{}): {}",
                        if writable_rootfs {
                            ", uid/gid eşlemeli"
                        } else {
                            ""
                        },
                        squashfs_path.display()
                    ));
                    return Ok(mount_dir);
                }
                unmount_squashfuse_dir(&mount_dir);
            }
        }
    }

    let Some(unsquashfs_bin) = find_in_path("unsquashfs") else {
        guard.log_line(
            "[HATA] SquashFS RootFS açılamadı: ne /dev/fuse + squashfuse ne de unsquashfs kullanılabilir.",
        );
        return Err(sys::EXIT_MISSING_ROOTFS);
    };

    let meta = match fs::metadata(squashfs_path) {
        Ok(m) => m,
        Err(err) => {
            guard.log_line(&format!(
                "[HATA] SquashFS imajı okunamadı ({}): {err}",
                squashfs_path.display()
            ));
            return Err(sys::EXIT_MISSING_ROOTFS);
        }
    };
    let stamp = format!("{}:{}\n", meta.len(), meta.mtime());
    let extracted_dir = guard.paths.log_dir.join("rootfs-extracted");
    let tmp_dir = guard.paths.log_dir.join(".rootfs-extracted.tmp");
    if let Err(err) = validate_cache_dir_no_symlink(&extracted_dir, "rootfs-extracted") {
        guard.log_line(&format!("[HATA] {err}"));
        return Err(1);
    }
    if let Err(err) = validate_cache_dir_no_symlink(&tmp_dir, ".rootfs-extracted.tmp") {
        guard.log_line(&format!("[HATA] {err}"));
        return Err(1);
    }
    let stamp_path = extracted_dir.join(".safebox-squashfs-stamp");
    let cached_stamp = match sys::read_secure_to_string_if_exists(&stamp_path) {
        Ok(val) => val,
        Err(err) => {
            guard.log_line(&format!(
                "[HATA] SquashFS önbellek damgası güvenli biçimde okunamadı: {err}"
            ));
            return Err(1);
        }
    };
    if validate_rootfs_dir(&extracted_dir) && cached_stamp.as_deref() == Some(stamp.as_str()) {
        guard.log_line(&format!(
            "[BİLGİ] Yerel önbellekten açılmış SquashFS RootFS kullanılıyor: {}",
            extracted_dir.display()
        ));
        return Ok(extracted_dir);
    }

    match sys::available_disk_space_bytes(&guard.paths.log_dir) {
        Ok(free_bytes) if free_bytes >= MIN_UNSQUASHFS_FREE_BYTES => {}
        Ok(free_bytes) => {
            guard.log_line(&format!(
                "[HATA] SquashFS açılımı için yetersiz boş disk alanı (kullanılabilir: {} MiB, gereken: {} MiB).",
                free_bytes / (1024 * 1024),
                MIN_UNSQUASHFS_FREE_BYTES / (1024 * 1024)
            ));
            return Err(sys::EXIT_MISSING_ROOTFS);
        }
        Err(err) => {
            guard.log_line(&format!(
                "[HATA] SquashFS açılımı öncesi boş disk alanı denetlenemedi: {err}"
            ));
            return Err(sys::EXIT_MISSING_ROOTFS);
        }
    }

    guard.log_line(&format!(
        "[BİLGİ] /dev/fuse veya squashfuse kullanılamıyor; yerel SquashFS imajı unsquashfs ile açılıyor ({})...",
        squashfs_path.display()
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    let mut child = match Command::new(unsquashfs_bin)
        .args(["-f", "-no-xattrs", "-d"])
        .arg(&tmp_dir)
        .arg(squashfs_path)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            guard.log_line(&format!("[HATA] unsquashfs çalıştırılamadı: {err}"));
            return Err(sys::EXIT_MISSING_ROOTFS);
        }
    };
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).trim().to_string()
        })
    });
    let exit_status = loop {
        if let Some(sig) = sys::take_received_signal() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&tmp_dir);
            guard.log_line(&format!(
                "[BİLGİ] unsquashfs işlemi sonlandırma sinyali ({sig}) nedeniyle iptal edildi."
            ));
            return Err(128 + sig);
        }
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(err);
            }
        }
    };
    let detail = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    match exit_status {
        Ok(st) if st.success() && validate_rootfs_dir(&tmp_dir) => {
            let _ = fs::write(tmp_dir.join(".safebox-squashfs-stamp"), stamp.as_bytes());
            if let Err(err) =
                rootfs_mgmt::atomic_replace_rootfs(&extracted_dir, &tmp_dir, validate_rootfs_dir)
            {
                let _ = fs::remove_dir_all(&tmp_dir);
                guard.log_line(&format!(
                    "[HATA] Açılan SquashFS dizini atomik olarak yerleştirilemedi ({}): {err}",
                    extracted_dir.display()
                ));
                return Err(sys::EXIT_MISSING_ROOTFS);
            }
            Ok(extracted_dir)
        }
        Ok(st) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            guard.log_line(&format!(
                "[HATA] unsquashfs başarısız oldu ({st}): {detail}"
            ));
            Err(sys::EXIT_MISSING_ROOTFS)
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&tmp_dir);
            guard.log_line(&format!("[HATA] unsquashfs izlenemedi: {err}"));
            Err(sys::EXIT_MISSING_ROOTFS)
        }
    }
}

pub(crate) fn run_engine(mut cfg: SandboxConfig) -> i32 {
    let paths = RuntimePaths::from_env();
    if let Err(e) = ensure_runtime_dirs(&paths) {
        crate::safe_eprintln!("[HATA] Çalışma dizinleri oluşturulamadı: {e}");
        return 1;
    }

    if cfg.mode == SandboxMode::Rootfs && !validate_rootfs_with_share(&cfg.rootfs, &cfg.share_dir) {
        log_early_error(
            &paths.engine_log,
            &format!(
                "[HATA] RootFS eksik, bozuk veya temel bileşenler eksik: {}",
                cfg.rootfs.display()
            ),
        );
        return sys::EXIT_MISSING_ROOTFS;
    }

    let lock_file = match sys::open_secure_lock_file(&paths.lock_file) {
        Ok(f) => f,
        Err(e) => {
            log_early_error(
                &paths.engine_log,
                &format!("[HATA] Kilit dosyası açılamadı: {e}"),
            );
            return 1;
        }
    };

    let mut acquired_lock = false;
    for attempt in 0..3 {
        match sys::try_flock_exclusive(&lock_file) {
            Ok(true) => {
                acquired_lock = true;
                break;
            }
            Ok(false) if attempt < 2 => {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(false) => break,
            Err(e) => {
                log_early_error(&paths.engine_log, &format!("[HATA] Kilit alınamadı: {e}"));
                return 1;
            }
        }
    }
    if !acquired_lock {
        log_early_error(
            &paths.engine_log,
            "[HATA] SafeBox zaten çalışıyor. Aynı anda birden fazla oturum açılamaz.",
        );
        return sys::EXIT_ALREADY_RUNNING;
    }

    stop_user_scope();
    for stale in [
        &paths.bwrap_json,
        &paths.state_json,
        &paths.seccomp_bpf,
        &paths.xauthority,
        &paths.xephyr_closed_flag,
    ] {
        if let Err(e) = sys::remove_file_if_exists(stale) {
            log_early_error(
                &paths.engine_log,
                &format!(
                    "[HATA] Eski çalışma zamanı dosyası temizlenemedi ({}): {e}",
                    stale.display()
                ),
            );
            return 1;
        }
    }

    let mut guard = RuntimeGuard::new(paths.clone());
    guard.log = match EngineLog::open_truncate(&paths.engine_log) {
        Ok(log) => Some(log),
        Err(e) => {
            crate::safe_eprintln!("[HATA] Günlük dosyası açılamadı: {e}");
            return 1;
        }
    };
    if let Err(e) =
        sys::write_secure_file(&paths.pid_file, format!("{}\n", process::id()).as_bytes())
    {
        guard.log_line(&format!("[HATA] PID dosyası yazılamadı: {e}"));
        return 1;
    }
    guard.session_started = true;
    let ts = sys::formatted_timestamp();
    guard.log_line(&format!(
        "=== [{ts}] SafeBox Engine v{VERSION} Başlatılıyor ==="
    ));

    if cfg.mode == SandboxMode::Rootfs && !validate_rootfs_dir(&cfg.rootfs) {
        let squashfs_source = if is_squashfs_image(&cfg.rootfs) {
            Some(cfg.rootfs.clone())
        } else {
            find_bundled_squashfs(&cfg.share_dir)
        };
        let Some(squashfs_path) = squashfs_source else {
            guard.log_line(&format!(
                "[HATA] RootFS veya SquashFS imajı bulunamadı: {}",
                cfg.rootfs.display()
            ));
            return sys::EXIT_MISSING_ROOTFS;
        };
        match prepare_squashfs_rootfs(&squashfs_path, cfg.effective_writable_rootfs(), &mut guard) {
            Ok(mounted_or_extracted) => cfg.rootfs = mounted_or_extracted,
            Err(code) => return code,
        }
    }

    if let Err(error) = clear_import_files(&paths) {
        guard.log_line(&format!(
            "[HATA] Önceki dosya aktarım kopyası temizlenemedi: {error}"
        ));
        return 1;
    }
    if cfg.quarantine_export {
        if let Err(error) =
            quarantine::prepare_quarantine_staging_dir(&paths.quarantine_staging_dir)
        {
            guard.log_line(&format!("[HATA] {error}"));
            return 1;
        }
        guard.quarantine_export_enabled = true;
    } else {
        quarantine::cleanup_quarantine_staging_dir(&paths.quarantine_staging_dir);
    }
    let staged_imports = if !cfg.import_files.is_empty() {
        match stage_import_files(&cfg.import_files, &paths) {
            Ok(staged) => {
                for (_, guest_name) in &staged {
                    guard.log_line(&format!(
                        "[BİLGİ] Dosya salt okunur ve geçici olarak aktarıldı: {guest_name}"
                    ));
                }
                staged
            }
            Err(error) => {
                guard.log_line(&format!("[HATA] Dosya aktarımı başarısız: {error}"));
                return 1;
            }
        }
    } else {
        Vec::new()
    };

    if let Err(e) = sys::install_signal_handlers() {
        guard.log_line(&format!("[UYARI] Sinyal işleyici kurulamadı: {e}"));
    }

    if let Err(code) = validate_share_and_etc(&mut guard, &cfg.share_dir) {
        return code;
    }

    if let Err(display_err) = display::backend_for(cfg.display_backend).validate_launch() {
        guard.log_line(&format!("[HATA] {display_err}"));
        return match display_err {
            display::DisplayLaunchError::Unsupported { .. } => sys::EXIT_INVALID_ARGS,
            display::DisplayLaunchError::MissingTool(_) => sys::EXIT_MISSING_TOOL_OR_XEPHYR,
            display::DisplayLaunchError::NoFreeDisplay
            | display::DisplayLaunchError::StartFailed(_) => sys::EXIT_NO_DISPLAY,
        };
    }

    for req_bin in ["Xephyr", "bwrap"] {
        if find_in_path(req_bin).is_none() {
            guard.log_line(&format!(
                "[HATA] Gerekli sistem aracı bulunamadı: {req_bin}"
            ));
            return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
        }
    }
    let Some(bwrap_bin) = find_in_path("bwrap") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: bwrap");
        return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
    };
    if let Err(code) = validate_bwrap_binary(&bwrap_bin, &mut guard) {
        return code;
    }

    let bwrap_features = probe_bwrap_features(&bwrap_bin);
    let unmapped_owner = if cfg.effective_writable_rootfs() {
        rootfs_has_unmapped_owner(&cfg.rootfs, sys::current_euid(), sys::current_egid())
    } else {
        false
    };
    let use_native_bwrap_overlay = bwrap_supports_overlay(&bwrap_bin) && !unmapped_owner;
    let mut multi_uid_spec: Option<MultiUidSpec> = None;
    if cfg.experimental_sudo {
        if cfg.mode != SandboxMode::Rootfs {
            guard.log_line(
                "[HATA] Deneysel yükseltilmiş yetki (sudo) yalnızca Tam İzole RootFS modunda kullanılabilir.",
            );
            return sys::EXIT_INVALID_ARGS;
        }
        match detect_multi_uid_support() {
            Ok(spec) => {
                if !use_native_bwrap_overlay {
                    guard.log_line(
                        "[UYARI] fuse-overlayfs yedek motoru ile Multi-UID deneysel sudo birlikte çalışırken alt kullanıcı (_apt vb.) izin/chown kısıtları yaşanabilir; oturum güvenli tek-UID sarmalayıcısına geçiriliyor. Tam Multi-UID yazılabilir katman için bwrap >= 0.9 (--overlay-src) önerilir.",
                    );
                } else {
                    guard.log_line(&format!(
                        "[BİLGİ] Multi-UID kullanıcı ad alanı etkinleştiriliyor (newuidmap/newgidmap, subuid={}:{}, subgid={}:{}).",
                        spec.subuid_start, spec.subuid_count, spec.subgid_start, spec.subgid_count
                    ));
                    if cfg.effective_writable_rootfs() && bwrap_features.tmp_overlay {
                        guard.log_line(
                            "[BİLGİ] Multi-UID yazılabilir katman bellek içi --tmp-overlay ile başlatılıyor.",
                        );
                    }
                    multi_uid_spec = Some(spec);
                }
            }
            Err(reason) => {
                guard.log_line(&format!(
                    "[UYARI] Multi-UID kullanıcı ad alanı kullanılamıyor ({reason}); güvenli tek-UID sarmalayıcısına düşülüyor."
                ));
            }
        }
    }

    let mut fuse_overlay_binds: Vec<(PathBuf, String)> = Vec::new();
    if cfg.effective_writable_rootfs() {
        if cfg.mode != SandboxMode::Rootfs {
            guard.log_line(
                "[HATA] Deneysel yazılabilir sistem katmanı yalnızca Tam İzole RootFS modunda kullanılabilir.",
            );
            return sys::EXIT_INVALID_ARGS;
        }
        if cfg.experimental_sudo && !cfg.experimental_writable {
            guard.log_line(
                "[BİLGİ] Sanal alan içi tam yetki (guest root / sudo) için geçici yazılabilir sistem katmanı (OverlayFS) otomatik etkinleştirildi.",
            );
        }
        if use_native_bwrap_overlay {
            if multi_uid_spec.is_some() && bwrap_features.tmp_overlay {
                if let Err(err) =
                    validate_cache_dir_no_symlink(&paths.overlay_dir, "overlay-session")
                        .and_then(|()| remove_overlay_dir_checked(&paths.overlay_dir))
                {
                    guard.log_line(&format!(
                        "[HATA] Önceki geçici OverlayFS dizini doğrulanamadı/temizlenemedi: {err}"
                    ));
                    return 1;
                }
                guard.overlay_dir = Some(paths.overlay_dir.clone());
                guard.log_line(
                    "[BİLGİ] Yazılabilir sistem katmanı etkinleştirildi (motor: bwrap --tmp-overlay).",
                );
            } else {
                if let Err(err) = prepare_overlay_dirs(&paths.overlay_dir).and_then(|()| {
                    seed_writable_overlay_etc(
                        &cfg.rootfs,
                        &cfg.share_dir,
                        &paths.overlay_dir.join("upper/etc"),
                    )
                }) {
                    guard.log_line(&format!(
                        "[HATA] Geçici OverlayFS dizinleri hazırlanamadı: {err}"
                    ));
                    return 1;
                }
                guard.overlay_dir = Some(paths.overlay_dir.clone());
                guard.log_line(
                    "[BİLGİ] Yazılabilir sistem katmanı etkinleştirildi (motor: bwrap --overlay).",
                );
            }
        } else {
            if unmapped_owner {
                guard.log_line(
                    "[BİLGİ] RootFS dizini farklı bir sahip UID/GID taşıyor; kullanıcı ad alanında yazılabilir katman için fuse-overlayfs (squash_to_uid/gid) kullanılacak.",
                );
            }
            let Some(fuse_overlayfs_bin) = find_in_path("fuse-overlayfs") else {
                if unmapped_owner {
                    guard.log_line(
                        "[HATA] RootFS dizini farklı bir kullanıcıya ait olduğu için bwrap --overlay copy-up yapamaz ve 'fuse-overlayfs' bulunamadı. Kurulum: sudo apt install fuse-overlayfs (Debian/Pardus/Ubuntu) veya sudo pacman -S fuse-overlayfs (Arch).",
                    );
                } else {
                    guard.log_line(
                        "[HATA] Eski bwrap (--overlay-src yok) algılandı ve yedek motor 'fuse-overlayfs' bulunamadı. Kurulum: sudo apt install fuse-overlayfs (Debian/Pardus/Ubuntu) veya sudo pacman -S fuse-overlayfs (Arch).",
                    );
                }
                return 1;
            };
            if fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("/dev/fuse")
                .is_err()
            {
                guard.log_line(
                    "[HATA] fuse-overlayfs yedek motoru için /dev/fuse erişilebilir değil (fuse3 paketini ve FUSE çekirdek modülünü kontrol edin).",
                );
                return 1;
            }
            let stale_mounts = read_persisted_fuse_mounts(&paths.fuse_overlay_mounts_file);
            let stuck = unmount_all_fuse_overlays(&stale_mounts);
            if !stuck.is_empty() {
                guard.log_line(&format!(
                    "[HATA] Önceki fuse-overlayfs bağlaması ayrılamadı ({}); yeni oturum başlatılmadı.",
                    stuck[0].display()
                ));
                return 1;
            }
            match prepare_fuse_overlay_mounts_with_share(
                &cfg.rootfs,
                Some(&cfg.share_dir),
                &paths.overlay_dir,
                &fuse_overlayfs_bin,
                Some(&paths.fuse_overlay_mounts_file),
            ) {
                Ok(binds) => {
                    let mnt_paths: Vec<PathBuf> = binds.iter().map(|(p, _)| p.clone()).collect();
                    guard.fuse_overlay_mounts = mnt_paths;
                    guard.overlay_dir = Some(paths.overlay_dir.clone());
                    fuse_overlay_binds = binds;
                    guard.log_line(
                        "[BİLGİ] Yazılabilir sistem katmanı etkinleştirildi (motor: fuse-overlayfs).",
                    );
                }
                Err(err) => {
                    guard.log_line(&format!("[HATA] {err}"));
                    return 1;
                }
            }
        }
        guard.log_line(
            "[UYARI] Geçici yazılabilir sistem katmanı (OverlayFS) etkin; oturum kapanınca tüm sistem değişiklikleri silinecek.",
        );
    }

    let Some(taskset_bin) = find_in_path("taskset") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: taskset");
        return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
    };
    if cfg.mode == SandboxMode::Host {
        for dbus_bin in ["dbus-daemon", "dbus-run-session"] {
            if find_in_path(dbus_bin).is_none() {
                if dbus_bin == "dbus-daemon"
                    && (find_in_path("dbus-broker-launch").is_some()
                        || find_in_path("dbus-broker").is_some())
                {
                    guard.log_line(
                        "[HATA] Gerekli sistem aracı bulunamadı: dbus-daemon (dbus-broker algılandı, ancak SafeBox D-Bus yalıtımı için dbus-daemon paketi gereklidir).",
                    );
                } else {
                    guard.log_line(&format!(
                        "[HATA] Gerekli sistem aracı bulunamadı: {dbus_bin}"
                    ));
                }
                return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
            }
        }
    }
    let Some(systemd_run_bin) = find_in_path("systemd-run") else {
        guard.log_line("[HATA] Gerekli sistem aracı bulunamadı: systemd-run");
        guard.log_line("[HATA] Güvenlik politikası (Cgroup/systemd-run) uygulanamadığı için başlatma iptal edildi.");
        return sys::EXIT_CGROUP_POLICY_FAILED;
    };

    let host_cpus = sys::online_cpu_count();
    let host_ram_mb = crate::config::host_total_ram_mb();
    let (clamped_cpu, effective_ram_mb, cpu_clamped, ram_clamped) =
        crate::config::clamp_resource_limits(cfg.cpu_cores, cfg.ram_mb, host_cpus, host_ram_mb);
    if cpu_clamped {
        guard.log_line(&format!(
            "[UYARI] İstenen CPU çekirdek sayısı ({}) sistem sınırını ({host_cpus}) aşıyor; {clamped_cpu} çekirdek olarak sınırlandı.",
            cfg.cpu_cores
        ));
    }
    if ram_clamped {
        let host_label = host_ram_mb
            .map(|mb| format!("{mb} MB"))
            .unwrap_or_else(|| "sistem sınırı".to_string());
        guard.log_line(&format!(
            "[UYARI] İstenen bellek sınırı ({} MB) sistem sınırını ({host_label}) aşıyor; {effective_ram_mb} MB olarak sınırlandı.",
            cfg.ram_mb
        ));
    }
    cfg.cpu_cores = clamped_cpu;
    cfg.ram_mb = effective_ram_mb;
    cfg.ram_gb = effective_ram_mb.div_ceil(1024).max(1);

    let (effective_cores, cpu_affinity) =
        resolve_cpu_affinity(Path::new("/proc/self/status"), cfg.cpu_cores, host_cpus);

    let guest_hostname = if cfg.identity_mask {
        match mock::generate_ephemeral_hostname() {
            Ok(host) => {
                guard.log_line(&format!(
                    "[BİLGİ] Kimlik/iz maskeleme etkin (hostname={host}, TZ=UTC, LANG=C.UTF-8)."
                ));
                host
            }
            Err(e) => {
                guard.log_line(&format!("[HATA] Rastgele hostname oluşturulamadı: {e}"));
                return 1;
            }
        }
    } else {
        DEFAULT_HOSTNAME.to_string()
    };

    if let Err(e) = mock::write_mock_environment_with_ram_mb(
        &paths,
        effective_ram_mb,
        effective_cores,
        &guest_hostname,
    ) {
        guard.log_line(&format!("[HATA] Mock ortam dosyaları yazılamadı: {e}"));
        return 1;
    }

    let Some(disp) = find_free_display() else {
        guard.log_line("[HATA] Boş X11 ekranı bulunamadı!");
        return sys::EXIT_NO_DISPLAY;
    };
    guard.target_disp = Some(disp.clone());

    if let Err(e) = write_session_xauthority_for_host(&paths.xauthority, &disp, &guest_hostname) {
        guard.log_line(&format!("[HATA] Xauthority dosyası oluşturulamadı: {e}"));
        return 1;
    }

    if cfg.seccomp {
        let block_inet_sockets = cfg.strict_seccomp && !cfg.net;
        if cfg.strict_seccomp && cfg.net {
            guard.log_line(
                "[UYARI] Ek Sıkı Seccomp (AF_INET/AF_INET6 engeli) ağ erişimi açıkken uygulanmaz; standart Seccomp filtresi kullanılıyor.",
            );
        }
        let seccomp_opts = seccomp::SeccompOptions { block_inet_sockets };
        match seccomp::write_current_arch_bpf_with_options(&paths.seccomp_bpf, seccomp_opts) {
            Ok(()) => {
                if block_inet_sockets {
                    guard.log_line(
                        "[BİLGİ] Ek Sıkı Seccomp BPF filtresi etkinleştirildi (AF_INET/AF_INET6 engelli).",
                    );
                } else {
                    guard.log_line("[BİLGİ] Seccomp BPF filtresi etkinleştirildi.");
                }
            }
            Err(e) => {
                guard.log_line(&format!("[HATA] Seccomp BPF filtresi oluşturulamadı: {e}"));
                return sys::EXIT_SECCOMP_FAILED;
            }
        }
    } else {
        guard.log_line("[UYARI] Seccomp BPF filtresi kullanıcı tercihiyle devre dışı bırakıldı.");
    }

    let single_uid_features = BwrapFeatures {
        multi_uid: false,
        ..bwrap_features
    };
    let (bwrap_args, fallback_bwrap_args) = if multi_uid_spec.is_some() {
        let multi_features = BwrapFeatures {
            multi_uid: true,
            ..bwrap_features
        };
        let primary = match build_bwrap_args_with_options(
            &cfg,
            &paths,
            &disp,
            &guest_hostname,
            multi_features,
            &fuse_overlay_binds,
            &staged_imports,
            &mut guard.log,
        ) {
            Ok(args) => args,
            Err(error) => {
                guard.log_line(&format!(
                    "[HATA] Sandbox mount layout oluşturulamadı: {error}"
                ));
                return 1;
            }
        };
        let mut no_log = None;
        let fallback = match build_bwrap_args_with_options(
            &cfg,
            &paths,
            &disp,
            &guest_hostname,
            single_uid_features,
            &fuse_overlay_binds,
            &staged_imports,
            &mut no_log,
        ) {
            Ok(args) => args,
            Err(error) => {
                guard.log_line(&format!(
                    "[HATA] Sandbox yedek mount layout oluşturulamadı: {error}"
                ));
                return 1;
            }
        };
        (primary, Some(fallback))
    } else {
        let primary = match build_bwrap_args_with_options(
            &cfg,
            &paths,
            &disp,
            &guest_hostname,
            single_uid_features,
            &fuse_overlay_binds,
            &staged_imports,
            &mut guard.log,
        ) {
            Ok(args) => args,
            Err(error) => {
                guard.log_line(&format!(
                    "[HATA] Sandbox mount layout oluşturulamadı: {error}"
                ));
                return 1;
            }
        };
        (primary, None)
    };

    let self_exe = match env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            guard.log_line(&format!("[HATA] Yürütülebilir dosya yolu alınamadı: {e}"));
            return 1;
        }
    };

    if !launch_and_wait_xephyr(&mut guard, &disp, &cfg.resolution, cfg.fullscreen) {
        return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
    }

    let cpu_quota_val = effective_cores * 100;

    guard.log_line(&format!(
        "[BİLGİ] CPU affinity: {cpu_affinity} ({effective_cores} çekirdek)"
    ));
    guard.log_line("[BİLGİ] Sandbox başlatılıyor...");
    guard.log_line("[BİLGİ] Çalıştırma zinciri başlatılıyor...");
    guard.log_line("[BİLGİ] systemd-run ile deneniyor...");
    if let Err(e) = sys::write_secure_file(&paths.engine_heartbeat, b"alive\n") {
        guard.log_line(&format!("[HATA] Watchdog heartbeat oluşturulamadı: {e}"));
    }
    if let Err(e) = write_state_json(
        &paths.state_json,
        &cfg,
        effective_cores,
        &disp,
        &guest_hostname,
        guard.xephyr.as_ref().map(Child::id),
    ) {
        guard.log_line(&format!("[HATA] Durum dosyası yazılamadı: {e}"));
        return 1;
    }

    let mut cmd = Command::new(taskset_bin);
    cmd.args(["-c", &cpu_affinity]);
    cmd.arg(systemd_run_bin);
    cmd.args(["--user", "--scope", "--unit=safebox-app.scope"]);
    cmd.args(["-p", "TimeoutStopSec=3s"]);
    cmd.args(["-p", &format!("MemoryMax={}M", effective_ram_mb)]);
    if cfg.disable_swap {
        cmd.args(["-p", "MemorySwapMax=0"]);
    }
    cmd.args(["-p", &format!("TasksMax={}", cfg.pids_max)]);
    cmd.args(["-p", &format!("CPUQuota={cpu_quota_val}%")]);
    cmd.arg(&self_exe);
    cmd.arg("--exec-bwrap");
    cmd.arg(&paths.bwrap_json);
    if cfg.seccomp {
        cmd.arg("--seccomp-bpf");
        cmd.arg(&paths.seccomp_bpf);
    }
    if let Some(spec) = multi_uid_spec {
        cmd.arg("--multi-uid");
        cmd.arg(spec.to_arg());
    }
    cmd.arg("--");
    cmd.arg("bwrap");
    cmd.args(&bwrap_args);
    if let Some(fb_args) = fallback_bwrap_args.as_ref() {
        cmd.arg(FALLBACK_CMD_SENTINEL);
        cmd.arg("bwrap");
        cmd.args(fb_args);
    }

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

    let systemd_capture = Arc::new(Mutex::new(StderrCapture::default()));
    let mut stderr_thread = systemd_child.stderr.take().map(|stderr| {
        let log_file = guard.log.as_ref().and_then(EngineLog::try_clone_file);
        forward_stderr(
            stderr,
            "systemd-run",
            log_file,
            Arc::clone(&systemd_capture),
        )
    });

    let exit_code = monitor_sandbox(
        &mut guard,
        &mut systemd_child,
        &mut stderr_thread,
        &systemd_capture,
    );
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

fn monitor_sandbox(
    guard: &mut RuntimeGuard,
    systemd_child: &mut Child,
    systemd_stderr_thread: &mut Option<thread::JoinHandle<()>>,
    systemd_capture: &Arc<Mutex<StderrCapture>>,
) -> i32 {
    let heartbeat = guard.paths.engine_heartbeat.clone();
    let desktop_heartbeat = guard.paths.desktop_heartbeat.clone();
    let mut last_heartbeat = Instant::now();
    let mut heartbeat_available = match sys::write_secure_file(&heartbeat, b"alive\n") {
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
    let mut desktop_heartbeat_error_reported = false;

    let abort_probe = |probe: &mut Option<(Child, Instant)>| {
        if let Some((mut child, _)) = probe.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    };

    loop {
        if heartbeat_available && last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            if let Err(error) = sys::write_secure_file(&heartbeat, b"alive\n") {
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
                        if let Err(error) = sys::write_secure_file(&desktop_heartbeat, b"alive\n") {
                            if !desktop_heartbeat_error_reported {
                                guard.log_line(&format!(
                                    "[HATA] Masaüstü heartbeat güncellenemedi: {error}"
                                ));
                                desktop_heartbeat_error_reported = true;
                            }
                        } else {
                            desktop_heartbeat_error_reported = false;
                        }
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
                    if desktop_responsive_state != Some(false)
                        && file_age_secs(&desktop_heartbeat)
                            .is_some_and(|age| age >= WATCHDOG_DESKTOP_STALE_SECS)
                    {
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
                    .env("XAUTHORITY", &guard.paths.xauthority)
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
            stop_sandbox_child(systemd_child);
            if sys::is_owned_regular_file(&guard.paths.xephyr_closed_flag) {
                return sys::EXIT_OK;
            }
            return sys::signal_exit_code(sig);
        }

        if let Some(xephyr_status) = guard.xephyr.as_mut().map(Child::try_wait) {
            match xephyr_status {
                Ok(Some(status)) => {
                    abort_probe(&mut desktop_probe);
                    guard.xephyr = None;
                    if let Some(reader) = guard.xephyr_stderr_reader.take() {
                        let _ = reader.join();
                    }
                    let had_fatal = guard
                        .xephyr_stderr_capture
                        .lock()
                        .map(|s| s.had_fatal_xephyr_error)
                        .unwrap_or(false);
                    if is_normal_xephyr_user_close(status, had_fatal) {
                        if let Err(error) =
                            sys::write_secure_file(&guard.paths.xephyr_closed_flag, b"1\n")
                        {
                            guard.log_line(&format!(
                                "[HATA] Xephyr kapanış bayrağı yazılamadı: {error}"
                            ));
                        }
                        guard.log_line(
                            "[BİLGİ] Xephyr penceresi kapatıldı. Sandbox durduruluyor...",
                        );
                        stop_sandbox_child(systemd_child);
                        return sys::EXIT_OK;
                    }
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
                if sys::is_owned_regular_file(&guard.paths.xephyr_closed_flag) {
                    guard.log_line(
                        "[BİLGİ] Xephyr penceresi kapatıldığı için oturum sonlandırıldı.",
                    );
                    return sys::EXIT_OK;
                }
                if guard.xephyr.is_some() {
                    let race_deadline = Instant::now() + Duration::from_millis(250);
                    while Instant::now() < race_deadline {
                        if let Some(res) = guard.xephyr.as_mut().map(Child::try_wait) {
                            match res {
                                Ok(Some(x_status)) => {
                                    guard.xephyr = None;
                                    if let Some(reader) = guard.xephyr_stderr_reader.take() {
                                        let _ = reader.join();
                                    }
                                    let had_fatal = guard
                                        .xephyr_stderr_capture
                                        .lock()
                                        .map(|s| s.had_fatal_xephyr_error)
                                        .unwrap_or(false);
                                    if is_normal_xephyr_user_close(x_status, had_fatal) {
                                        let _ = sys::write_secure_file(
                                            &guard.paths.xephyr_closed_flag,
                                            b"1\n",
                                        );
                                        guard.log_line(
                                            "[BİLGİ] Xephyr penceresi kapatıldığı için oturum sonlandırıldı.",
                                        );
                                        return sys::EXIT_OK;
                                    }
                                    guard.log_line(&format!(
                                        "[HATA] Xephyr beklenmedik biçimde kapandı (durum: {x_status}, çıkış kodu: {}).",
                                        x_status
                                            .code()
                                            .map_or_else(|| "sinyal".into(), |code| code.to_string())
                                    ));
                                    return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
                                }
                                Ok(None) => thread::sleep(Duration::from_millis(25)),
                                Err(_) => break,
                            }
                        } else {
                            break;
                        }
                    }
                }
                if let Some(reader) = systemd_stderr_thread.take() {
                    let _ = reader.join();
                }
                let rc = status.code().unwrap_or(1);
                if rc == 127 {
                    let missing_tool = systemd_capture
                        .lock()
                        .ok()
                        .and_then(|s| s.missing_tool.clone());
                    if let Some(tool) = missing_tool {
                        guard.log_line(&format!(
                            "[HATA] Gerekli sistem/oturum aracı bulunamadı: {tool} (Çıkış kodu: 127)"
                        ));
                    } else {
                        guard.log_line(
                            "[HATA] Oturum başlatılırken gerekli bir komut veya araç bulunamadı (Çıkış kodu: 127).",
                        );
                    }
                    return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
                }
                let (apparmor_denied, bwrap_error, scope_started) = systemd_capture
                    .lock()
                    .ok()
                    .map(|s| {
                        (
                            s.apparmor_userns_denied,
                            s.bwrap_error_line.clone(),
                            s.scope_started,
                        )
                    })
                    .unwrap_or((false, None, false));
                let (exit_code, report_lines) = format_sandbox_failure_report(
                    rc,
                    bwrap_error.as_deref(),
                    apparmor_denied,
                    scope_started,
                );
                for line in report_lines {
                    guard.log_line(&line);
                }
                return exit_code;
            }
            Ok(None) => {}
            Err(e) => {
                abort_probe(&mut desktop_probe);
                guard.log_line(&format!("[HATA] Sandbox süreç durumu izlenemedi: {e}"));
                return sys::EXIT_CGROUP_POLICY_FAILED;
            }
        }

        let poll_sleep = if desktop_probe.is_some() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(150)
        };
        thread::sleep(poll_sleep);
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

fn run_command_status_bounded(cmd: &mut Command, timeout: Duration) -> Option<ExitStatus> {
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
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

fn acquire_stop_lock(paths: &RuntimePaths) -> Result<File, String> {
    sys::ensure_secure_dir(&paths.runtime_dir)?;
    let lock = sys::open_secure_lock_file(&paths.stop_lock_file)?;
    let deadline = Instant::now() + STOP_LOCK_WAIT;
    while Instant::now() < deadline {
        match sys::try_flock_exclusive(&lock) {
            Ok(true) => return Ok(lock),
            Ok(false) => thread::sleep(Duration::from_millis(25)),
            Err(e) => {
                return Err(format!("Acil durdurma kilidi flock başarısız: {e}"));
            }
        }
    }
    Err("Acil durdurma kilidi zaman aşımına uğradı".into())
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
        crate::safe_eprintln!(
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
            crate::safe_eprintln!(
                "[ERROR] Could not signal safebox-app.scope with {signal}: {error} / safebox-app.scope {signal} sinyaliyle işaretlenemedi: {error}"
            );
            return false;
        }
    };
    if !wait_child_briefly(&mut child, Duration::from_secs(2)) {
        let _ = child.kill();
        let _ = child.wait();
        crate::safe_eprintln!(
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
    match fs::symlink_metadata(&paths.runtime_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != sys::current_euid()
            {
                crate::safe_eprintln!(
                    "[ERROR] Unsafe SafeBox runtime directory: {} / Güvensiz SafeBox çalışma zamanı dizini: {}",
                    paths.runtime_dir.display(),
                    paths.runtime_dir.display()
                );
                return 1;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            crate::safe_println!("No active SafeBox session. / Aktif SafeBox oturumu yok.");
            return sys::EXIT_OK;
        }
        Err(e) => {
            crate::safe_eprintln!(
                "[ERROR] Could not inspect SafeBox runtime directory ({}): {e}",
                paths.runtime_dir.display()
            );
            return 1;
        }
    }
    let _stop_lock = match acquire_stop_lock(paths) {
        Ok(lock) => lock,
        Err(err) => {
            crate::safe_eprintln!(
                "[ERROR] Could not acquire SafeBox emergency stop lock: {err} / SafeBox acil durdurma kilidi alınamadı: {err}"
            );
            return 1;
        }
    };

    let state = match sys::read_secure_to_string_if_exists(&paths.state_json) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(err) => {
            crate::safe_eprintln!(
                "[ERROR] Unsafe SafeBox state file ({}): {err}",
                paths.state_json.display()
            );
            return 1;
        }
    };
    let bwrap = match sys::read_secure_to_string_if_exists(&paths.bwrap_json) {
        Ok(opt) => opt.unwrap_or_default(),
        Err(err) => {
            crate::safe_eprintln!(
                "[ERROR] Unsafe SafeBox bwrap info file ({}): {err}",
                paths.bwrap_json.display()
            );
            return 1;
        }
    };
    let pid_file_pid = match sys::read_secure_to_string_if_exists(&paths.pid_file) {
        Ok(opt) => opt.and_then(|s| s.trim().parse::<u32>().ok()),
        Err(err) => {
            crate::safe_eprintln!(
                "[ERROR] Unsafe SafeBox PID file ({}): {err}",
                paths.pid_file.display()
            );
            return 1;
        }
    };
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
        let rootfs_mnt = paths.runtime_dir.join("rootfs-mnt");
        let rootfs_mnt_present = match fs::symlink_metadata(&rootfs_mnt) {
            Ok(_) => true,
            Err(err) => err.kind() != std::io::ErrorKind::NotFound,
        };
        let had_stale_files = rootfs_mnt_present
            || fs::symlink_metadata(&paths.overlay_dir).is_ok()
            || fs::symlink_metadata(&paths.imported_files_dir).is_ok()
            || [
                &paths.state_json,
                &paths.bwrap_json,
                &paths.pid_file,
                &paths.seccomp_bpf,
                &paths.xauthority,
                &paths.xephyr_closed_flag,
                &paths.imported_file,
                &paths.imported_file_tmp,
                &paths.engine_heartbeat,
                &paths.desktop_heartbeat,
            ]
            .iter()
            .any(|p| fs::symlink_metadata(p).is_ok());
        if had_stale_files {
            crate::safe_eprintln!(
                "[BİLGİ] Eski veya kimliği doğrulanamayan oturum kalıntıları temizleniyor."
            );
            cleanup_runtime_artifacts(paths);
        }
        crate::safe_println!("No active SafeBox session. / Aktif SafeBox oturumu yok.");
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
            crate::safe_eprintln!(
                "[ERROR] Could not terminate {} process {}. / {} süreci {} sonlandırılamadı.",
                survivor.executable,
                survivor.pid,
                survivor.executable,
                survivor.pid
            );
        }
        crate::safe_eprintln!(
            "[ERROR] SafeBox emergency stop did not terminate every process. / SafeBox acil durdurması tüm süreçleri sonlandıramadı."
        );
        return 1;
    }
    if !terminated {
        crate::safe_eprintln!(
            "[ERROR] Active SafeBox processes were found, but termination could not be confirmed. / Etkin SafeBox süreçleri bulundu ancak sonlandırma doğrulanamadı."
        );
        return 1;
    }
    cleanup_runtime_artifacts(paths);
    crate::safe_println!("SafeBox session stopped. / SafeBox oturumu durduruldu.");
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

    #[test]
    fn engine_log_enforces_0700_dir_0600_file_and_rejects_symlinks_and_fifos() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = std::env::temp_dir().join(format!("safebox_core_sec_log_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let log_dir = tmp.join("share/safebox");
        fs::create_dir_all(&log_dir).unwrap();
        fs::set_permissions(&log_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let log_path = log_dir.join("safebox-engine.log");
        {
            let mut log = EngineLog::open_truncate(&log_path).unwrap();
            log.line("[BİLGİ] first line");
        }
        assert_eq!(
            fs::symlink_metadata(&log_dir).unwrap().permissions().mode() & 0o7777,
            0o700
        );
        assert_eq!(
            fs::symlink_metadata(&log_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );

        // Pre-existing permissive 0644 log is tightened to 0600 on append without dropping data
        fs::set_permissions(&log_path, fs::Permissions::from_mode(0o644)).unwrap();
        log_early_error(&log_path, "[HATA] second line");
        assert_eq!(
            fs::symlink_metadata(&log_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );
        let content = fs::read_to_string(&log_path).unwrap();
        assert!(content.contains("first line"));
        assert!(content.contains("second line"));

        // Symlinked log file is rejected cleanly on open_append, open_truncate, and log_early_error
        let victim = tmp.join("victim.log");
        fs::write(&victim, b"preserve").unwrap();
        fs::remove_file(&log_path).unwrap();
        symlink(&victim, &log_path).unwrap();
        assert!(EngineLog::open_append(&log_path).is_err());
        assert!(EngineLog::open_truncate(&log_path).is_err());
        log_early_error(&log_path, "[HATA] must not leak");
        assert_eq!(fs::read(&victim).unwrap(), b"preserve");

        // FIFO log target is rejected without blocking
        fs::remove_file(&log_path).unwrap();
        let st = Command::new("mkfifo")
            .arg(&log_path)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());
        assert!(EngineLog::open_append(&log_path).is_err());
        assert!(EngineLog::open_truncate(&log_path).is_err());

        // Symlinked log_dir is rejected cleanly
        let real_log_dir = tmp.join("real_log_dir");
        fs::create_dir_all(&real_log_dir).unwrap();
        let sym_log_dir = tmp.join("sym_log_dir");
        symlink(&real_log_dir, &sym_log_dir).unwrap();
        assert!(EngineLog::open_append(&sym_log_dir.join("safebox-engine.log")).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn runtime_dirs_and_artifacts_enforce_0700_0600_and_leave_xdg_parent_untouched() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = std::env::temp_dir().join(format!("safebox_core_sec_rt_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let home = tmp.join("home");
        let xdg = tmp.join("xdg_parent");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&xdg).unwrap();
        fs::set_permissions(&xdg, fs::Permissions::from_mode(0o755)).unwrap();

        let paths = RuntimePaths::from_home_and_xdg(home, Some(xdg.clone()));
        ensure_runtime_dirs(&paths).unwrap();
        assert_eq!(
            fs::symlink_metadata(&xdg).unwrap().permissions().mode() & 0o7777,
            0o755
        );
        for dir in [
            &paths.log_dir,
            &paths.proc_mock_dir,
            &paths.sys_mock_dir,
            &paths.sys_mock_dir.join("devices/system/cpu"),
            &paths.etc_mock_dir,
            &paths.runtime_dir,
        ] {
            assert_eq!(
                fs::symlink_metadata(dir).unwrap().permissions().mode() & 0o7777,
                0o700
            );
        }

        // Runtime artifacts (lock, stop.lock, pid, bwrap.json, heartbeats, xephyr-closed) get 0600 + flock
        let lock = sys::open_secure_lock_file(&paths.lock_file).unwrap();
        assert!(sys::try_flock_exclusive(&lock).unwrap());
        let lock_probe = sys::open_secure_lock_file(&paths.lock_file).unwrap();
        assert!(!sys::try_flock_exclusive(&lock_probe).unwrap());
        drop(lock_probe);
        let stop_lock = acquire_stop_lock(&paths).unwrap();
        let stop_probe = sys::open_secure_lock_file(&paths.stop_lock_file).unwrap();
        assert!(!sys::try_flock_exclusive(&stop_probe).unwrap());
        drop(stop_probe);
        drop(stop_lock);
        drop(lock);

        for artifact in [
            &paths.pid_file,
            &paths.bwrap_json,
            &paths.engine_heartbeat,
            &paths.desktop_heartbeat,
            &paths.xephyr_closed_flag,
        ] {
            sys::write_secure_file(artifact, b"test\n").unwrap();
            assert_eq!(
                fs::symlink_metadata(artifact).unwrap().permissions().mode() & 0o7777,
                0o600
            );
        }

        // Symlinked lock / runtime_dir / state_json rejected by run/stop paths
        let victim = tmp.join("victim.lock");
        fs::write(&victim, b"keep").unwrap();
        fs::remove_file(&paths.lock_file).unwrap();
        symlink(&victim, &paths.lock_file).unwrap();
        assert!(sys::open_secure_lock_file(&paths.lock_file).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"keep");

        fs::remove_file(&paths.state_json).ok();
        symlink(&victim, &paths.state_json).unwrap();
        assert_eq!(stop_active_sandbox_with_proc(&paths, Path::new("/proc")), 1);
        assert_eq!(fs::read(&victim).unwrap(), b"keep");

        // Fresh missing runtime_dir in stop returns EXIT_OK without creating dirs
        let fresh_paths =
            RuntimePaths::from_home_and_xdg(tmp.join("fresh_home"), Some(tmp.join("fresh_xdg")));
        assert_eq!(
            stop_active_sandbox_with_proc(&fresh_paths, Path::new("/proc")),
            sys::EXIT_OK
        );
        assert!(!fresh_paths.runtime_dir.exists());

        // Symlinked runtime_dir fails closed on ensure_runtime_dirs and stop
        let real_rt = tmp.join("real_rt");
        fs::create_dir_all(&real_rt).unwrap();
        fs::remove_dir_all(&paths.runtime_dir).unwrap();
        symlink(&real_rt, &paths.runtime_dir).unwrap();
        assert!(ensure_runtime_dirs(&paths).is_err());
        assert_eq!(stop_active_sandbox_with_proc(&paths, Path::new("/proc")), 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exec_bwrap_bridge_rejects_symlink_fifo_and_loose_seccomp_bpf() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = std::env::temp_dir().join(format!("safebox_core_sec_bridge_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rt = tmp.join("safebox");
        fs::create_dir_all(&rt).unwrap();
        fs::set_permissions(&rt, fs::Permissions::from_mode(0o700)).unwrap();

        let victim = tmp.join("victim.json");
        fs::write(&victim, b"preserve").unwrap();
        let bwrap_json = rt.join("safebox-bwrap.json");
        let cmd = vec!["/bin/true".to_string()];

        // Symlinked bwrap_json fails closed without overwriting target
        symlink(&victim, &bwrap_json).unwrap();
        assert_eq!(exec_bwrap_bridge(&bwrap_json, None, None, &cmd, None), 1);
        assert_eq!(fs::read(&victim).unwrap(), b"preserve");

        // FIFO bwrap_json fails closed without blocking
        fs::remove_file(&bwrap_json).unwrap();
        let st = Command::new("mkfifo")
            .arg(&bwrap_json)
            .status()
            .expect("mkfifo runs");
        assert!(st.success());
        assert_eq!(exec_bwrap_bridge(&bwrap_json, None, None, &cmd, None), 1);
        fs::remove_file(&bwrap_json).unwrap();

        // Valid bwrap_json + loose (0644) or symlinked seccomp_bpf fails closed
        let bpf = rt.join("safebox-seccomp.bpf");
        fs::write(&bpf, b"bpf").unwrap();
        fs::set_permissions(&bpf, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            exec_bwrap_bridge(&bwrap_json, Some(&bpf), None, &cmd, None),
            1
        );
        assert_eq!(
            fs::symlink_metadata(&bwrap_json)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );

        fs::remove_file(&bpf).unwrap();
        symlink(&victim, &bpf).unwrap();
        assert_eq!(
            exec_bwrap_bridge(&bwrap_json, Some(&bpf), None, &cmd, None),
            1
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn classify_stderr_labels_non_fatal_lines_correctly() {
        let mut in_xkb = false;
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Running as unit: safebox-app.scope; invocation ID: 1234",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Running scope as unit: safebox-app.scope",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line("systemd-run", "Finished with result: success.", &mut in_xkb),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "Xephyr",
                "_XSERVTransmkdir: Owner of /tmp/.X11-unix should be set to root",
                &mut in_xkb
            ),
            StderrLevel::Warn
        );
        assert_eq!(
            classify_stderr_line(
                "Xephyr",
                "The XKEYBOARD keymap compiler (xkbcomp) reports:",
                &mut in_xkb
            ),
            StderrLevel::Warn
        );
        assert!(in_xkb);
        assert_eq!(
            classify_stderr_line(
                "Xephyr",
                "> Warning:          Could not resolve keysym XF86CameraAccessEnable",
                &mut in_xkb
            ),
            StderrLevel::Warn
        );
        assert_eq!(
            classify_stderr_line(
                "Xephyr",
                "Errors from xkbcomp are not fatal to the X server",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert!(!in_xkb);
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "X connection to :10 broken (explicit kill or server shutdown).",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "XIO:  fatal IO error 2 (No such file or directory) on X server \":10\"",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "after 939 requests (939 known processed) with 7 events remaining.",
                &mut in_xkb
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line("Xephyr", "Fatal server error: crash", &mut in_xkb),
            StderrLevel::Error
        );
        assert!(is_fatal_xephyr_stderr(
            "Fatal server error: crash",
            StderrLevel::Error
        ));
        assert!(!is_fatal_xephyr_stderr(
            "_XSERVTransmkdir: Owner of /tmp/.X11-unix should be set to root",
            StderrLevel::Warn
        ));
    }

    #[test]
    fn extract_missing_tool_parses_dbus_and_shell_errors() {
        assert_eq!(
            extract_missing_tool(
                "[ERROR] Required D-Bus tool is missing: dbus-daemon. / [HATA] ..."
            ),
            Some("dbus-daemon".to_string())
        );
        assert_eq!(
            extract_missing_tool("Gerekli D-Bus aracı bulunamadı: dbus-run-session."),
            Some("dbus-run-session".to_string())
        );
        assert_eq!(
            extract_missing_tool("bash: line 1: dbus-daemon: command not found"),
            Some("dbus-daemon".to_string())
        );
        assert_eq!(
            extract_missing_tool("bwrap: execvp /usr/bin/openbox: No such file or directory"),
            Some("/usr/bin/openbox".to_string())
        );
    }

    #[test]
    fn xephyr_exit_distinguishes_user_close_from_fatal_crash() {
        use std::os::unix::process::ExitStatusExt;

        let ok = ExitStatus::from_raw(0);
        assert!(is_normal_xephyr_user_close(ok, false));

        let code1 = ExitStatus::from_raw(1 << 8);
        assert!(is_normal_xephyr_user_close(code1, false));
        assert!(!is_normal_xephyr_user_close(code1, true));

        let code23 = ExitStatus::from_raw(23 << 8);
        assert!(!is_normal_xephyr_user_close(code23, false));
    }

    #[test]
    fn classify_systemd_run_guest_messages_without_false_errors() {
        let mut in_xkb = false;
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "dbus-daemon[29]: [session uid=1000 pid=29] Activating service name='ca.desrt.dconf'",
                &mut in_xkb,
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Gjs-Message: 22:05:37.123: JS LOG: About to start desktop session (X11 backend)",
                &mut in_xkb,
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Xlib:  extension \"DPMS\" missing on display \":10\".",
                &mut in_xkb,
            ),
            StderrLevel::Warn
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "** (csd-color:94): WARNING **: 22:05:36.651: There is no colord server available",
                &mut in_xkb,
            ),
            StderrLevel::Warn
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "bwrap: setting up uid map: Permission denied",
                &mut in_xkb,
            ),
            StderrLevel::Error
        );
        assert_eq!(
            classify_stderr_line("systemd-run", "tint2: panel items: PPTSC", &mut in_xkb,),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "tint2: Warning: icon theme not found",
                &mut in_xkb,
            ),
            StderrLevel::Warn
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "tint2: error: failed to open display",
                &mut in_xkb,
            ),
            StderrLevel::Error
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Openbox-Message: \"/var/lib/openbox/debian-menu.xml\" geçerli menü dosyası bulunamadı",
                &mut in_xkb,
            ),
            StderrLevel::Warn
        );
        // Guest app stderr (Thunar, Firefox, dbus-daemon non-fatal, nested userns EPERM) -> Guest, never Error
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "Sandbox: CanCreateUserNamespace() clone() failure: EPERM",
                &mut in_xkb,
            ),
            StderrLevel::Guest
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "thunar: Failed to register: Timeout was reached",
                &mut in_xkb,
            ),
            StderrLevel::Guest
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "dbus-daemon[29]: [session uid=1000 pid=29] Activated service 'org.xfce.Xfconf' failed",
                &mut in_xkb,
            ),
            StderrLevel::Guest
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "systemd-run: Failed to start transient scope unit: Transport endpoint is not connected",
                &mut in_xkb,
            ),
            StderrLevel::Error
        );

        // Verify forward_stderr emits the nested userns explanation note only once.
        let tmp = env::temp_dir().join(format!("safebox_stderr_note_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let log_path = tmp.join("engine.log");
        let log_file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .unwrap();
        let input = b"Running scope as unit: safebox-app.scope\n\
                      Sandbox: CanCreateUserNamespace() clone() failure: EPERM\n\
                      Sandbox: CanCreateUserNamespace() clone() failure: EPERM\n\
                      thunar: Failed to open Trash\n\
                      bwrap: execvp /usr/bin/xfce4-session: No such file or directory\n";
        let capture = Arc::new(Mutex::new(StderrCapture::default()));
        let handle = forward_stderr(
            std::io::Cursor::new(&input[..]),
            "systemd-run",
            Some(log_file),
            Arc::clone(&capture),
        );
        handle.join().unwrap();
        let written = fs::read_to_string(&log_path).unwrap();
        assert_eq!(
            written
                .matches("Güvenlik gereği içerideki uygulamanın iç içe ad alanı açması engellendi.")
                .count(),
            1,
            "expected single explanation note, got:\n{written}"
        );
        assert!(written.contains("[INFO] systemd-run: Running scope as unit: safebox-app.scope"));
        assert!(written.contains("[MİSAFİR] thunar: Failed to open Trash"));
        assert!(written.contains("[HATA] systemd-run: bwrap: execvp"));
        assert!(capture.lock().unwrap().scope_started);
        assert_eq!(
            capture.lock().unwrap().bwrap_error_line.as_deref(),
            Some("bwrap: execvp /usr/bin/xfce4-session: No such file or directory")
        );

        // bwrap failure must NOT be misreported as cgroup v2 / systemd-run exit code 107.
        let (code, lines) = format_sandbox_failure_report(
            1,
            Some("bwrap: Can't create file at /etc/localtime: No such file or directory"),
            false,
            false,
        );
        assert_eq!(code, 1);
        assert!(lines
            .iter()
            .any(|l| l.contains("Can't create file at /etc/localtime")));
        assert!(lines
            .iter()
            .any(|l| l.contains("Cgroup v2 / systemd-run kaynaklı değildir")));

        // AppArmor userns denial without bwrap: prefix must NOT be misreported as 107.
        let (aa_code, aa_lines) = format_sandbox_failure_report(1, None, true, false);
        assert_eq!(aa_code, 1);
        assert!(aa_lines.iter().any(|l| l.contains("AppArmor")));
        assert!(aa_lines
            .iter()
            .any(|l| l.contains("Cgroup v2 / systemd-run kaynaklı değildir")));

        // Failure after systemd-run scope has already started must NOT be misreported as 107.
        let (sc_code, sc_lines) = format_sandbox_failure_report(2, None, false, true);
        assert_eq!(sc_code, 2);
        assert!(sc_lines
            .iter()
            .any(|l| l.contains("Cgroup v2 / systemd-run kaynaklı değildir")));

        // Actual systemd-run failure without bwrap stderr / scope start still reports EXIT_CGROUP_POLICY_FAILED (107).
        let (cg_code, cg_lines) = format_sandbox_failure_report(1, None, false, false);
        assert_eq!(cg_code, sys::EXIT_CGROUP_POLICY_FAILED);
        assert!(cg_lines.iter().any(|l| l.contains("systemd-run")));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn classify_ansi_tint2_and_openbox_errors_without_promoting_known_noise() {
        let mut in_xkb = false;
        for line in [
            "\u{1b}[31mtint2: failed to load config\u{1b}[0m",
            "\u{1b}[0m tint2: error: cannot open display",
            "tint2: fatal error during startup",
            "tint2: segfault while loading an icon",
            "[INFO] tint2: failed to load config",
        ] {
            assert_eq!(
                classify_stderr_line("systemd-run", line, &mut in_xkb),
                StderrLevel::Error,
                "line should remain an error: {line:?}"
            );
        }

        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "tint2: pixmap background detection failed",
                &mut in_xkb,
            ),
            StderrLevel::Info
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "tint2: pixmap background detection failed: fatal error",
                &mut in_xkb,
            ),
            StderrLevel::Error
        );
        assert_eq!(
            classify_stderr_line(
                "systemd-run",
                "\u{1b}[33mOpenbox-Message: invalid menu file\u{1b}[0m",
                &mut in_xkb,
            ),
            StderrLevel::Warn
        );
        for line in [
            "Openbox-Message: Error: could not load menu",
            "Openbox-Message: failed to parse rc.xml",
            "Openbox-Message: cannot open menu.xml",
            "[WARN] Openbox-Message: segfault while loading theme",
        ] {
            assert_eq!(
                classify_stderr_line("systemd-run", line, &mut in_xkb),
                StderrLevel::Error,
                "Openbox error marker was downgraded: {line:?}"
            );
        }
    }

    #[test]
    fn parse_bwrap_version_and_validate_binary_checks() {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(parse_bwrap_version("bubblewrap 0.12.0\n"), Some((0, 12, 0)));
        assert_eq!(parse_bwrap_version("bubblewrap 0.9.0\n"), Some((0, 9, 0)));
        assert_eq!(parse_bwrap_version("bubblewrap 1.2\n"), Some((1, 2, 0)));
        assert_eq!(parse_bwrap_version("unknown"), None);

        let tmp = std::env::temp_dir().join(format!("safebox_bwrap_val_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let old_bwrap = tmp.join("bwrap_old");
        fs::write(&old_bwrap, "#!/bin/sh\necho 'bubblewrap 0.9.0'\n").unwrap();
        fs::set_permissions(&old_bwrap, fs::Permissions::from_mode(0o755)).unwrap();
        let mut guard = RuntimeGuard::new(paths.clone());
        guard.log = Some(EngineLog::open_truncate(&paths.engine_log).unwrap());
        assert_eq!(validate_bwrap_binary(&old_bwrap, &mut guard), Ok(()));
        drop(guard);
        let log_old = fs::read_to_string(&paths.engine_log).unwrap();
        assert!(log_old.contains("0.9.0 < 0.12.0"), "log={log_old}");

        let suid_bwrap = tmp.join("bwrap_suid");
        fs::write(&suid_bwrap, "#!/bin/sh\necho 'bubblewrap 0.12.0'\n").unwrap();
        fs::set_permissions(&suid_bwrap, fs::Permissions::from_mode(0o4755)).unwrap();
        if fs::metadata(&suid_bwrap).unwrap().permissions().mode() & 0o4000 != 0 {
            let mut guard_suid = RuntimeGuard::new(paths.clone());
            guard_suid.log = Some(EngineLog::open_truncate(&paths.engine_log).unwrap());
            assert_eq!(validate_bwrap_binary(&suid_bwrap, &mut guard_suid), Err(1));
        }
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn validate_cache_dir_no_symlink_rejects_symlinks_and_files() {
        use std::os::unix::fs::symlink;

        let tmp = std::env::temp_dir().join(format!("safebox_cache_sym_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        assert!(validate_cache_dir_no_symlink(&tmp.join("missing"), "test").is_ok());
        let real_dir = tmp.join("real");
        fs::create_dir_all(&real_dir).unwrap();
        assert!(validate_cache_dir_no_symlink(&real_dir, "test").is_ok());

        let sym_dir = tmp.join("sym");
        symlink(&real_dir, &sym_dir).unwrap();
        assert!(validate_cache_dir_no_symlink(&sym_dir, "test").is_err());

        let file_path = tmp.join("not_a_dir");
        fs::write(&file_path, b"x").unwrap();
        assert!(validate_cache_dir_no_symlink(&file_path, "test").is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_session_xauthority_creates_0600_unique_records_and_cleans_up() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = std::env::temp_dir().join(format!("safebox_xauth_test_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = RuntimePaths::for_test_base(&tmp);
        sys::ensure_secure_dir(&paths.runtime_dir).unwrap();

        write_session_xauthority(&paths.xauthority, ":17").unwrap();
        let meta = fs::symlink_metadata(&paths.xauthority).unwrap();
        assert_eq!(meta.permissions().mode() & 0o7777, 0o600);
        let first = fs::read(&paths.xauthority).unwrap();

        // Parse binary Xauth records and verify FamilyLocal ("safebox-sandbox" only, no host hostname leak) + FamilyWild.
        let mut cursor = 0usize;
        let mut families = Vec::new();
        let mut addrs = Vec::new();
        let mut first_cookie = Vec::new();
        let read_u16 = |data: &[u8], pos: &mut usize| -> u16 {
            let val = u16::from_be_bytes([data[*pos], data[*pos + 1]]);
            *pos += 2;
            val
        };
        let read_bytes = |data: &[u8], pos: &mut usize| -> Vec<u8> {
            let len = usize::from(read_u16(data, pos));
            let slice = data[*pos..*pos + len].to_vec();
            *pos += len;
            slice
        };
        while cursor < first.len() {
            let family = read_u16(&first, &mut cursor);
            let addr = read_bytes(&first, &mut cursor);
            let disp_num = read_bytes(&first, &mut cursor);
            let proto = read_bytes(&first, &mut cursor);
            let cookie = read_bytes(&first, &mut cursor);
            assert_eq!(disp_num, b"17");
            assert_eq!(proto, b"MIT-MAGIC-COOKIE-1");
            assert_eq!(cookie.len(), 16);
            if first_cookie.is_empty() {
                first_cookie = cookie.clone();
            } else {
                assert_eq!(cookie, first_cookie);
            }
            families.push(family);
            addrs.push(addr);
        }
        assert_eq!(families, vec![XAUTH_FAMILY_LOCAL, XAUTH_FAMILY_WILD]);
        assert_eq!(addrs, vec![b"safebox-sandbox".to_vec(), b"".to_vec()]);

        write_session_xauthority(&paths.xauthority, ":17").unwrap();
        let second = fs::read(&paths.xauthority).unwrap();
        assert_ne!(first, second, "each session must generate a fresh cookie");

        cleanup_runtime_artifacts(&paths);
        assert!(!paths.xauthority.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn overlay_dir_prepare_cleanup_and_bwrap_help_detection() {
        use std::os::unix::fs::PermissionsExt;

        assert!(bwrap_help_supports_overlay(
            "  --overlay-src SRC\n  --overlay RWSRC WORKDIR DEST\n"
        ));
        assert!(!bwrap_help_supports_overlay("  --ro-bind SRC DEST\n"));

        let feat = bwrap_help_features(
            "  --disable-userns\n  --assert-userns-disabled\n  --overlay-src SRC\n  --tmp-overlay DEST\n",
        );
        assert!(feat.disable_userns);
        assert!(feat.assert_userns_disabled);
        assert!(feat.tmp_overlay);
        assert!(!feat.multi_uid);

        let tmp = env::temp_dir().join(format!("safebox_ovl_lifecycle_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        prepare_overlay_dirs(&paths.overlay_dir).unwrap();
        assert!(paths.overlay_dir.join("upper").is_dir());
        assert!(paths.overlay_dir.join("work").is_dir());
        assert_eq!(
            fs::symlink_metadata(&paths.overlay_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        // Simulate kernel OverlayFS creating a 000-mode work/work directory.
        let kernel_work = paths.overlay_dir.join("work/work");
        fs::create_dir_all(&kernel_work).unwrap();
        fs::write(kernel_work.join("marker"), b"ovl").unwrap();
        fs::set_permissions(&kernel_work, fs::Permissions::from_mode(0o000)).unwrap();

        // Pre-start restart cleanup must succeed without Permission denied.
        prepare_overlay_dirs(&paths.overlay_dir).unwrap();
        assert!(paths.overlay_dir.join("upper").is_dir());
        assert!(paths.overlay_dir.join("work").is_dir());
        assert!(!kernel_work.exists());

        // Shutdown / emergency stop cleanup must also remove a 000-mode work/work directory.
        fs::create_dir_all(&kernel_work).unwrap();
        fs::set_permissions(&kernel_work, fs::Permissions::from_mode(0o000)).unwrap();
        cleanup_runtime_artifacts(&paths);
        assert!(!paths.overlay_dir.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn idmap_helper_times_out_and_kills_hanging_child() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = env::temp_dir().join(format!("safebox_idmap_timeout_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let slow_helper = tmp.join("slow_newuidmap");
        fs::write(&slow_helper, "#!/bin/sh\nexec sleep 10\n").unwrap();
        fs::set_permissions(&slow_helper, fs::Permissions::from_mode(0o755)).unwrap();

        let started = Instant::now();
        let err = run_idmap_helper_with_timeout(
            &slow_helper,
            12345,
            1000,
            100000,
            65535,
            Duration::from_millis(150),
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        assert!(err.contains("zaman aşımına uğradı"), "err={err}");
        assert!(
            elapsed < Duration::from_secs(3),
            "timeout helper took too long: {elapsed:?}"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn squashfs_validation_rejects_corrupt_and_symlinked_cache() {
        use std::os::unix::fs::symlink;

        let tmp = env::temp_dir().join(format!("safebox_squash_corrupt_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        ensure_runtime_dirs(&paths).unwrap();

        // Short / invalid magic / directory are not valid SquashFS images
        let short_file = tmp.join("short.sqfs");
        fs::write(&short_file, b"hsqs").unwrap();
        assert!(!is_squashfs_image(&short_file));
        assert!(!is_squashfs_image(&tmp));

        let bad_magic = tmp.join("bad_magic.sqfs");
        fs::write(&bad_magic, vec![b'X'; 256]).unwrap();
        assert!(!is_squashfs_image(&bad_magic));

        // Corrupt SquashFS (valid magic >= 96 bytes, garbage body) must fail cleanly
        let corrupt = tmp.join("corrupt.squashfs");
        let mut payload = b"hsqs".to_vec();
        payload.resize(512, 0xAB);
        fs::write(&corrupt, &payload).unwrap();
        assert!(is_squashfs_image(&corrupt));

        let mut guard = RuntimeGuard::new(paths.clone());
        guard.log = Some(EngineLog::open_truncate(&paths.engine_log).unwrap());
        let rc = prepare_squashfs_rootfs(&corrupt, false, &mut guard).unwrap_err();
        assert_eq!(rc, sys::EXIT_MISSING_ROOTFS);
        assert!(!paths.log_dir.join(".rootfs-extracted.tmp").exists());

        // Symlinked rootfs-extracted cache directory must be rejected fail-closed
        let victim = tmp.join("victim_dir");
        fs::create_dir_all(&victim).unwrap();
        symlink(&victim, paths.log_dir.join("rootfs-extracted")).unwrap();
        let rc_sym = prepare_squashfs_rootfs(&corrupt, false, &mut guard).unwrap_err();
        assert!(
            rc_sym == 1 || rc_sym == sys::EXIT_MISSING_ROOTFS,
            "unexpected rc_sym={rc_sym}"
        );
        assert!(victim.is_dir());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fuse_overlay_targets_skip_symlinks_and_handle_mount_failure_and_mountinfo() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = std::env::temp_dir().join(format!("safebox_fuse_ovl_unit_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rootfs = tmp.join("rootfs");
        fs::create_dir_all(rootfs.join("etc")).unwrap();
        fs::create_dir_all(rootfs.join("usr/bin")).unwrap();
        fs::create_dir_all(rootfs.join("var")).unwrap();
        // Merged-usr symlinks must be skipped
        symlink("usr/bin", rootfs.join("bin")).unwrap();
        symlink("usr/lib", rootfs.join("lib")).unwrap();
        symlink("usr/sbin", rootfs.join("sbin")).unwrap();

        let targets = collect_fuse_overlay_targets(&rootfs);
        assert_eq!(targets, vec!["etc", "usr", "var"]);

        let opt = build_fuse_overlay_mount_option(
            Path::new("/r/etc"),
            Path::new("/o/etc/upper"),
            Path::new("/o/etc/work"),
        );
        assert_eq!(
            opt,
            "lowerdir=/r/etc,upperdir=/o/etc/upper,workdir=/o/etc/work"
        );
        let opt_special = build_fuse_overlay_mount_option(
            Path::new("/home/mehmet akif/a,b:c/etc"),
            Path::new("/home/mehmet akif/u,1:2/upper"),
            Path::new("/home/mehmet akif/w\\x/work"),
        );
        assert_eq!(
            opt_special,
            "lowerdir=/home/mehmet akif/a\\,b\\:c/etc,upperdir=/home/mehmet akif/u\\,1\\:2/upper,workdir=/home/mehmet akif/w\\\\x/work"
        );

        let fake_mountinfo = concat!(
            "101 25 0:55 / /tmp/safebox/overlay/etc/merged rw - fuse.fuse-overlayfs fuse-overlayfs rw\n",
            "102 25 0:56 / /home/mehmet\\040akif/.local/share/safebox/overlay-session/etc/merged rw - fuse.fuse-overlayfs fuse-overlayfs rw\n",
            "103 25 0:57 / /tmp/safebox/overlay2/etc/merged rw - fuse.fuse-overlayfs fuse-overlayfs rw\n",
        );
        assert!(is_path_mounted_in_mountinfo(
            fake_mountinfo,
            Path::new("/tmp/safebox/overlay/etc/merged")
        ));
        assert!(is_path_mounted_in_mountinfo(
            fake_mountinfo,
            Path::new("/home/mehmet akif/.local/share/safebox/overlay-session/etc/merged")
        ));
        assert!(!is_path_mounted_in_mountinfo(
            fake_mountinfo,
            Path::new("/tmp/safebox/overlay/usr/merged")
        ));
        // Component-aware prefix check: /tmp/safebox/overlay matches its child but NOT /tmp/safebox/overlay2.
        assert!(has_active_mount_under_in_mountinfo(
            fake_mountinfo,
            Path::new("/tmp/safebox/overlay")
        ));
        assert!(has_active_mount_under_in_mountinfo(
            fake_mountinfo,
            Path::new("/home/mehmet akif/.local/share/safebox/overlay-session")
        ));
        assert!(!has_active_mount_under_in_mountinfo(
            fake_mountinfo,
            Path::new("/tmp/safebox/over")
        ));

        // remove_overlay_dir_checked_with_mountinfo must refuse deletion when a sub-mount is active.
        let guarded_ovl = tmp.join("guarded-overlay");
        fs::create_dir_all(guarded_ovl.join("etc/merged")).unwrap();
        let guarded_mountinfo = format!(
            "109 25 0:59 / {}/etc/merged rw - fuse.fuse-overlayfs fuse-overlayfs rw\n",
            guarded_ovl.display()
        );
        let guard_err =
            remove_overlay_dir_checked_with_mountinfo(&guarded_ovl, Some(&guarded_mountinfo))
                .unwrap_err();
        assert!(
            guard_err.contains("Aktif FUSE bağlaması"),
            "err={guard_err}"
        );
        assert!(guarded_ovl.exists());

        // Mock failing fuse-overlayfs binary must return clean error
        let fake_fuse = tmp.join("fake-fuse-overlayfs");
        fs::write(
            &fake_fuse,
            "#!/bin/sh\necho 'simulated fuse error' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&fake_fuse, fs::Permissions::from_mode(0o755)).unwrap();
        let ovl_dir = tmp.join("overlay-session");
        let mounts_file = tmp.join("fuse-mounts.list");
        let err = prepare_fuse_overlay_mounts(&rootfs, &ovl_dir, &fake_fuse, Some(&mounts_file))
            .unwrap_err();
        assert!(err.contains("simulated fuse error"), "err={err}");
        assert!(!mounts_file.exists());

        // Mock succeeding fuse-overlayfs binary validates -o options and target dir,
        // and incrementally persists each mounted path.
        let ok_fuse = tmp.join("ok-fuse-overlayfs");
        fs::write(
            &ok_fuse,
            "#!/bin/sh\n\
             [ \"$1\" = \"-o\" ] || exit 2\n\
             case \"$2\" in lowerdir=*,upperdir=*,workdir=*) ;; *) exit 3 ;; esac\n\
             [ -d \"$3\" ] || exit 4\n\
             exit 0\n",
        )
        .unwrap();
        fs::set_permissions(&ok_fuse, fs::Permissions::from_mode(0o755)).unwrap();
        let binds =
            prepare_fuse_overlay_mounts(&rootfs, &ovl_dir, &ok_fuse, Some(&mounts_file)).unwrap();
        assert_eq!(binds.len(), 3);
        assert_eq!(binds[0].1, "/etc");
        assert_eq!(binds[1].1, "/usr");
        assert_eq!(binds[2].1, "/var");
        assert!(ovl_dir.join("etc/merged").is_dir());
        let persisted = read_persisted_fuse_mounts(&mounts_file);
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[0], ovl_dir.join("etc/merged"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn xephyr_args_respect_resizeable_fullscreen_wm_class_and_locale_title() {
        let auth = Path::new("/tmp/safebox-xauth");
        let resizeable = build_xephyr_args(":15", auth, "1280x720", false, true);
        assert!(resizeable.contains(&"-resizeable".to_string()));
        assert!(resizeable.windows(2).any(|w| w == ["-screen", "1280x720"]));
        assert!(resizeable
            .windows(2)
            .any(|w| w == ["-name", "SafeBoxWorkspace"]));
        assert!(resizeable
            .windows(2)
            .any(|w| w == ["-title", "SafeBox Secure Workspace (:15)"]));
        assert!(!resizeable.contains(&"-fullscreen".to_string()));

        let en_title = display::xephyr_utf8_window_title_for_locale(":10", Some("en_US.UTF-8"));
        assert_eq!(en_title, "SafeBox Secure Workspace (:10)");
        let tr_title = display::xephyr_utf8_window_title_for_locale(":10", Some("tr_TR.UTF-8"));
        assert_eq!(tr_title, "SafeBox Güvenli Çalışma Alanı (:10)");
        let default_title = display::xephyr_utf8_window_title_for_locale(":10", None);
        assert_eq!(default_title, "SafeBox Güvenli Çalışma Alanı (:10)");

        let no_name_args =
            build_xephyr_args_with_options(":10", auth, "1024x768", false, false, false, &en_title);
        assert!(!no_name_args.contains(&"-name".to_string()));
        assert!(no_name_args
            .windows(2)
            .any(|w| w == ["-title", "SafeBox Secure Workspace (:10)"]));

        let no_resize = build_xephyr_args(":15", auth, "1280x720", false, false);
        assert!(!no_resize.contains(&"-resizeable".to_string()));
        assert!(no_resize.windows(2).any(|w| w == ["-screen", "1280x720"]));

        let full = build_xephyr_args(":15", auth, "1280x720", true, true);
        assert!(full.contains(&"-fullscreen".to_string()));
        assert!(!full.contains(&"-resizeable".to_string()));
        assert!(!full.contains(&"-screen".to_string()));

        // Verify xephyr_supports_flag_with_timeout detects flags and times out hanging helpers.
        use std::os::unix::fs::PermissionsExt;
        let tmp = env::temp_dir().join(format!("safebox_xephyr_probe_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let ok_bin = tmp.join("xephyr-ok");
        fs::write(&ok_bin, "#!/bin/sh\necho 'usage: Xephyr -resizeable'\n").unwrap();
        fs::set_permissions(&ok_bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(xephyr_supports_flag_with_timeout(
            &ok_bin,
            "-resizeable",
            Duration::from_secs(2)
        ));

        let hang_bin = tmp.join("xephyr-hang");
        fs::write(&hang_bin, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&hang_bin, fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        assert!(!xephyr_supports_flag_with_timeout(
            &hang_bin,
            "-resizeable",
            Duration::from_millis(250)
        ));
        assert!(started.elapsed() < Duration::from_secs(2));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn squashfuse_and_fuse_overlay_uid_mapping_for_writable_sudo_mode() {
        let img = Path::new("/usr/share/safebox/rootfs.squashfs");
        let mnt = Path::new("/run/user/1000/safebox/rootfs-mnt");

        let ro_args = build_squashfuse_args(img, mnt, false, 1000, 1000);
        assert_eq!(ro_args, vec![img.as_os_str(), mnt.as_os_str()]);

        let rw_args = build_squashfuse_args(img, mnt, true, 1000, 1000);
        assert_eq!(
            rw_args,
            vec![
                std::ffi::OsStr::new("-o"),
                std::ffi::OsStr::new("uid=1000,gid=1000"),
                img.as_os_str(),
                mnt.as_os_str(),
            ]
        );

        let squash_opt = build_fuse_overlay_mount_option_with_squash(
            Path::new("/r/var"),
            Path::new("/o/var/upper"),
            Path::new("/o/var/work"),
            Some((1000, 1000)),
        );
        assert_eq!(
            squash_opt,
            "lowerdir=/r/var,upperdir=/o/var/upper,workdir=/o/var/work,squash_to_uid=1000,squash_to_gid=1000"
        );

        let tmp = env::temp_dir().join(format!("safebox_owner_chk_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("var/lib/apt/lists")).unwrap();
        fs::create_dir_all(tmp.join("usr")).unwrap();
        fs::create_dir_all(tmp.join("etc")).unwrap();
        let euid = sys::current_euid();
        let egid = sys::current_egid();
        assert!(!rootfs_has_unmapped_owner(&tmp, euid, egid));
        assert!(rootfs_has_unmapped_owner(&tmp, euid.wrapping_add(1), egid));

        let merged = merge_etc_account_lines(
            "root:x:0:0:root:/root:/usr/sbin/nologin\n_apt:x:100:65534::/nonexistent:/usr/sbin/nologin\n",
            "root:x:0:0:root:/root:/bin/bash\nsafebox:x:1000:1000:SafeBox User:/home/safebox:/bin/bash\n",
            true,
        );
        assert!(merged.contains("root:x:0:0:root:/root:/bin/bash\n"));
        assert!(merged.contains("_apt:x:100:65534::/nonexistent:/usr/sbin/nologin\n"));
        assert!(merged.contains("safebox:x:1000:1000:SafeBox User:/home/safebox:/bin/bash\n"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
