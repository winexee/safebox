//! SafeBox Enterprise Hardened Engine (Rust implementation).

mod config;
mod mock;
mod seccomp;
mod sys;

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use config::{
    find_in_path, parse_args, validate_rootfs, CliAction, RuntimePaths, SandboxConfig, SandboxMode,
    IMPORT_FREE_SPACE_HEADROOM_BYTES, MAX_IMPORT_FILE_BYTES, VERSION,
};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
const WATCHDOG_ENGINE_STALE_SECS: u32 = 15;
const WATCHDOG_DESKTOP_STALE_SECS: u32 = 20;
const DESKTOP_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const STOP_SIGTERM_WAIT: Duration = Duration::from_secs(3);
const STOP_SIGKILL_WAIT: Duration = Duration::from_secs(1);
const STOP_LOCK_WAIT: Duration = Duration::from_secs(5);

struct EngineLog {
    file: File,
}

impl EngineLog {
    fn open_append(path: &Path) -> Option<Self> {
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

    fn line(&mut self, msg: &str) {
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

fn log_early_error(path: &Path, msg: &str) {
    if let Some(mut log) = EngineLog::open_append(path) {
        log.line(msg);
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

struct RuntimeGuard {
    paths: RuntimePaths,
    xephyr: Option<Child>,
    xephyr_pid: Option<u32>,
    target_disp: Option<String>,
    xephyr_stderr_reader: Option<thread::JoinHandle<()>>,
    session_started: bool,
    cleaned_up: bool,
    log: Option<EngineLog>,
}

impl RuntimeGuard {
    fn new(paths: RuntimePaths) -> Self {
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

    fn cleanup(&mut self) {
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

fn ensure_runtime_dirs(paths: &RuntimePaths) -> std::io::Result<()> {
    fs::create_dir_all(&paths.log_dir)?;
    fs::create_dir_all(&paths.proc_mock_dir)?;
    fs::create_dir_all(paths.sys_mock_dir.join("devices/system/cpu"))?;
    fs::create_dir_all(&paths.etc_mock_dir)?;
    fs::create_dir_all(&paths.runtime_dir)?;
    let _ = fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700));
    Ok(())
}

fn print_help() {
    println!(
        "SafeBox Engine v{VERSION}\n\
         Kullanım:\n\
         \x20 safebox-core [SEÇENEKLER] [RAM_GB] [CPU_CORES] [RESOLUTION] [SHARE] [AUDIO] [NET] [SECCOMP]\n\
         \x20 safebox-core status [--json] [--rootfs <YOL>]\n\n\
         \x20 safebox-core stop     Çalışan SafeBox oturumunu durdur\n\
         Seçenekler:\n\
         \x20 --mode <host|rootfs> Varsayılan host modu veya izole RootFS modu\n\
         \x20 --desktop <ad>      auto, openbox, icewm, xfce veya cinnamon\n\
         \x20 --import-file <yol> Tek bir dosyanın salt okunur, geçici kopyasını aktar (en fazla 256 MiB)\n\
         \x20 --rootfs <YOL>      Varsayılan /var/lib/safebox/rootfs yerine özel RootFS yolu kullan (test amaçlı)\n\
         \x20 --share-dir <YOL>   Varsayılan paylaşım/varlık dizini yerine özel dizin kullan\n\
         \x20 -h, --help          Yardım metnini göster\n\
         \x20 -V, --version       Sürüm bilgisini göster"
    );
}

fn json_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn write_state_json(
    path: &Path,
    cfg: &SandboxConfig,
    effective_cores: usize,
    disp: &str,
    xephyr_pid: Option<u32>,
) {
    let core_pid = process::id();
    let proc_root = Path::new("/proc");
    let core_starttime = read_proc_starttime(proc_root, core_pid);
    let xephyr_starttime = xephyr_pid.and_then(|pid| read_proc_starttime(proc_root, pid));
    let payload = format!(
        "{{\n\
         \x20 \"version\": \"{}\",\n\
         \x20 \"core_pid\": {},\n\
         \x20 \"core_starttime\": {},\n\
         \x20 \"xephyr_pid\": {},\n\
         \x20 \"xephyr_starttime\": {},\n\
         \x20 \"display\": \"{}\",\n\
         \x20 \"ram_gb\": {},\n\
         \x20 \"cpu_cores\": {},\n\
         \x20 \"resolution\": \"{}\",\n\
         \x20 \"share_folder\": {},\n\
         \x20 \"audio\": {},\n\
         \x20 \"net\": {},\n\
         \x20 \"seccomp\": {}\n\
         }}\n",
        json_escape(VERSION),
        core_pid,
        core_starttime.map_or_else(|| "null".to_string(), |t| t.to_string()),
        xephyr_pid.map_or_else(|| "null".to_string(), |p| p.to_string()),
        xephyr_starttime.map_or_else(|| "null".to_string(), |t| t.to_string()),
        json_escape(disp),
        cfg.ram_gb,
        effective_cores,
        json_escape(&cfg.resolution),
        cfg.share_folder,
        cfg.audio,
        cfg.net,
        cfg.seccomp
    );
    let _ = fs::write(path, payload);
}

fn extract_json_raw_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let after_key = &json[pos + needle.len()..];
    let colon = after_key.find(':')?;
    let val = after_key[colon + 1..].trim_start();
    if let Some(rest) = val.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(&val[..end + 2])
    } else {
        let end = val.find([',', '}', '\n', '\r']).unwrap_or(val.len());
        Some(val[..end].trim())
    }
}

fn extract_json_u32(json: &str, key: &str) -> Option<u32> {
    extract_json_raw_value(json, key)?.parse::<u32>().ok()
}

fn extract_json_u64(json: &str, key: &str) -> Option<u64> {
    extract_json_raw_value(json, key)?.parse::<u64>().ok()
}

fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    match extract_json_raw_value(json, key)? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let raw = extract_json_raw_value(json, key)?;
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.to_string())
}

fn file_age_secs(path: &Path) -> Option<u32> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?.as_secs();
    Some(age.min(u32::MAX as u64) as u32)
}

fn read_proc_stat_fields(proc_root: &Path, pid: u32) -> Option<Vec<String>> {
    let raw = fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    let rparen = raw.rfind(')')?;
    let rest = raw.get(rparen + 2..)?;
    Some(rest.split_whitespace().map(str::to_string).collect())
}

fn read_proc_state(proc_root: &Path, pid: u32) -> Option<char> {
    let fields = read_proc_stat_fields(proc_root, pid)?;
    fields.first()?.chars().next()
}

fn read_proc_starttime(proc_root: &Path, pid: u32) -> Option<u64> {
    let fields = read_proc_stat_fields(proc_root, pid)?;
    fields.get(19)?.parse::<u64>().ok()
}

fn process_has_executable_at(proc_root: &Path, pid: u32, expected: &str) -> bool {
    fs::read_link(proc_root.join(pid.to_string()).join("exe"))
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_os_string()))
        .is_some_and(|name| name == expected)
}

fn process_in_safebox_scope_at(proc_root: &Path, pid: u32) -> bool {
    fs::read_to_string(proc_root.join(pid.to_string()).join("cgroup"))
        .is_ok_and(|cgroup| cgroup.contains("safebox-app.scope"))
}

fn process_command_contains_at(proc_root: &Path, pid: u32, argument: &str) -> bool {
    fs::read(proc_root.join(pid.to_string()).join("cmdline")).is_ok_and(|command| {
        String::from_utf8_lossy(&command)
            .split('\0')
            .any(|arg| arg == argument || arg.contains(argument))
    })
}

fn verify_target_identity(
    proc_root: &Path,
    pid: u32,
    expected_exe: &str,
    expected_starttime: Option<u64>,
    required_arg: Option<&str>,
    forbidden_arg: Option<&str>,
    require_scope: bool,
) -> bool {
    if pid == 0 {
        return false;
    }
    let pdir = proc_root.join(pid.to_string());
    if !pdir.is_dir() {
        return false;
    }
    if read_proc_state(proc_root, pid) == Some('Z') {
        return false;
    }
    if !process_has_executable_at(proc_root, pid, expected_exe) {
        return false;
    }
    if let Some(exp_start) = expected_starttime {
        if read_proc_starttime(proc_root, pid) != Some(exp_start) {
            return false;
        }
    }
    if let Some(arg) = required_arg {
        if !process_command_contains_at(proc_root, pid, arg) {
            return false;
        }
    }
    if let Some(bad) = forbidden_arg {
        if process_command_contains_at(proc_root, pid, bad) {
            return false;
        }
    }
    !require_scope || process_in_safebox_scope_at(proc_root, pid)
}

fn cgroup_resource_usage(
    pid: u32,
    proc_root: &Path,
    cgroup_root: &Path,
) -> (Option<u64>, Option<u64>) {
    let cgroup = fs::read_to_string(proc_root.join(pid.to_string()).join("cgroup")).ok();
    let Some(relative) = cgroup
        .as_deref()
        .and_then(|contents| contents.lines().find_map(|line| line.strip_prefix("0::")))
        .and_then(|path| path.strip_prefix('/'))
        .map(Path::new)
    else {
        return (None, None);
    };
    if relative.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return (None, None);
    }

    let directory = cgroup_root.join(relative);
    let memory_bytes = fs::read_to_string(directory.join("memory.current"))
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok());
    let cpu_usage_usec = fs::read_to_string(directory.join("cpu.stat"))
        .ok()
        .and_then(|stats| {
            stats.lines().find_map(|line| {
                let mut fields = line.split_whitespace();
                (fields.next()? == "usage_usec").then(|| fields.next()?.parse::<u64>().ok())?
            })
        });
    (memory_bytes, cpu_usage_usec)
}

fn missing_host_mode_requirements() -> Vec<&'static str> {
    ["bwrap", "Xephyr"]
        .into_iter()
        .filter(|name| find_in_path(name).is_none())
        .collect()
}

fn build_status_json_payload(
    paths: &RuntimePaths,
    rootfs: &Path,
    proc_root: &Path,
    cgroup_root: &Path,
) -> String {
    let rootfs_ok = validate_rootfs(rootfs);
    let host_mode_missing = missing_host_mode_requirements();
    let host_mode_ok = host_mode_missing.is_empty();
    let host_mode_missing_json = format!(
        "[{}]",
        host_mode_missing
            .iter()
            .map(|name| format!("\"{}\"", json_escape(name)))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let bwrap_raw = fs::read_to_string(&paths.bwrap_json).unwrap_or_default();
    let state_raw = fs::read_to_string(&paths.state_json).unwrap_or_default();

    let state_core_pid = extract_json_u32(&state_raw, "core_pid");
    let state_core_starttime = extract_json_u64(&state_raw, "core_starttime");
    let state_xephyr_pid = extract_json_u32(&state_raw, "xephyr_pid");
    let state_xephyr_starttime = extract_json_u64(&state_raw, "xephyr_starttime");
    let state_display = extract_json_string(&state_raw, "display");

    let candidate_pid = extract_json_u32(&bwrap_raw, "child-pid").filter(|&p| p > 0);
    let mut active_child_pid: Option<u32> = None;
    let mut cgroup_ok = false;
    let mut no_new_privs: Option<String> = None;
    let mut seccomp_mode: Option<String> = None;
    let mut cpus_allowed: Option<String> = None;

    if let Some(pid) = candidate_pid {
        let pdir = proc_root.join(pid.to_string());
        let starttime_ok = match (state_core_starttime, read_proc_starttime(proc_root, pid)) {
            (Some(core_ts), Some(bwrap_ts)) => bwrap_ts >= core_ts,
            _ => true,
        };
        let exe_ok = if pdir.join("exe").exists() {
            process_has_executable_at(proc_root, pid, "bwrap")
        } else {
            true
        };
        let cgroup_ok_now = process_in_safebox_scope_at(proc_root, pid);
        let cmdline_ok = process_command_contains_at(proc_root, pid, "safebox-sandbox");
        if pdir.is_dir()
            && read_proc_state(proc_root, pid) != Some('Z')
            && exe_ok
            && starttime_ok
            && (cgroup_ok_now || cmdline_ok)
        {
            active_child_pid = Some(pid);
            cgroup_ok = cgroup_ok_now;
            if let Ok(st) = fs::read_to_string(pdir.join("status")) {
                for line in st.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        let val = v.trim().to_string();
                        match k.trim() {
                            "NoNewPrivs" => no_new_privs = Some(val),
                            "Seccomp" => seccomp_mode = Some(val),
                            "Cpus_allowed_list" => cpus_allowed = Some(val),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    let check_proc_component =
        |pid_opt: Option<u32>, exe: &str, exp_start: Option<u64>, req_arg: Option<&str>| -> bool {
            let Some(pid) = pid_opt else {
                return false;
            };
            let pdir = proc_root.join(pid.to_string());
            if !pdir.is_dir() || read_proc_state(proc_root, pid) == Some('Z') {
                return false;
            }
            if pdir.join("exe").exists() && !process_has_executable_at(proc_root, pid, exe) {
                return false;
            }
            if let Some(exp) = exp_start {
                if let Some(cur) = read_proc_starttime(proc_root, pid) {
                    if cur != exp {
                        return false;
                    }
                } else if pdir.join("stat").exists() {
                    return false;
                }
            }
            if let Some(arg) = req_arg {
                if pdir.join("cmdline").exists()
                    && !process_command_contains_at(proc_root, pid, arg)
                {
                    return false;
                }
            }
            true
        };

    let engine_alive =
        check_proc_component(state_core_pid, "safebox-core", state_core_starttime, None);
    let xephyr_alive = check_proc_component(
        state_xephyr_pid,
        "Xephyr",
        state_xephyr_starttime,
        state_display.as_deref(),
    );
    let xephyr_stopped = state_xephyr_pid
        .is_some_and(|pid| matches!(read_proc_state(proc_root, pid), Some('T' | 't')));
    let bwrap_alive = active_child_pid.is_some();
    let running = bwrap_alive || engine_alive || xephyr_alive;

    let watchdog_age_secs = if running {
        file_age_secs(&paths.engine_heartbeat)
    } else {
        None
    };
    let desktop_age_secs = if running {
        file_age_secs(&paths.desktop_heartbeat)
    } else {
        None
    };
    let desktop_responsive = if !running {
        None
    } else if !xephyr_alive || xephyr_stopped {
        Some(false)
    } else if let Some(age) = desktop_age_secs {
        Some(age < WATCHDOG_DESKTOP_STALE_SECS)
    } else if watchdog_age_secs.is_some_and(|age| age >= WATCHDOG_DESKTOP_STALE_SECS) {
        Some(false)
    } else {
        None
    };

    let health_state = if !running {
        "idle"
    } else if state_xephyr_pid.is_some() && !xephyr_alive {
        "xephyr_dead"
    } else if state_core_pid.is_some() && (!bwrap_alive || !engine_alive) {
        "degraded"
    } else if watchdog_age_secs.is_none_or(|age| age >= WATCHDOG_ENGINE_STALE_SECS) {
        "engine_unresponsive"
    } else if desktop_responsive == Some(false) {
        "desktop_unresponsive"
    } else {
        "healthy"
    };

    let (memory_usage_bytes, cpu_usage_usec) = active_child_pid.map_or((None, None), |pid| {
        cgroup_resource_usage(pid, proc_root, cgroup_root)
    });
    let core_pid = if running { state_core_pid } else { None };
    let xephyr_pid = if running { state_xephyr_pid } else { None };
    let display = if running { state_display } else { None };
    let resolution = if running {
        extract_json_string(&state_raw, "resolution")
    } else {
        None
    };
    let ram_gb = if running {
        extract_json_u32(&state_raw, "ram_gb")
    } else {
        None
    };
    let cpu_cores = if running {
        extract_json_u32(&state_raw, "cpu_cores")
    } else {
        None
    };
    let net = if running {
        extract_json_bool(&state_raw, "net")
    } else {
        None
    };
    let seccomp_cfg = if running {
        extract_json_bool(&state_raw, "seccomp")
    } else {
        None
    };
    let audio = if running {
        extract_json_bool(&state_raw, "audio")
    } else {
        None
    };
    let share_folder = if running {
        extract_json_bool(&state_raw, "share_folder")
    } else {
        None
    };

    let opt_u32 = |v: Option<u32>| v.map_or_else(|| "null".to_string(), |n| n.to_string());
    let opt_u64 = |v: Option<u64>| v.map_or_else(|| "null".to_string(), |n| n.to_string());
    let opt_bool = |v: Option<bool>| v.map_or_else(|| "null".to_string(), |b| b.to_string());
    let opt_str = |v: Option<String>| {
        v.map_or_else(
            || "null".to_string(),
            |s| format!("\"{}\"", json_escape(&s)),
        )
    };

    format!(
        "{{\n\
         \x20 \"version\": \"{}\",\n\
         \x20 \"desktop\": \"Cinnamon 2D\",\n\
         \x20 \"running\": {running},\n\
         \x20 \"engine_alive\": {engine_alive},\n\
         \x20 \"bwrap_alive\": {bwrap_alive},\n\
         \x20 \"xephyr_alive\": {xephyr_alive},\n\
         \x20 \"health_state\": \"{health_state}\",\n\
         \x20 \"rootfs_ok\": {rootfs_ok},\n\
         \x20 \"host_mode_ok\": {host_mode_ok},\n\
         \x20 \"host_mode_missing\": {host_mode_missing_json},\n\
         \x20 \"rootfs_path\": \"{}\",\n\
         \x20 \"runtime_dir\": \"{}\",\n\
         \x20 \"child_pid\": {},\n\
         \x20 \"core_pid\": {},\n\
         \x20 \"xephyr_pid\": {},\n\
         \x20 \"display\": {},\n\
         \x20 \"resolution\": {},\n\
         \x20 \"ram_gb\": {},\n\
         \x20 \"cpu_cores\": {},\n\
         \x20 \"net\": {},\n\
         \x20 \"seccomp\": {},\n\
         \x20 \"audio\": {},\n\
         \x20 \"share_folder\": {},\n\
         \x20 \"cgroup_ok\": {cgroup_ok},\n\
         \x20 \"no_new_privs\": {},\n\
         \x20 \"seccomp_mode\": {},\n\
         \x20 \"cpus_allowed\": {},\n\
         \x20 \"watchdog_age_secs\": {},\n\
         \x20 \"desktop_age_secs\": {},\n\
         \x20 \"desktop_responsive\": {},\n\
         \x20 \"watchdog_engine_stale_secs\": {WATCHDOG_ENGINE_STALE_SECS},\n\
         \x20 \"watchdog_desktop_stale_secs\": {WATCHDOG_DESKTOP_STALE_SECS},\n\
         \x20 \"memory_usage_bytes\": {},\n\
         \x20 \"cpu_usage_usec\": {}\n\
         }}",
        json_escape(VERSION),
        json_escape(&rootfs.to_string_lossy()),
        json_escape(&paths.runtime_dir.to_string_lossy()),
        opt_u32(active_child_pid),
        opt_u32(core_pid),
        opt_u32(xephyr_pid),
        opt_str(display),
        opt_str(resolution),
        opt_u32(ram_gb),
        opt_u32(cpu_cores),
        opt_bool(net),
        opt_bool(seccomp_cfg),
        opt_bool(audio),
        opt_bool(share_folder),
        opt_str(no_new_privs),
        opt_str(seccomp_mode),
        opt_str(cpus_allowed),
        opt_u32(watchdog_age_secs),
        opt_u32(desktop_age_secs),
        opt_bool(desktop_responsive),
        opt_u64(memory_usage_bytes),
        opt_u64(cpu_usage_usec),
    )
}

fn run_status(json: bool, rootfs: &Path) -> i32 {
    let paths = RuntimePaths::from_env();
    let payload = build_status_json_payload(
        &paths,
        rootfs,
        Path::new("/proc"),
        Path::new("/sys/fs/cgroup"),
    );
    if json {
        println!("{payload}");
    } else if let Some(pid) = extract_json_u32(&payload, "child_pid") {
        println!("SafeBox Durumu: Çalışıyor (PID: {pid})\nMasaüstü: Cinnamon 2D");
    } else {
        println!("SafeBox Durumu: Hazır (Çalışan oturum yok)\nMasaüstü: Cinnamon 2D");
    }
    sys::EXIT_OK
}

fn exec_bwrap_bridge(bwrap_json: &Path, seccomp_bpf: Option<&Path>, cmd: &[String]) -> i32 {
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
        if !unix_sock.exists() && !lock.exists() {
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
        match child.try_wait() {
            Ok(Some(status)) => {
                guard.log_line(&format!(
                    "[HATA] Xephyr {disp} ekranı için soket hazır olmadan kapandı (durum: {status})."
                ));
                guard.xephyr = Some(child);
                return false;
            }
            Err(error) => {
                guard.log_line(&format!("[HATA] Xephyr {disp} ekranı izlenemedi: {error}"));
                guard.xephyr = Some(child);
                return false;
            }
            Ok(None) => {}
        }
        if sock_path.exists() {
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

fn build_host_mount_args(host_root: &Path, network: bool) -> Result<Vec<String>, String> {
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
        ("hosts", false, false),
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
            if private_dir.is_dir() && fs::read_dir(&private_dir).is_ok() {
                args.extend(["--tmpfs".into(), "/etc/ssl/private".into()]);
            }
        }
    }
    Ok(args)
}

fn build_bwrap_args(
    cfg: &SandboxConfig,
    paths: &RuntimePaths,
    disp: &str,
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

    let mut args: Vec<String> = vec![
        "--clearenv".into(),
        "--unshare-user".into(),
        "--unshare-ipc".into(),
        "--unshare-pid".into(),
        "--unshare-uts".into(),
        "--unshare-cgroup-try".into(),
        "--uid".into(),
        "1000".into(),
        "--gid".into(),
        "1000".into(),
        "--hostname".into(),
        "safebox-sandbox".into(),
    ];

    match cfg.mode {
        SandboxMode::Rootfs => {
            push_bind(&mut args, "--ro-bind", &cfg.rootfs, "/");
            for f in [
                "passwd",
                "group",
                "shadow",
                "nsswitch.conf",
                "hostname",
                "hosts",
            ] {
                push_bind(
                    &mut args,
                    "--ro-bind",
                    &cfg.share_dir.join("guest-etc").join(f),
                    &format!("/etc/{f}"),
                );
            }
        }
        SandboxMode::Host => {
            args.extend(build_host_mount_args(Path::new("/"), cfg.net)?);
            for f in ["passwd", "group", "nsswitch.conf", "hostname"] {
                push_bind(
                    &mut args,
                    "--ro-bind",
                    &cfg.share_dir.join("guest-etc").join(f),
                    &format!("/etc/{f}"),
                );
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
    if let Some(import_file) = cfg.import_file.as_ref() {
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
        "--tmpfs".into(),
        "/var".into(),
        "--dir".into(),
        "/var/tmp".into(),
        "--dir".into(),
        "/var/lib/dbus".into(),
    ]);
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
        "--dir".into(),
        "/home/safebox/.local/bin".into(),
        "--setenv".into(),
        "HOME".into(),
        "/home/safebox".into(),
        "--setenv".into(),
        "USER".into(),
        "safebox".into(),
        "--setenv".into(),
        "LOGNAME".into(),
        "safebox".into(),
        "--setenv".into(),
        "DISPLAY".into(),
        disp.to_string(),
        "--setenv".into(),
        "PATH".into(),
        "/home/safebox/.local/bin:/usr/local/bin:/usr/bin:/bin".into(),
        "--setenv".into(),
        "SAFEBOX_SHARE".into(),
        if share_enabled { "1" } else { "0" }.into(),
        "--setenv".into(),
        "SAFEBOX_DESKTOP".into(),
        cfg.desktop.as_str().into(),
        "--chdir".into(),
        "/home/safebox".into(),
    ]);
    if cfg.mode == SandboxMode::Rootfs {
        args.extend([
            "--ro-bind-try".into(),
            "/usr/share/icons".into(),
            "/usr/share/icons".into(),
            "--ro-bind-try".into(),
            "/usr/share/themes".into(),
            "/usr/share/themes".into(),
        ]);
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
        if cfg.mode == SandboxMode::Rootfs {
            let resolved_dir = Path::new("/run/systemd/resolve");
            if resolved_dir.is_dir() {
                push_bind(&mut args, "--ro-bind", resolved_dir, "/run/systemd/resolve");
            }
            let resolv_conf = Path::new("/etc/resolv.conf");
            if resolv_conf.is_file() {
                push_bind(&mut args, "--ro-bind-try", resolv_conf, "/etc/resolv.conf");
            }
        }
    } else {
        emit("[BİLGİ] Ağ namespace'i tamamen izole ediliyor (İnternet yok).");
        args.push("--unshare-net".into());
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
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let share_host = home.join("SafeBox-Paylasim");
        let _ = fs::create_dir_all(&share_host);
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

    let disp_num = disp.strip_prefix(':').unwrap_or(disp);
    let x11_sock = format!("/tmp/.X11-unix/X{disp_num}");
    args.extend(["--bind".into(), x11_sock.clone(), x11_sock]);
    args.extend(["--info-fd".into(), "8".into()]);

    if cfg.seccomp {
        args.extend(["--seccomp".into(), "7".into()]);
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

fn resolve_cpu_affinity(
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

fn validate_import_filename(path: &Path) -> Result<String, String> {
    let name = path
        .file_name()
        .ok_or_else(|| "[HATA] --import-file geçerli bir dosya adı içermelidir.".to_string())?
        .to_string_lossy()
        .into_owned();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(format!(
            "[HATA] Geçersiz içe aktarma dosya adı: {}",
            path.display()
        ));
    }
    Ok(name)
}

fn clear_import_files(paths: &RuntimePaths) -> std::io::Result<()> {
    for path in [&paths.imported_file, &paths.imported_file_tmp] {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn stage_import_file(source: &Path, paths: &RuntimePaths) -> Result<PathBuf, String> {
    stage_import_file_with_limits(
        source,
        paths,
        MAX_IMPORT_FILE_BYTES,
        IMPORT_FREE_SPACE_HEADROOM_BYTES,
        None,
    )
}

fn stage_import_file_with_limits(
    source: &Path,
    paths: &RuntimePaths,
    max_bytes: u64,
    headroom_bytes: u64,
    available_space_override: Option<u64>,
) -> Result<PathBuf, String> {
    let _ = validate_import_filename(source)?;
    let resolved = fs::canonicalize(source).map_err(|error| {
        format!(
            "Could not resolve import file {}: {error}",
            source.display()
        )
    })?;
    let meta = fs::metadata(&resolved).map_err(|error| {
        format!(
            "Could not inspect import file {}: {error}",
            source.display()
        )
    })?;
    if !meta.is_file() {
        return Err(format!(
            "Import source is not a regular file: {}",
            source.display()
        ));
    }
    let declared_size = meta.len();
    if declared_size > max_bytes {
        return Err(format!(
            "Import file exceeds maximum allowed size ({declared_size} bytes > {max_bytes} bytes): {}",
            source.display()
        ));
    }

    fs::create_dir_all(&paths.runtime_dir)
        .map_err(|error| format!("Could not prepare import runtime dir: {error}"))?;
    let _ = fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700));

    let free_bytes = match available_space_override {
        Some(bytes) => bytes,
        None => sys::available_disk_space_bytes(&paths.runtime_dir)
            .map_err(|error| format!("Could not check staging free disk space: {error}"))?,
    };
    let required_bytes = declared_size.saturating_add(headroom_bytes);
    if free_bytes < required_bytes {
        return Err(format!(
            "Insufficient free disk space in staging directory (available: {free_bytes} bytes, required: {required_bytes} bytes)."
        ));
    }

    let input = File::open(&resolved)
        .map_err(|error| format!("Could not open import file {}: {error}", source.display()))?;
    if !input
        .metadata()
        .map_err(|error| {
            format!(
                "Could not inspect import file {}: {error}",
                source.display()
            )
        })?
        .is_file()
    {
        return Err(format!(
            "Import source is not a regular file: {}",
            source.display()
        ));
    }

    clear_import_files(paths)
        .map_err(|error| format!("Could not prepare import staging: {error}"))?;
    let temporary = &paths.imported_file_tmp;
    let staged = &paths.imported_file;
    let result = (|| {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temporary)
            .map_err(|error| format!("Could not create import staging file: {error}"))?;
        let mut bounded = input.take(max_bytes.saturating_add(1));
        let copied = std::io::copy(&mut bounded, &mut output)
            .map_err(|error| format!("Could not copy import file: {error}"))?;
        if copied > max_bytes {
            return Err(format!(
                "Import file grew beyond maximum allowed size ({max_bytes} bytes) while copying: {}",
                source.display()
            ));
        }
        output
            .sync_all()
            .map_err(|error| format!("Could not sync import file: {error}"))?;
        fs::set_permissions(temporary, fs::Permissions::from_mode(0o400))
            .map_err(|error| format!("Could not protect import copy: {error}"))?;
        fs::rename(temporary, staged)
            .map_err(|error| format!("Could not finalize import copy: {error}"))?;
        Ok(staged.clone())
    })();
    if result.is_err() {
        let _ = clear_import_files(paths);
    }
    result
}

fn run_engine(cfg: SandboxConfig) -> i32 {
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
                    guard.log_line(&format!(
                        "[HATA] Xephyr beklenmedik biçimde kapandı (durum: {status}, çıkış kodu: {}).",
                        status.code().map_or_else(|| "sinyal".into(), |code| code.to_string())
                    ));
                    stop_sandbox_child(systemd_child);
                    return sys::EXIT_MISSING_TOOL_OR_XEPHYR;
                }
                Err(error) => {
                    abort_probe(&mut desktop_probe);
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

fn stop_active_sandbox(paths: &RuntimePaths) -> i32 {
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

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let exit_code = match parse_args(&args) {
        Ok(CliAction::Help) => {
            print_help();
            sys::EXIT_OK
        }
        Ok(CliAction::Version) => {
            println!("safebox-core {VERSION}");
            sys::EXIT_OK
        }
        Ok(CliAction::Status { json, rootfs }) => run_status(json, &rootfs),
        Ok(CliAction::Stop) => stop_active_sandbox(&RuntimePaths::from_env()),
        Ok(CliAction::ExecBwrap {
            bwrap_json,
            seccomp_bpf,
            cmd,
        }) => exec_bwrap_bridge(&bwrap_json, seccomp_bpf.as_deref(), &cmd),
        Ok(CliAction::Run(cfg)) => run_engine(cfg),
        Err(err_msg) => {
            let paths = RuntimePaths::from_env();
            let _ = ensure_runtime_dirs(&paths);
            if let Some(mut log) = EngineLog::open_append(&paths.engine_log) {
                log.line(&err_msg);
            }
            eprintln!("{err_msg}");
            sys::EXIT_INVALID_ARGS
        }
    };
    process::exit(exit_code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DesktopEnvironment;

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
            desktop: DesktopEnvironment::Cinnamon,
            ram_gb: 2,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir,
            import_file: None,
        };
        let mut log = None;
        let args = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap();
        assert!(args.contains(&"--unshare-cgroup-try".to_string()));
        assert!(args.contains(&"--unshare-net".to_string()));
        assert!(args.windows(2).any(|w| w == ["--seccomp", "7"]));
        assert!(args.windows(2).any(|w| w == ["--info-fd", "8"]));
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
            ram_gb: 2,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            share_folder: true,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("unused-rootfs"),
            share_dir: share_dir.clone(),
            import_file: None,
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
        for mount in args.windows(3) {
            if matches!(
                mount[0].as_str(),
                "--ro-bind" | "--bind" | "--ro-bind-try" | "--bind-try" | "--dev-bind"
            ) {
                let source = Path::new(&mount[1]);
                assert!(
                    !source.starts_with("/home") || source.starts_with(&share_dir),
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
        assert!(args.contains(&"--unshare-user".to_string()));
        assert!(args.contains(&"--unshare-pid".to_string()));
        assert!(args.contains(&"--unshare-ipc".to_string()));
        assert!(args.contains(&"--unshare-uts".to_string()));
        assert!(args.contains(&"--unshare-cgroup-try".to_string()));
        assert!(args.windows(2).any(|args| args == ["--seccomp", "7"]));
        assert!(!args.iter().any(|arg| arg == "/etc/resolv.conf"));
        assert!(!args.iter().any(|arg| arg == "/tmp/.X11-unix/X0"));
        assert!(!args.iter().any(|arg| arg == "/dev/dri"));
        assert!(!args.iter().any(|arg| arg.starts_with("/dev/nvidia")));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_file_is_staged_private_and_bound_read_only() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("run")).unwrap();
        let source = tmp.join("suspicious sample.txt");
        fs::write(&source, b"sample contents").unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let staged = stage_import_file(&source, &paths).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"sample contents");
        assert!(stage_import_file(&tmp, &paths).is_err());
        assert_eq!(
            fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
            0o400
        );

        let share_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../usr/share/safebox")
            .canonicalize()
            .unwrap();
        let cfg = SandboxConfig {
            mode: SandboxMode::Rootfs,
            desktop: DesktopEnvironment::Auto,
            ram_gb: 2,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir,
            import_file: Some(source.clone()),
        };
        let mut log = None;
        let args = build_bwrap_args(&cfg, &paths, ":10", &mut log).unwrap();
        assert!(args.windows(3).any(|mount| {
            mount
                == [
                    "--ro-bind",
                    staged.to_str().unwrap(),
                    "/home/safebox/Imported/suspicious sample.txt",
                ]
        }));
        assert!(!args.iter().any(|arg| arg == source.to_str().unwrap()));
        let _ = fs::remove_dir_all(tmp);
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
        assert!(args.windows(3).any(|args| args
            == [
                "--ro-bind",
                tmp.join("etc/hosts").to_str().unwrap(),
                "/etc/hosts"
            ]));
        for missing in [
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
    fn validate_rootfs_requires_marker_bash_and_cinnamon() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_rootfs_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("bin")).unwrap();
        fs::create_dir_all(tmp.join("usr/bin")).unwrap();

        assert!(!validate_rootfs(&tmp));
        fs::write(tmp.join(".safebox-rootfs-complete"), b"").unwrap();
        assert!(!validate_rootfs(&tmp));

        for p in [tmp.join("bin/bash"), tmp.join("usr/bin/cinnamon")] {
            fs::write(&p, b"#!/bin/sh\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(validate_rootfs(&tmp));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn status_json_reports_idle_and_active_state() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_status_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("run")).unwrap();
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");
        fs::create_dir_all(proc_root.join("4242")).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        let rootfs = tmp.join("rootfs");
        let idle = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&idle, "running"), Some(false));
        assert_eq!(extract_json_bool(&idle, "rootfs_ok"), Some(false));
        assert!(extract_json_bool(&idle, "host_mode_ok").is_some());

        fs::write(&paths.bwrap_json, r#"{"child-pid": 4242}"#).unwrap();
        fs::write(paths.runtime_dir.join("safebox-heartbeat"), b"alive\n").unwrap();
        fs::write(
            &paths.state_json,
            r#"{"core_pid": 4000, "xephyr_pid": 4001, "display": ":10", "ram_gb": 4, "cpu_cores": 2, "resolution": "1366x768", "share_folder": true, "audio": false, "net": true, "seccomp": true}"#,
        )
        .unwrap();
        fs::write(
            proc_root.join("4242/cgroup"),
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/safebox-app.scope\n",
        )
        .unwrap();
        fs::write(
            proc_root.join("4242/status"),
            "NoNewPrivs:\t1\nSeccomp:\t2\nCpus_allowed_list:\t0-1\n",
        )
        .unwrap();
        let active_cgroup = cgroup_root
            .join("user.slice/user-1000.slice/user@1000.service/app.slice/safebox-app.scope");
        fs::create_dir_all(&active_cgroup).unwrap();
        fs::write(active_cgroup.join("memory.current"), "9437184\n").unwrap();
        fs::write(active_cgroup.join("cpu.stat"), "usage_usec 7654321\n").unwrap();

        let active = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&active, "running"), Some(true));
        assert_eq!(extract_json_u32(&active, "watchdog_age_secs"), Some(0));
        assert_eq!(
            extract_json_u64(&active, "memory_usage_bytes"),
            Some(9_437_184)
        );
        assert_eq!(extract_json_u64(&active, "cpu_usage_usec"), Some(7_654_321));
        assert_eq!(extract_json_u32(&active, "child_pid"), Some(4242));
        assert_eq!(extract_json_bool(&active, "cgroup_ok"), Some(true));
        assert_eq!(
            extract_json_string(&active, "no_new_privs"),
            Some("1".into())
        );
        assert_eq!(
            extract_json_string(&active, "seccomp_mode"),
            Some("2".into())
        );
        assert_eq!(extract_json_string(&active, "display"), Some(":10".into()));
        let _ = fs::remove_dir_all(&tmp);
    }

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
    fn watchdog_distinguishes_engine_xephyr_and_frozen_desktop_and_rejects_pid_reuse() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_watchdog_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = RuntimePaths::for_test_base(&tmp);
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");
        fs::create_dir_all(proc_root.join("4242")).unwrap();
        fs::create_dir_all(proc_root.join("4000")).unwrap();
        fs::create_dir_all(proc_root.join("4001")).unwrap();

        std::os::unix::fs::symlink("/usr/bin/bwrap", proc_root.join("4242/exe")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/safebox-core", proc_root.join("4000/exe")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/Xephyr", proc_root.join("4001/exe")).unwrap();
        let mkstat = |comm: &str, state: char, starttime: u64| {
            let mut line = format!("1 ({comm}) {state} ");
            for _ in 1..19 {
                line.push_str("0 ");
            }
            line.push_str(&format!("{starttime} 0 0\n"));
            line
        };
        fs::write(
            proc_root.join("4000/stat"),
            mkstat("safebox-core", 'S', 100),
        )
        .unwrap();
        fs::write(proc_root.join("4001/stat"), mkstat("Xephyr", 'S', 110)).unwrap();
        fs::write(proc_root.join("4001/cmdline"), b"/usr/bin/Xephyr\0:10\0").unwrap();
        fs::write(proc_root.join("4242/stat"), mkstat("bwrap", 'S', 120)).unwrap();
        fs::write(
            proc_root.join("4242/cgroup"),
            "0::/user.slice/safebox-app.scope\n",
        )
        .unwrap();

        fs::write(&paths.bwrap_json, r#"{"child-pid": 4242}"#).unwrap();
        fs::write(
            &paths.state_json,
            r#"{"core_pid": 4000, "core_starttime": 100, "xephyr_pid": 4001, "xephyr_starttime": 110, "display": ":10", "ram_gb": 4, "cpu_cores": 2, "resolution": "1366x768", "share_folder": false, "audio": false, "net": false, "seccomp": true}"#,
        )
        .unwrap();
        fs::write(&paths.engine_heartbeat, b"alive\n").unwrap();
        fs::write(&paths.desktop_heartbeat, b"alive\n").unwrap();

        let rootfs = tmp.join("rootfs");
        let healthy = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(
            extract_json_string(&healthy, "health_state"),
            Some("healthy".into())
        );
        assert_eq!(extract_json_bool(&healthy, "engine_alive"), Some(true));
        assert_eq!(extract_json_bool(&healthy, "xephyr_alive"), Some(true));
        assert_eq!(extract_json_bool(&healthy, "bwrap_alive"), Some(true));
        assert_eq!(
            extract_json_bool(&healthy, "desktop_responsive"),
            Some(true)
        );

        // Engine alive while Xephyr stopped ('T') -> frozen desktop (distinct from dead Xephyr)
        fs::write(proc_root.join("4001/stat"), mkstat("Xephyr", 'T', 110)).unwrap();
        let frozen = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(
            extract_json_string(&frozen, "health_state"),
            Some("desktop_unresponsive".into())
        );
        assert_eq!(extract_json_bool(&frozen, "engine_alive"), Some(true));
        assert_eq!(extract_json_bool(&frozen, "xephyr_alive"), Some(true));
        assert_eq!(
            extract_json_bool(&frozen, "desktop_responsive"),
            Some(false)
        );

        // Reused Xephyr PID (different starttime) -> Xephyr dead
        fs::write(proc_root.join("4001/stat"), mkstat("Xephyr", 'S', 999)).unwrap();
        let reused_x = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&reused_x, "xephyr_alive"), Some(false));
        assert_eq!(
            extract_json_string(&reused_x, "health_state"),
            Some("xephyr_dead".into())
        );

        // bwrap dead while engine & Xephyr alive -> degraded
        fs::write(proc_root.join("4001/stat"), mkstat("Xephyr", 'S', 110)).unwrap();
        fs::remove_dir_all(proc_root.join("4242")).unwrap();
        let bwrap_dead = build_status_json_payload(&paths, &rootfs, &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&bwrap_dead, "running"), Some(true));
        assert_eq!(extract_json_bool(&bwrap_dead, "bwrap_alive"), Some(false));
        assert_eq!(extract_json_bool(&bwrap_dead, "engine_alive"), Some(true));
        assert_eq!(
            extract_json_string(&bwrap_dead, "health_state"),
            Some("degraded".into())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn import_file_hardening_limits_cleanup_special_chars_and_reuse() {
        let tmp = std::env::temp_dir().join(format!("safebox_import_hard_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);

        // Missing file & directory rejected
        assert!(stage_import_file(&tmp.join("missing.txt"), &paths).is_err());
        assert!(stage_import_file(&tmp, &paths).is_err());

        // Special characters supported & mounted read-only under /home/safebox/Imported
        let special = tmp.join("odd 'name\" $(id) [2] & üğşçö.txt");
        fs::write(&special, b"first import payload").unwrap();
        let staged1 = stage_import_file(&special, &paths).unwrap();
        assert_eq!(fs::read(&staged1).unwrap(), b"first import payload");
        assert_eq!(
            fs::metadata(&staged1).unwrap().permissions().mode() & 0o777,
            0o400
        );

        // Oversized check rejects > MAX_IMPORT_FILE_BYTES without creating staged artifacts
        let fresh_paths = RuntimePaths::for_test_base(&tmp.join("fresh"));
        let oversized = tmp.join("too_big.bin");
        let f = File::create(&oversized).unwrap();
        f.set_len(MAX_IMPORT_FILE_BYTES + 1).unwrap();
        let oversize_err = stage_import_file(&oversized, &fresh_paths).unwrap_err();
        assert!(oversize_err.contains("exceeds maximum allowed size"));
        assert!(!fresh_paths.imported_file.exists());
        assert!(!fresh_paths.imported_file_tmp.exists());

        // Insufficient disk space check rejects BEFORE copying
        let small2 = tmp.join("second_file.txt");
        fs::write(&small2, b"second import payload").unwrap();
        let space_err = stage_import_file_with_limits(&small2, &fresh_paths, 1024, 1024, Some(512))
            .unwrap_err();
        assert!(space_err.contains("Insufficient free disk space"));
        assert!(!fresh_paths.imported_file.exists());
        assert!(!fresh_paths.imported_file_tmp.exists());

        // Partial/failed copy (simulated via read cap overflow or unwritable tmp) removes temp/staged copy
        fs::create_dir_all(&fresh_paths.runtime_dir).unwrap();
        fs::write(&fresh_paths.imported_file_tmp, b"partial-stale").unwrap();
        // Force OpenOptions/write failure or read overflow by racing a growing file simulation via symlink-free small max
        let copy_fail = stage_import_file_with_limits(&small2, &fresh_paths, 4, 0, Some(4096));
        assert!(copy_fail.is_err());
        assert!(!fresh_paths.imported_file.exists());

        // Sequential second staging cleanly replaces previous copy and cleans up on RuntimeGuard drop
        let staged2 = stage_import_file(&small2, &paths).unwrap();
        assert_eq!(fs::read(&staged2).unwrap(), b"second import payload");
        let mut guard = RuntimeGuard::new(paths.clone());
        guard.session_started = true;
        guard.cleanup();
        assert!(!paths.imported_file.exists());
        assert!(!paths.imported_file_tmp.exists());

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
        // Readable /etc/ssl/private on host is masked with --tmpfs
        assert!(args
            .windows(2)
            .any(|w| w == ["--tmpfs", "/etc/ssl/private"]));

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
}
