//! Runtime status, cgroup resource telemetry, /proc inspection, and JSON helpers.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process;
use std::time::SystemTime;

use crate::config::{
    find_bundled_squashfs, find_in_path, resolve_default_share_dir, validate_rootfs,
    validate_rootfs_with_share, RuntimePaths, SandboxConfig, DEFAULT_HOSTNAME, DEFAULT_ROOTFS,
    VERSION,
};
use crate::display;
use crate::sys;

pub(crate) const WATCHDOG_ENGINE_STALE_SECS: u32 = 15;
pub(crate) const WATCHDOG_DESKTOP_STALE_SECS: u32 = 20;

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

pub(crate) fn write_state_json(
    path: &Path,
    cfg: &SandboxConfig,
    effective_cores: usize,
    disp: &str,
    guest_hostname: &str,
    xephyr_pid: Option<u32>,
) -> Result<(), String> {
    let core_pid = process::id();
    let proc_root = Path::new("/proc");
    let core_starttime = read_proc_starttime(proc_root, core_pid);
    let xephyr_starttime = xephyr_pid.and_then(|pid| read_proc_starttime(proc_root, pid));
    let payload = format!(
        "{{\n\
         \x20 \"version\": \"{}\",\n\
         \x20 \"mode\": \"{}\",\n\
         \x20 \"desktop\": \"{}\",\n\
         \x20 \"core_pid\": {},\n\
         \x20 \"core_starttime\": {},\n\
         \x20 \"xephyr_pid\": {},\n\
         \x20 \"xephyr_starttime\": {},\n\
         \x20 \"display\": \"{}\",\n\
         \x20 \"hostname\": \"{}\",\n\
         \x20 \"ram_gb\": {},\n\
         \x20 \"ram_mb\": {},\n\
         \x20 \"cpu_cores\": {},\n\
         \x20 \"resolution\": \"{}\",\n\
         \x20 \"share_folder\": {},\n\
         \x20 \"audio\": {},\n\
         \x20 \"net\": {},\n\
         \x20 \"seccomp\": {},\n\
         \x20 \"strict_seccomp\": {},\n\
         \x20 \"pids_max\": {},\n\
         \x20 \"disable_swap\": {},\n\
         \x20 \"identity_mask\": {},\n\
         \x20 \"quarantine_export\": {},\n\
         \x20 \"landlock\": {},\n\
         \x20 \"non_dumpable\": {}\n\
         }}\n",
        json_escape(VERSION),
        cfg.mode.as_str(),
        cfg.desktop.display_label(),
        core_pid,
        core_starttime.map_or_else(|| "null".to_string(), |t| t.to_string()),
        xephyr_pid.map_or_else(|| "null".to_string(), |p| p.to_string()),
        xephyr_starttime.map_or_else(|| "null".to_string(), |t| t.to_string()),
        json_escape(disp),
        json_escape(guest_hostname),
        cfg.ram_gb,
        cfg.ram_mb,
        effective_cores,
        json_escape(&cfg.resolution),
        cfg.share_folder,
        cfg.audio,
        cfg.net,
        cfg.seccomp,
        cfg.strict_seccomp && !cfg.net && cfg.seccomp,
        cfg.pids_max,
        cfg.disable_swap,
        cfg.identity_mask,
        cfg.quarantine_export,
        cfg.landlock,
        cfg.non_dumpable
    );
    sys::write_secure_file(path, payload.as_bytes())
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

pub(crate) fn extract_json_u32(json: &str, key: &str) -> Option<u32> {
    extract_json_raw_value(json, key)?.parse::<u32>().ok()
}

pub(crate) fn extract_json_u64(json: &str, key: &str) -> Option<u64> {
    extract_json_raw_value(json, key)?.parse::<u64>().ok()
}

pub(crate) fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    match extract_json_raw_value(json, key)? {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub(crate) fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let raw = extract_json_raw_value(json, key)?;
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.to_string())
}

pub(crate) fn file_age_secs(path: &Path) -> Option<u32> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.uid() != sys::current_euid() {
        return None;
    }
    let modified = meta.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?.as_secs();
    Some(age.min(u32::MAX as u64) as u32)
}

fn parse_proc_stat(raw: &str) -> (Option<char>, Option<u64>) {
    let Some(rparen) = raw.rfind(')') else {
        return (None, None);
    };
    let Some(rest) = raw.get(rparen + 2..) else {
        return (None, None);
    };
    let mut fields = rest.split_whitespace();
    let state = fields.next().and_then(|f| f.chars().next());
    let starttime = fields.nth(18).and_then(|f| f.parse::<u64>().ok());
    (state, starttime)
}

fn read_proc_stat_summary(proc_root: &Path, pid: u32) -> Option<(Option<char>, Option<u64>)> {
    let raw = fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    Some(parse_proc_stat(&raw))
}

pub(crate) fn read_proc_starttime(proc_root: &Path, pid: u32) -> Option<u64> {
    read_proc_stat_summary(proc_root, pid).and_then(|(_, starttime)| starttime)
}

fn process_has_executable_at(proc_root: &Path, pid: u32, expected: &str) -> bool {
    fs::read_link(proc_root.join(pid.to_string()).join("exe"))
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_os_string()))
        .is_some_and(|name| name == expected)
}

pub(crate) fn process_in_safebox_scope_at(proc_root: &Path, pid: u32) -> bool {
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

pub(crate) fn verify_target_identity(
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
    let stat_summary = read_proc_stat_summary(proc_root, pid);
    if stat_summary.and_then(|(state, _)| state) == Some('Z') {
        return false;
    }
    if !process_has_executable_at(proc_root, pid, expected_exe) {
        return false;
    }
    if let Some(exp_start) = expected_starttime {
        if stat_summary.and_then(|(_, start)| start) != Some(exp_start) {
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

#[derive(Debug, Default, PartialEq, Eq)]
struct CgroupUsage {
    memory_bytes: Option<u64>,
    cpu_usage_usec: Option<u64>,
    pids_current: Option<u64>,
    pids_max: Option<String>,
    pids_events_max: Option<u64>,
    memory_swap_max: Option<String>,
    memory_events_high: Option<u64>,
    memory_events_max: Option<u64>,
    memory_events_oom: Option<u64>,
    memory_events_oom_kill: Option<u64>,
    error: Option<String>,
}

fn parse_cgroup_kv_u64(raw: &str, key: &str) -> Option<u64> {
    raw.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        (fields.next()? == key).then(|| fields.next()?.parse::<u64>().ok())?
    })
}

fn cgroup_resource_usage(pid: u32, proc_root: &Path, cgroup_root: &Path) -> CgroupUsage {
    let cgroup_path = proc_root.join(pid.to_string()).join("cgroup");
    let cgroup = match fs::read_to_string(&cgroup_path) {
        Ok(contents) => contents,
        Err(error) => {
            return CgroupUsage {
                error: Some(format!("Cannot read {}: {error}", cgroup_path.display())),
                ..Default::default()
            };
        }
    };
    let Some(v2_entry) = cgroup.lines().find_map(|line| line.strip_prefix("0::")) else {
        return CgroupUsage {
            error: Some(
                "Cgroup v2 unified hierarchy (0::) is unavailable for sandbox process".into(),
            ),
            ..Default::default()
        };
    };
    let Some(relative_str) = v2_entry.trim().strip_prefix('/') else {
        return CgroupUsage {
            error: Some("Malformed cgroup v2 hierarchy entry".into()),
            ..Default::default()
        };
    };
    let relative = Path::new(relative_str);
    if relative.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return CgroupUsage {
            error: Some("Unsafe cgroup v2 path entry".into()),
            ..Default::default()
        };
    }

    let directory = cgroup_root.join(relative);
    if !directory.is_dir() {
        return CgroupUsage {
            error: Some(format!(
                "Cgroup v2 telemetry directory unavailable: {}",
                directory.display()
            )),
            ..Default::default()
        };
    }

    let mut errors = Vec::new();
    let memory_bytes = match fs::read_to_string(directory.join("memory.current")) {
        Ok(value) => match value.trim().parse::<u64>() {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                errors.push(format!("memory.current invalid: {error}"));
                None
            }
        },
        Err(error) => {
            errors.push(format!("memory.current unreadable: {error}"));
            None
        }
    };

    let cpu_usage_usec = match fs::read_to_string(directory.join("cpu.stat")) {
        Ok(stats) => match stats.lines().find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == "usage_usec").then(|| fields.next()?.parse::<u64>().ok())?
        }) {
            Some(parsed) => Some(parsed),
            None => {
                errors.push("cpu.stat missing usage_usec".into());
                None
            }
        },
        Err(error) => {
            errors.push(format!("cpu.stat unreadable: {error}"));
            None
        }
    };

    let pids_current = fs::read_to_string(directory.join("pids.current"))
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok());
    let pids_max = fs::read_to_string(directory.join("pids.max"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let pids_events_max = fs::read_to_string(directory.join("pids.events"))
        .ok()
        .and_then(|raw| parse_cgroup_kv_u64(&raw, "max"));
    let memory_swap_max = fs::read_to_string(directory.join("memory.swap.max"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let memory_events_raw = fs::read_to_string(directory.join("memory.events")).ok();
    let memory_events_high = memory_events_raw
        .as_deref()
        .and_then(|raw| parse_cgroup_kv_u64(raw, "high"));
    let memory_events_max = memory_events_raw
        .as_deref()
        .and_then(|raw| parse_cgroup_kv_u64(raw, "max"));
    let memory_events_oom = memory_events_raw
        .as_deref()
        .and_then(|raw| parse_cgroup_kv_u64(raw, "oom"));
    let memory_events_oom_kill = memory_events_raw
        .as_deref()
        .and_then(|raw| parse_cgroup_kv_u64(raw, "oom_kill"));

    CgroupUsage {
        memory_bytes,
        cpu_usage_usec,
        pids_current,
        pids_max,
        pids_events_max,
        memory_swap_max,
        memory_events_high,
        memory_events_max,
        memory_events_oom,
        memory_events_oom_kill,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

fn missing_host_mode_requirements() -> Vec<&'static str> {
    ["bwrap", "Xephyr", "dbus-daemon", "dbus-run-session"]
        .into_iter()
        .filter(|name| find_in_path(name).is_none())
        .collect()
}

fn try_build_status_json_payload(
    paths: &RuntimePaths,
    rootfs: &Path,
    proc_root: &Path,
    cgroup_root: &Path,
) -> Result<String, String> {
    let share_dir = resolve_default_share_dir();
    let rootfs_ok = validate_rootfs_with_share(rootfs, &share_dir);
    let effective_rootfs = if !validate_rootfs(rootfs) && rootfs == Path::new(DEFAULT_ROOTFS) {
        find_bundled_squashfs(&share_dir).unwrap_or_else(|| rootfs.to_path_buf())
    } else {
        rootfs.to_path_buf()
    };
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
    let runtime_exists =
        sys::validate_existing_dir_for_read_for_uid(&paths.runtime_dir, sys::current_euid())?;
    let (bwrap_raw, state_raw) = if runtime_exists {
        (
            sys::read_secure_to_string_if_exists(&paths.bwrap_json)?.unwrap_or_default(),
            sys::read_secure_to_string_if_exists(&paths.state_json)?.unwrap_or_default(),
        )
    } else {
        (String::new(), String::new())
    };

    let state_core_pid = extract_json_u32(&state_raw, "core_pid");
    let state_core_starttime = extract_json_u64(&state_raw, "core_starttime");
    let state_xephyr_pid = extract_json_u32(&state_raw, "xephyr_pid");
    let state_xephyr_starttime = extract_json_u64(&state_raw, "xephyr_starttime");
    let state_display = extract_json_string(&state_raw, "display");
    let state_hostname = extract_json_string(&state_raw, "hostname");

    let candidate_pid = extract_json_u32(&bwrap_raw, "child-pid").filter(|&p| p > 0);
    let mut active_child_pid: Option<u32> = None;
    let mut cgroup_ok = false;
    let mut no_new_privs: Option<String> = None;
    let mut seccomp_mode: Option<String> = None;
    let mut cpus_allowed: Option<String> = None;

    if let Some(pid) = candidate_pid {
        let pdir = proc_root.join(pid.to_string());
        if pdir.is_dir() {
            let stat_summary = read_proc_stat_summary(proc_root, pid);
            let not_zombie = stat_summary.and_then(|(state, _)| state) != Some('Z');
            let starttime_ok = match (state_core_starttime, stat_summary.and_then(|(_, ts)| ts)) {
                (Some(core_ts), Some(bwrap_ts)) => bwrap_ts >= core_ts,
                _ => true,
            };
            let exe_ok = if pdir.join("exe").exists() {
                process_has_executable_at(proc_root, pid, "bwrap")
            } else {
                true
            };
            let cgroup_ok_now = process_in_safebox_scope_at(proc_root, pid);
            let expected_host = state_hostname.as_deref().unwrap_or(DEFAULT_HOSTNAME);
            let cmdline_ok = process_command_contains_at(proc_root, pid, expected_host)
                || process_command_contains_at(proc_root, pid, DEFAULT_HOSTNAME);
            if not_zombie && exe_ok && starttime_ok && (cgroup_ok_now || cmdline_ok) {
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
    }

    let check_proc_component = |pid_opt: Option<u32>,
                                exe: &str,
                                exp_start: Option<u64>,
                                req_arg: Option<&str>|
     -> (bool, Option<char>) {
        let Some(pid) = pid_opt else {
            return (false, None);
        };
        let pdir = proc_root.join(pid.to_string());
        if !pdir.is_dir() {
            return (false, None);
        }
        let stat_summary = read_proc_stat_summary(proc_root, pid);
        let state = stat_summary.and_then(|(s, _)| s);
        if state == Some('Z') {
            return (false, state);
        }
        if pdir.join("exe").exists() && !process_has_executable_at(proc_root, pid, exe) {
            return (false, state);
        }
        if let Some(exp) = exp_start {
            if let Some(cur) = stat_summary.and_then(|(_, start)| start) {
                if cur != exp {
                    return (false, state);
                }
            } else if pdir.join("stat").exists() {
                return (false, state);
            }
        }
        if let Some(arg) = req_arg {
            if pdir.join("cmdline").exists() && !process_command_contains_at(proc_root, pid, arg) {
                return (false, state);
            }
        }
        (true, state)
    };

    let (engine_alive, _) =
        check_proc_component(state_core_pid, "safebox-core", state_core_starttime, None);
    let (xephyr_alive, xephyr_state) = check_proc_component(
        state_xephyr_pid,
        "Xephyr",
        state_xephyr_starttime,
        state_display.as_deref(),
    );
    let xephyr_stopped = matches!(xephyr_state, Some('T' | 't'));
    let bwrap_alive = active_child_pid.is_some();
    let xephyr_closing = sys::is_owned_regular_file(&paths.xephyr_closed_flag);
    let running = if xephyr_closing && !xephyr_alive {
        false
    } else {
        bwrap_alive || engine_alive || xephyr_alive
    };
    let startup_grace = candidate_pid.is_none()
        && engine_alive
        && xephyr_alive
        && file_age_secs(&paths.state_json).is_some_and(|age| age < WATCHDOG_ENGINE_STALE_SECS);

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
    } else if state_xephyr_pid.is_some() && !xephyr_alive && !xephyr_closing {
        "xephyr_dead"
    } else if startup_grace {
        "starting"
    } else if state_core_pid.is_some() && (!bwrap_alive || !engine_alive) {
        "degraded"
    } else if watchdog_age_secs.is_none_or(|age| age >= WATCHDOG_ENGINE_STALE_SECS) {
        "engine_unresponsive"
    } else if desktop_responsive == Some(false) {
        "desktop_unresponsive"
    } else {
        "healthy"
    };

    let cgroup_usage = active_child_pid.map_or_else(
        || CgroupUsage {
            error: running.then(|| "Sandbox container process exited or unreadable".into()),
            ..Default::default()
        },
        |pid| cgroup_resource_usage(pid, proc_root, cgroup_root),
    );
    let memory_usage_bytes = cgroup_usage.memory_bytes;
    let cpu_usage_usec = cgroup_usage.cpu_usage_usec;
    let pids_current = cgroup_usage.pids_current;
    let pids_max = cgroup_usage.pids_max;
    let pids_events_max = cgroup_usage.pids_events_max;
    let memory_swap_max = cgroup_usage.memory_swap_max;
    let memory_events_high = cgroup_usage.memory_events_high;
    let memory_events_max = cgroup_usage.memory_events_max;
    let memory_events_oom = cgroup_usage.memory_events_oom;
    let memory_events_oom_kill = cgroup_usage.memory_events_oom_kill;
    let cgroup_error = cgroup_usage.error;
    let core_pid = if running { state_core_pid } else { None };
    let xephyr_pid = if running { state_xephyr_pid } else { None };
    let display = if running { state_display } else { None };
    let hostname = if running {
        state_hostname.or_else(|| Some(DEFAULT_HOSTNAME.to_string()))
    } else {
        None
    };
    let desktop = if running {
        extract_json_string(&state_raw, "desktop").unwrap_or_else(|| "XFCE".to_string())
    } else {
        "XFCE".to_string()
    };
    let mode = if running {
        extract_json_string(&state_raw, "mode")
    } else {
        None
    };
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
    let ram_mb = if running {
        extract_json_u32(&state_raw, "ram_mb").or_else(|| ram_gb.map(|g| g.saturating_mul(1024)))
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
    let strict_seccomp = if running {
        extract_json_bool(&state_raw, "strict_seccomp")
    } else {
        None
    };
    let pids_max_cfg = if running {
        extract_json_u32(&state_raw, "pids_max")
    } else {
        None
    };
    let disable_swap = if running {
        extract_json_bool(&state_raw, "disable_swap")
    } else {
        None
    };
    let identity_mask = if running {
        extract_json_bool(&state_raw, "identity_mask")
    } else {
        None
    };
    let quarantine_export = if running {
        extract_json_bool(&state_raw, "quarantine_export")
    } else {
        None
    };
    let landlock = if running {
        extract_json_bool(&state_raw, "landlock")
    } else {
        None
    };
    let non_dumpable = if running {
        extract_json_bool(&state_raw, "non_dumpable")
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

    let display_caps = display::detect_display_capabilities();
    let payload = format!(
        "{{\n\
         \x20 \"version\": \"{}\",\n\
         \x20 \"desktop\": \"{}\",\n\
         \x20 \"display_backend\": \"{}\",\n\
         \x20 \"wayland_compositor_available\": {},\n\
         \x20 \"wayland_supported\": {},\n\
         \x20 \"mode\": {},\n\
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
         \x20 \"hostname\": {},\n\
         \x20 \"resolution\": {},\n\
         \x20 \"ram_gb\": {},\n\
         \x20 \"ram_mb\": {},\n\
         \x20 \"cpu_cores\": {},\n\
         \x20 \"net\": {},\n\
         \x20 \"seccomp\": {},\n\
         \x20 \"strict_seccomp\": {},\n\
         \x20 \"pids_max_cfg\": {},\n\
         \x20 \"disable_swap\": {},\n\
         \x20 \"identity_mask\": {},\n\
         \x20 \"quarantine_export\": {},\n\
         \x20 \"landlock\": {},\n\
         \x20 \"non_dumpable\": {},\n\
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
         \x20 \"cpu_usage_usec\": {},\n\
         \x20 \"pids_current\": {},\n\
         \x20 \"pids_max\": {},\n\
         \x20 \"pids_events_max\": {},\n\
         \x20 \"memory_swap_max\": {},\n\
         \x20 \"memory_events_high\": {},\n\
         \x20 \"memory_events_max\": {},\n\
         \x20 \"memory_events_oom\": {},\n\
         \x20 \"memory_events_oom_kill\": {},\n\
         \x20 \"cgroup_error\": {}\n\
         }}",
        json_escape(VERSION),
        json_escape(&desktop),
        display_caps.default_backend.as_str(),
        display_caps.weston_available,
        display_caps.wayland_supported,
        opt_str(mode),
        json_escape(&effective_rootfs.to_string_lossy()),
        json_escape(&paths.runtime_dir.to_string_lossy()),
        opt_u32(active_child_pid),
        opt_u32(core_pid),
        opt_u32(xephyr_pid),
        opt_str(display),
        opt_str(hostname),
        opt_str(resolution),
        opt_u32(ram_gb),
        opt_u32(ram_mb),
        opt_u32(cpu_cores),
        opt_bool(net),
        opt_bool(seccomp_cfg),
        opt_bool(strict_seccomp),
        opt_u32(pids_max_cfg),
        opt_bool(disable_swap),
        opt_bool(identity_mask),
        opt_bool(quarantine_export),
        opt_bool(landlock),
        opt_bool(non_dumpable),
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
        opt_u64(pids_current),
        opt_str(pids_max),
        opt_u64(pids_events_max),
        opt_str(memory_swap_max),
        opt_u64(memory_events_high),
        opt_u64(memory_events_max),
        opt_u64(memory_events_oom),
        opt_u64(memory_events_oom_kill),
        opt_str(cgroup_error),
    );
    Ok(payload)
}

#[cfg(test)]
fn build_status_json_payload(
    paths: &RuntimePaths,
    rootfs: &Path,
    proc_root: &Path,
    cgroup_root: &Path,
) -> String {
    try_build_status_json_payload(paths, rootfs, proc_root, cgroup_root).unwrap()
}

pub(crate) fn run_status(json: bool, rootfs: &Path) -> i32 {
    let paths = RuntimePaths::from_env();
    let payload = match try_build_status_json_payload(
        &paths,
        rootfs,
        Path::new("/proc"),
        Path::new("/sys/fs/cgroup"),
    ) {
        Ok(payload) => payload,
        Err(error) => {
            crate::safe_eprintln!(
                "[ERROR] SafeBox çalışma zamanı durumu güvenli biçimde okunamadı: {error}"
            );
            return 1;
        }
    };
    let desktop_name =
        extract_json_string(&payload, "desktop").unwrap_or_else(|| "XFCE".to_string());
    if json {
        crate::safe_println!("{payload}");
    } else if let Some(pid) = extract_json_u32(&payload, "child_pid") {
        crate::safe_println!("SafeBox Durumu: Çalışıyor (PID: {pid})\nMasaüstü: {desktop_name}");
    } else {
        crate::safe_println!(
            "SafeBox Durumu: Hazır (Çalışan oturum yok)\nMasaüstü: {desktop_name}"
        );
    }
    sys::EXIT_OK
}

#[cfg(test)]
mod tests {
    use super::*;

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
            r#"{"mode": "host", "desktop": "Openbox", "core_pid": 4000, "xephyr_pid": 4001, "display": ":10", "ram_gb": 4, "cpu_cores": 2, "resolution": "1366x768", "share_folder": true, "audio": false, "net": true, "seccomp": true}"#,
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
        assert_eq!(extract_json_string(&active, "mode"), Some("host".into()));
        assert_eq!(
            extract_json_string(&active, "desktop"),
            Some("Openbox".into())
        );
        assert_eq!(extract_json_string(&idle, "mode"), None);
        assert_eq!(extract_json_string(&idle, "cgroup_error"), None);
        assert_eq!(extract_json_string(&active, "cgroup_error"), None);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cgroup_resource_usage_reports_explicit_errors_when_unavailable() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_cgroup_err_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");
        fs::create_dir_all(proc_root.join("5555")).unwrap();
        fs::create_dir_all(proc_root.join("5556")).unwrap();

        // Missing cgroup v2 unified hierarchy (e.g. legacy v1 only)
        fs::write(
            proc_root.join("5555/cgroup"),
            "1:name=systemd:/user.slice/safebox-app.scope\n",
        )
        .unwrap();
        let v1_usage = cgroup_resource_usage(5555, &proc_root, &cgroup_root);
        assert_eq!(v1_usage.memory_bytes, None);
        assert_eq!(v1_usage.cpu_usage_usec, None);
        assert!(v1_usage.error.as_deref().unwrap_or("").contains("0::"));

        // Present cgroup v2 path but missing memory.current while cpu.stat is readable
        let partial_cg = cgroup_root.join("user.slice/safebox-app.scope");
        fs::create_dir_all(&partial_cg).unwrap();
        fs::write(
            proc_root.join("5556/cgroup"),
            "0::/user.slice/safebox-app.scope\n",
        )
        .unwrap();
        fs::write(partial_cg.join("cpu.stat"), "usage_usec 12345\n").unwrap();
        let partial = cgroup_resource_usage(5556, &proc_root, &cgroup_root);
        assert_eq!(partial.memory_bytes, None);
        assert_eq!(partial.cpu_usage_usec, Some(12345));
        assert!(partial
            .error
            .as_deref()
            .unwrap_or("")
            .contains("memory.current"));

        // End-to-end status payload surfaces explicit cgroup_error
        let paths = RuntimePaths::for_test_base(&tmp);
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        fs::write(&paths.bwrap_json, r#"{"child-pid": 5555}"#).unwrap();
        fs::write(
            &paths.state_json,
            r#"{"core_pid": 5000, "xephyr_pid": 5001, "display": ":11"}"#,
        )
        .unwrap();
        fs::write(
            proc_root.join("5555/cmdline"),
            b"bwrap\0--hostname\0safebox-sandbox\0",
        )
        .unwrap();
        let payload = build_status_json_payload(&paths, &tmp.join("rf"), &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&payload, "running"), Some(true));
        assert_eq!(extract_json_u64(&payload, "memory_usage_bytes"), None);
        assert!(extract_json_string(&payload, "cgroup_error")
            .unwrap_or_default()
            .contains("0::"));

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
    fn state_json_enforces_0600_and_status_handles_fresh_host_and_rejects_symlinks() {
        use crate::config::{DesktopEnvironment, SandboxMode};
        use std::os::unix::fs::{symlink, PermissionsExt};

        let tmp = std::env::temp_dir().join(format!("safebox_core_sec_tele_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");

        // Fresh host without runtime_dir stays read-only and reports idle cleanly
        assert!(!paths.runtime_dir.exists());
        let fresh =
            try_build_status_json_payload(&paths, &tmp.join("rootfs"), &proc_root, &cgroup_root)
                .unwrap();
        assert_eq!(extract_json_bool(&fresh, "running"), Some(false));
        assert!(!paths.runtime_dir.exists());

        // write_state_json enforces 0600 and rejects symlinks
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        let cfg = SandboxConfig {
            mode: SandboxMode::Host,
            desktop: DesktopEnvironment::Auto,
            display_backend: crate::display::DisplayBackendKind::X11,
            ram_gb: 2,
            ram_mb: 2048,
            cpu_cores: 2,
            resolution: "1280x720".into(),
            fullscreen: false,
            share_folder: false,
            audio: false,
            net: false,
            seccomp: true,
            rootfs: tmp.join("rootfs"),
            share_dir: tmp.join("share"),
            import_files: Vec::new(),
            experimental_writable: false,
            experimental_sudo: false,
            pids_max: crate::config::DEFAULT_PIDS_MAX,
            disable_swap: true,
            strict_seccomp: false,
            identity_mask: false,
            quarantine_export: false,
            landlock: false,
            non_dumpable: false,
        };
        write_state_json(&paths.state_json, &cfg, 2, ":10", DEFAULT_HOSTNAME, None).unwrap();
        assert_eq!(
            fs::symlink_metadata(&paths.state_json)
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );

        let victim = tmp.join("victim_state.json");
        fs::write(&victim, b"preserve").unwrap();
        fs::remove_file(&paths.state_json).unwrap();
        symlink(&victim, &paths.state_json).unwrap();
        assert!(
            write_state_json(&paths.state_json, &cfg, 2, ":10", DEFAULT_HOSTNAME, None).is_err()
        );
        assert_eq!(fs::read(&victim).unwrap(), b"preserve");

        // status rejects symlinked state_json and symlinked heartbeat age
        assert!(try_build_status_json_payload(
            &paths,
            &tmp.join("rootfs"),
            &proc_root,
            &cgroup_root
        )
        .is_err());
        fs::remove_file(&paths.state_json).unwrap();
        symlink(&victim, &paths.engine_heartbeat).unwrap();
        assert_eq!(file_age_secs(&paths.engine_heartbeat), None);

        // status rejects symlinked runtime_dir
        fs::remove_dir_all(&paths.runtime_dir).unwrap();
        let real_rt = tmp.join("real_rt");
        fs::create_dir_all(&real_rt).unwrap();
        symlink(&real_rt, &paths.runtime_dir).unwrap();
        assert!(try_build_status_json_payload(
            &paths,
            &tmp.join("rootfs"),
            &proc_root,
            &cgroup_root
        )
        .is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn telemetry_handles_startup_grace_and_xephyr_user_close_without_false_alerts() {
        let tmp = std::env::temp_dir().join(format!("safebox_unit_telem_grace_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = RuntimePaths::for_test_base(&tmp);
        fs::create_dir_all(&paths.runtime_dir).unwrap();
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");
        fs::create_dir_all(proc_root.join("4000")).unwrap();
        fs::create_dir_all(proc_root.join("4001")).unwrap();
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

        fs::write(
            &paths.state_json,
            r#"{"core_pid": 4000, "core_starttime": 100, "xephyr_pid": 4001, "xephyr_starttime": 110, "display": ":10"}"#,
        )
        .unwrap();
        fs::write(&paths.engine_heartbeat, b"alive\n").unwrap();

        // Startup grace before bwrap writes safebox-bwrap.json -> "starting", not "degraded"
        let starting = build_status_json_payload(&paths, &tmp.join("rf"), &proc_root, &cgroup_root);
        assert_eq!(
            extract_json_string(&starting, "health_state"),
            Some("starting".into())
        );

        // Normal user close: xephyr-closed flag present + Xephyr gone -> "idle" (running=false), not "xephyr_dead"
        fs::remove_dir_all(proc_root.join("4001")).unwrap();
        fs::write(&paths.xephyr_closed_flag, b"1\n").unwrap();
        let closing = build_status_json_payload(&paths, &tmp.join("rf"), &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&closing, "running"), Some(false));
        assert_eq!(
            extract_json_string(&closing, "health_state"),
            Some("idle".into())
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn status_json_exposes_cgroup_dos_events_and_dynamic_hostname() {
        let tmp = std::env::temp_dir().join(format!("safebox_cg_events_{}", process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let proc_root = tmp.join("proc");
        let cgroup_root = tmp.join("cgroup");
        fs::create_dir_all(proc_root.join("6001")).unwrap();
        let paths = RuntimePaths::for_test_base(&tmp);
        fs::create_dir_all(&paths.runtime_dir).unwrap();

        fs::write(&paths.bwrap_json, r#"{"child-pid": 6001}"#).unwrap();
        fs::write(&paths.engine_heartbeat, b"alive\n").unwrap();
        fs::write(
            &paths.state_json,
            r#"{"mode": "rootfs", "desktop": "XFCE", "core_pid": 6000, "xephyr_pid": 6002, "display": ":12", "hostname": "safebox-deadbeef", "ram_gb": 4, "cpu_cores": 2, "resolution": "1280x720", "share_folder": false, "audio": false, "net": false, "seccomp": true, "strict_seccomp": true, "pids_max": 512, "disable_swap": true, "identity_mask": true}"#,
        )
        .unwrap();
        fs::write(
            proc_root.join("6001/cgroup"),
            "0::/user.slice/safebox-app.scope\n",
        )
        .unwrap();
        fs::write(
            proc_root.join("6001/cmdline"),
            b"bwrap\0--hostname\0safebox-deadbeef\0",
        )
        .unwrap();

        let cg_dir = cgroup_root.join("user.slice/safebox-app.scope");
        fs::create_dir_all(&cg_dir).unwrap();
        fs::write(cg_dir.join("memory.current"), "1048576\n").unwrap();
        fs::write(cg_dir.join("cpu.stat"), "usage_usec 1000\n").unwrap();
        fs::write(cg_dir.join("pids.current"), "42\n").unwrap();
        fs::write(cg_dir.join("pids.max"), "512\n").unwrap();
        fs::write(cg_dir.join("pids.events"), "max 3\n").unwrap();
        fs::write(cg_dir.join("memory.swap.max"), "0\n").unwrap();
        fs::write(
            cg_dir.join("memory.events"),
            "low 0\nhigh 2\nmax 5\noom 1\noom_kill 1\n",
        )
        .unwrap();

        let payload = build_status_json_payload(&paths, &tmp.join("rf"), &proc_root, &cgroup_root);
        assert_eq!(extract_json_bool(&payload, "running"), Some(true));
        assert_eq!(
            extract_json_string(&payload, "hostname"),
            Some("safebox-deadbeef".into())
        );
        assert_eq!(extract_json_bool(&payload, "strict_seccomp"), Some(true));
        assert_eq!(extract_json_u32(&payload, "pids_max_cfg"), Some(512));
        assert_eq!(extract_json_bool(&payload, "disable_swap"), Some(true));
        assert_eq!(extract_json_bool(&payload, "identity_mask"), Some(true));
        assert_eq!(extract_json_u64(&payload, "pids_current"), Some(42));
        assert_eq!(
            extract_json_string(&payload, "pids_max"),
            Some("512".into())
        );
        assert_eq!(extract_json_u64(&payload, "pids_events_max"), Some(3));
        assert_eq!(
            extract_json_string(&payload, "memory_swap_max"),
            Some("0".into())
        );
        assert_eq!(extract_json_u64(&payload, "memory_events_high"), Some(2));
        assert_eq!(extract_json_u64(&payload, "memory_events_max"), Some(5));
        assert_eq!(extract_json_u64(&payload, "memory_events_oom"), Some(1));
        assert_eq!(
            extract_json_u64(&payload, "memory_events_oom_kill"),
            Some(1)
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
